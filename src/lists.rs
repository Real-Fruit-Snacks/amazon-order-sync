//! The lists in the properties of a note, such as `rating: ["5", ""]`. The app writes them on
//! one line. Editors write them back in other forms of YAML: an entry on each line, other quotes
//! or none, with comments, blank lines or long entries folded. This reads all of those, and says
//! where the list is, so that a new one takes the place of exactly that.

use std::ops::Range;

pub enum Field {
    Missing,
    List(List),
    /// It is there, but where its entries end cannot be told.
    Unreadable,
}

pub struct List {
    pub entries: Vec<String>,
    /// From the start of its name to the end of its last entry.
    pub range: Range<usize>,
}

/// Where the properties of a note are, without the lines around them.
pub fn properties(note: &str) -> Option<Range<usize>> {
    // Like the first versions, accept blank lines or a byte order mark above them.
    let open = note.len() - note.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}').len();
    let start = open + 3 + line_break(note[open..].strip_prefix("---")?)?;
    let end = start + note[start..].find("\n---")?;
    Some(start..if note[start..end].ends_with('\r') { end - 1 } else { end })
}

fn line_break(s: &str) -> Option<usize> {
    if s.starts_with("\r\n") {
        Some(2)
    } else {
        s.starts_with('\n').then_some(1)
    }
}

/// The list called `name` in the properties `fm`. One value without brackets is a list of one.
pub fn field(fm: &str, name: &str) -> Field {
    let mut start = 0;
    let value = loop {
        let key = fm[start..].strip_prefix(name).map(|rest| rest.trim_start_matches([' ', '\t']));
        if let Some(value) = key.and_then(|rest| rest.strip_prefix(':')) {
            break fm.len() - value.len();
        }
        match fm[start..].find('\n') {
            Some(end) => start += end + 1,
            None => return Field::Missing,
        }
    };
    let mut r = Reader { s: fm, at: value };
    r.skip_space();
    let same_line = !r.at_line_end();
    let mut end = r.at;
    if !same_line {
        r.skip_blank_lines();
    }
    let entries = if r.next() == Some('[') {
        r.at += 1;
        let Some(entries) = r.brackets() else { return Field::Unreadable };
        end = r.at;
        entries
    } else if same_line {
        if matches!(r.next(), Some('|' | '>' | '{')) {
            return Field::Unreadable;
        }
        let entry = r.entry(0);
        end = r.at;
        vec![entry]
    } else {
        let mut entries = Vec::new();
        while let Some(indent) = r.dash() {
            entries.push(r.entry(indent));
            end = r.at;
            r.skip_blank_lines();
        }
        if entries.is_empty() && r.at < fm.len() && r.indent() > 0 {
            entries.push(r.entry(0));
            end = r.at;
        }
        entries
    };
    Field::List(List { entries, range: start..end })
}

struct Reader<'a> {
    s: &'a str,
    at: usize,
}

impl Reader<'_> {
    fn rest(&self) -> &str {
        &self.s[self.at..]
    }
    fn next(&self) -> Option<char> {
        self.rest().chars().next()
    }
    fn skip_space(&mut self) {
        self.at += self.rest().len() - self.rest().trim_start_matches([' ', '\t']).len();
    }
    /// Whether only a comment, if anything, is left on this line.
    fn at_line_end(&self) -> bool {
        let spaced = self.s[..self.at].ends_with([' ', '\t', '\n', ':', ',', '[']) || self.at == 0;
        self.rest().is_empty() || self.rest().starts_with(['\r', '\n']) || spaced && self.rest().starts_with('#')
    }
    /// The end of this line, without its line break.
    fn line_end(&self) -> usize {
        let line = self.rest().split('\n').next().unwrap_or("");
        self.at + line.strip_suffix('\r').unwrap_or(line).len()
    }
    /// Go to the first line from here on that has more than a comment, past its indent.
    fn skip_blank_lines(&mut self) {
        self.skip_space();
        while self.at_line_end() && self.at < self.s.len() {
            self.at = self.rest().find('\n').map_or(self.s.len(), |n| self.at + n + 1);
            self.skip_space();
        }
    }
    /// How far the text here stands from the start of its line.
    fn indent(&self) -> usize {
        self.at - self.s[..self.at].rfind('\n').map_or(0, |n| n + 1)
    }
    /// Go past the dash of an entry on a line of its own. Gives the indent of the dash.
    fn dash(&mut self) -> Option<usize> {
        let indent = self.indent();
        if !self.rest().strip_prefix('-')?.starts_with([' ', '\t', '\r', '\n']) && self.rest() != "-" {
            return None;
        }
        self.at += 1;
        self.skip_space();
        Some(indent)
    }

    /// An entry that ends with its line, and goes on in lines with a deeper indent.
    fn entry(&mut self, indent: usize) -> String {
        let start = self.at;
        if let Some(text) = self.quoted() {
            self.skip_space();
            if self.at_line_end() {
                return text;
            }
            // A quote in the middle of a name.
            self.at = start;
            let line = &self.s[start..self.line_end()];
            self.at += line.len();
            return bare(line);
        }
        let mut text = self.plain_line(false).to_string();
        loop {
            let end = self.at;
            self.at = self.line_end();
            self.skip_blank_lines();
            let more = self.at < self.s.len() && self.indent() > indent && !text.is_empty();
            if !more || self.rest().starts_with("- ") {
                self.at = end;
                return plain(&text);
            }
            text = format!("{} {}", text, self.plain_line(false));
        }
    }

    /// The entries up to the closing bracket.
    fn brackets(&mut self) -> Option<Vec<String>> {
        let mut entries = Vec::new();
        loop {
            self.skip_blank_lines();
            let start = self.at;
            match self.next()? {
                ']' => {
                    self.at += 1;
                    return Some(entries);
                }
                '[' | '{' => return None,
                _ => {}
            }
            let quoted = self.quoted();
            self.skip_blank_lines();
            let text = match quoted {
                Some(text) if self.rest().starts_with([',', ']']) => text,
                quoted => {
                    self.at = start;
                    let mut text = String::new();
                    while !self.rest().starts_with([',', ']']) {
                        if self.at >= self.s.len() || self.indent() == 0 && self.starts_field() {
                            return None;
                        }
                        text = format!("{} {}", text, self.plain_line(true));
                        self.skip_blank_lines();
                    }
                    if quoted.is_some() {
                        bare(&text)
                    } else {
                        plain(&text)
                    }
                }
            };
            entries.push(text);
            if self.next() == Some(',') {
                self.at += 1;
            }
        }
    }

    /// Whether the next property starts here, because the bracket before it was never closed.
    fn starts_field(&self) -> bool {
        let line = &self.s[self.at..self.line_end()];
        line.split_once(':').is_some_and(|(name, _)| !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-'))
    }

    /// The text up to a comment or the end of the line, or in brackets up to the next sign.
    fn plain_line(&mut self, in_brackets: bool) -> &str {
        let start = self.at;
        let line = &self.s[start..self.line_end()];
        let mut end = line.len();
        let mut before = ' ';
        for (i, c) in line.char_indices() {
            if c == '#' && (before == ' ' || before == '\t') || in_brackets && (c == ',' || c == ']') {
                end = i;
                break;
            }
            before = c;
        }
        self.at = start + end;
        line[..end].trim()
    }

    /// The text of a quoted entry. None, without a step, when there is no closing quote.
    fn quoted(&mut self) -> Option<String> {
        let quote = self.next().filter(|c| *c == '"' || *c == '\'')?;
        let mut out = String::new();
        let mut chars = self.rest().char_indices().skip(1).peekable();
        while let Some((i, c)) = chars.next() {
            if c == quote {
                if quote == '\'' && chars.next_if(|(_, c)| *c == '\'').is_some() {
                    out.push('\'');
                    continue;
                }
                self.at += i + 1;
                return Some(out.trim().to_string());
            }
            if c == '\n' {
                // A long entry goes on in the next line.
                out.truncate(out.trim_end().len());
                while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
                out.push(' ');
            } else if c == '\\' && quote == '"' {
                let (_, escaped) = chars.next()?;
                let digits = match escaped {
                    'x' => 2,
                    'u' => 4,
                    'U' => 8,
                    _ => 0,
                };
                match escaped {
                    '\r' | '\n' => while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {},
                    'n' | 'r' | 't' => out.push(' '),
                    _ if digits > 0 => {
                        let mut read = || {
                            let mut code = 0;
                            for _ in 0..digits {
                                code = code * 16 + chars.next_if(|(_, c)| c.is_ascii_hexdigit())?.1.to_digit(16)?;
                            }
                            Some(code)
                        };
                        let mut code = read()?;
                        if (0xd800..0xdc00).contains(&code) {
                            // The other half of a sign that JSON writes in two parts.
                            chars.next_if(|(_, c)| *c == '\\')?;
                            chars.next_if(|(_, c)| *c == 'u')?;
                            let mut low = 0;
                            for _ in 0..4 {
                                low = low * 16 + chars.next_if(|(_, c)| c.is_ascii_hexdigit())?.1.to_digit(16)?;
                            }
                            code = 0x10000 + ((code - 0xd800) << 10) + low.checked_sub(0xdc00)?;
                        }
                        out.push(char::from_u32(code)?);
                    }
                    other => out.push(other),
                }
            } else {
                out.push(c);
            }
        }
        None
    }
}

/// An entry without quotes. YAML writes an empty one as `null` or `~`.
fn plain(text: &str) -> String {
    let text = text.trim();
    if matches!(text, "null" | "~") {
        String::new()
    } else {
        text.to_string()
    }
}

/// An entry with quotes around and inside it, as somebody may type it.
fn bare(text: &str) -> String {
    let text = text.trim();
    let inner = ['"', '\''].iter().find_map(|q| text.strip_prefix(*q)?.strip_suffix(*q));
    inner.unwrap_or(text).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(fm: &str) -> Option<Vec<String>> {
        match field(fm, "brand") {
            Field::List(list) => Some(list.entries),
            Field::Missing => Some(vec!["missing".into()]),
            Field::Unreadable => None,
        }
    }

    #[test]
    fn every_way_to_write_a_list() {
        for (text, expected) in [
            (r#"["Levi's, Inc.", "Acme"]"#, ["Levi's, Inc.", "Acme"]),
            (r"['Levi''s, Inc.', 'Acme']", ["Levi's, Inc.", "Acme"]),
            ("['Foo]Bar', 'Acme']", ["Foo]Bar", "Acme"]),
            (r"['Back\slash\', 'Acme']", [r"Back\slash\", "Acme"]),
            (r#"["Back\\slash\\", "Acme"]"#, [r"Back\slash\", "Acme"]),
            (r#"["Bob \"Bo\"", 'Bob "Bo"']"#, [r#"Bob "Bo""#, r#"Bob "Bo""#]),
            (r#"["Levi\u2019s", "\uD83D\uDCE6 \x41\/B"]"#, ["Levi\u{2019}s", "\u{1f4e6} A/B"]),
            ("[Levi's, 5\" screens]", ["Levi's", "5\" screens"]),
            (r#"["Levi"s", 'Levi's']"#, ["Levi\"s", "Levi's"]),
            ("[Acme#1, 'Acme #1'] # ours, [both]", ["Acme#1", "Acme #1"]),
            ("[\"\", Acme]", ["", "Acme"]),
            ("[, Acme,]", ["", "Acme"]),
            ("[null, ~]", ["", ""]),
            ("[\"One\n  two\", 'Three\n\n  four']", ["One two", "Three four"]),
            ("[One\n  two, Three # and\n  four]", ["One two", "Three four"]),
            ("[ # ours\n\n\"One\"\n# and\n, \"Two\"\n]", ["One", "Two"]),
            ("\n  [One, Two]", ["One", "Two"]),
            ("\n- One\n- \"Two\"", ["One", "Two"]),
            ("\n  - Levi's, Inc.\n  - 'Levi''s, [Inc.]'", ["Levi's, Inc.", "Levi's, [Inc.]"]),
            (" # ours\n\n  # first\n  - One # yes\n\n  - Acme#2\n", ["One", "Acme#2"]),
            ("\n  -\n  - - Dash", ["", "- Dash"]),
            ("\n  - \"\"\n  - null", ["", ""]),
            ("\n  - One\n    two\n  - \"Three\n    four\"", ["One two", "Three four"]),
            ("\n  - \"Levi\"s\n  - \"Acme", ["\"Levi\"s", "\"Acme"]),
        ] {
            // Whatever is around it, the list is read and nothing else.
            for (before, after) in
                [("", ""), ("my_brand: [no]\nbrands: [no]\n", "\nurl: [no]"), ("url:\n  - brand: [no]\n", "\n# end\nurl: no")]
            {
                let fm = format!("{}brand: {}{}", before, text, after);
                assert_eq!(entries(&fm).as_deref(), Some(&expected.map(String::from)[..]), "{}", fm);
                assert_eq!(entries(&fm.replace('\n', "\r\n")).as_deref(), Some(&expected.map(String::from)[..]), "{}", fm);
                let Field::List(list) = field(&fm, "brand") else { panic!() };
                assert!(fm[list.range.clone()].starts_with("brand:") && !fm[list.range].contains("url:"), "{}", fm);
            }
        }
        assert_eq!(entries("brand: Acme # ours").unwrap(), ["Acme"]);
        assert_eq!(entries("brand:\n  'Acme'\nurl: x").unwrap(), ["Acme"]);
        assert_eq!(entries("brand : [Acme]").unwrap(), ["Acme"]);
        for empty in ["brand:", "brand: []", "brand: [ ]", "brand:\nurl:\n  - no", "brand: # none\n\nurl: [no]"] {
            assert_eq!(entries(empty).unwrap(), [""; 0], "{}", empty);
        }
        assert_eq!(entries("  brand: [no]\nBrand: [no]").unwrap(), ["missing"]);
        for unclear in ["brand: [\"One\", \"Two\"\nurl: [no]", "brand: [One", "brand: [[One], Two]", "brand: |\n  One\n  Two"] {
            assert_eq!(entries(unclear), None, "{}", unclear);
        }
    }

    #[test]
    fn where_the_properties_are() {
        for (note, expected) in [
            ("---\na: 1\n---\nb", Some("a: 1")),
            ("---\r\na: 1\r\nb: 2\r\n---\r\n", Some("a: 1\r\nb: 2")),
            ("\u{feff}\n---\na: 1\n---", Some("a: 1")),
            ("a\n---\nb: 1\n---\n", None),
            ("--- \na: 1", None),
            ("", None),
        ] {
            assert_eq!(properties(note).map(|r| &note[r]), expected, "{:?}", note);
        }
    }
}
