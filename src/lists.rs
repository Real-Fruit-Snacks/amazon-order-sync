//! The properties of a note, and the lists in them, such as `rating: ["5", ""]`. The app writes a
//! list on one line. Editors write it back in other forms of YAML: an entry on each line, other
//! quotes or none, with comments, blank lines or long entries folded. This reads those, and says
//! where the list is, so that a new one takes the place of exactly that. What it does not
//! understand to the last sign is unreadable, never empty.

use std::ops::Range;

/// The properties that the app writes.
const KNOWN: [&str; 15] = [
    "type",
    "order_id",
    "date",
    "total",
    "status",
    "ship_to",
    "backfill",
    "brand",
    "price",
    "asin",
    "url",
    "reviewed",
    "rating",
    "helpful_votes",
    "tone",
];

pub enum Field {
    Missing,
    List(List),
    Unreadable,
}

pub struct List {
    pub entries: Vec<String>,
    /// From the start of its name to the end of its last entry.
    pub range: Range<usize>,
    /// The comments in the list and behind it, and where each starts.
    pub comments: Vec<(usize, String)>,
}

/// Where the properties of a note are, without the lines around them, and where its text begins.
pub fn split(note: &str) -> Option<(Range<usize>, usize)> {
    // Like the first versions, accept blank lines or a byte order mark above them.
    let open = note.len() - note.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}').len();
    let start = open + note[open..].find('\n')? + 1;
    if note[open..start].trim_end() != "---" {
        return None;
    }
    let mut at = start;
    for line in note[start..].split_inclusive('\n') {
        let closed = line.trim_end() == "---";
        // When the line below them is gone, they end where the app's text begins. Any other line
        // with a # is a comment.
        let order = |id: &str| text(&note[start..at], "order_id").is_some_and(|own| !own.is_empty() && own == flat(id));
        if closed || line.strip_prefix("# Order ").is_some_and(order) {
            let end = start + note[start..at].strip_suffix('\n').map_or(0, |fm| fm.strip_suffix('\r').unwrap_or(fm).len());
            return Some((start..end, if closed { at + line.len() } else { at }));
        }
        at += line.len();
    }
    None
}

pub fn properties(note: &str) -> Option<Range<usize>> {
    split(note).map(|(properties, _)| properties)
}

/// The name of the property that starts on this line, without quotes, and where its value starts.
fn name(line: &str) -> Option<(&str, usize)> {
    let (name, rest) = match line.chars().next()? {
        quote @ ('"' | '\'') => {
            let end = 1 + line[1..].find(quote)?;
            (&line[1..end], &line[end + 1..])
        }
        '#' | '[' | ']' | '{' | '}' | ',' => return None,
        first if first.is_whitespace() || line.starts_with("- ") => return None,
        _ => line.find(':').map(|end| (line[..end].trim_end(), &line[end..]))?,
    };
    let value = rest.trim_start_matches([' ', '\t']).strip_prefix(':')?;
    let ends = value.is_empty() || value.starts_with(char::is_whitespace) || KNOWN.contains(&name);
    ends.then_some((name, line.len() - value.len()))
}

/// The name of each property and where its lines are. Lines above the first have no name.
fn each(fm: &str) -> Vec<(&str, Range<usize>)> {
    let mut all: Vec<(&str, Range<usize>)> = Vec::new();
    let mut at = 0;
    for line in fm.split_inclusive('\n') {
        let end = at + line.len();
        match (name(line), all.last_mut()) {
            (None, Some((_, lines))) => lines.end = end,
            (found, _) => all.push((found.map_or("", |(name, _)| name), at..end)),
        }
        at = end;
    }
    all
}

/// What somebody added to the properties: more of them, and comments. A comment on the line of one
/// of the app's properties comes with its name.
pub fn added(fm: &str) -> Vec<(&str, String)> {
    let all = each(fm);
    let mut added = Vec::new();
    for (n, (name, lines)) in all.iter().enumerate() {
        if KNOWN.contains(name) && !all[..n].iter().any(|(before, _)| before == name) {
            if let Field::List(list) = field(fm, name) {
                for (at, text) in list.comments {
                    let below = at > list.range.end && fm[list.range.end..at].contains('\n');
                    added.push((if below { "" } else { *name }, text));
                }
            }
        } else if !fm[lines.clone()].trim().is_empty() {
            added.push(("", fm[lines.clone()].trim_end().replace("\r\n", "\n")));
        }
    }
    added
}

/// The app's properties that cannot be read, with their names. Nobody can say what in them is the app's.
pub fn strange(fm: &str) -> Vec<(&str, &str)> {
    let unread = each(fm).into_iter().filter(|(name, _)| KNOWN.contains(name) && matches!(field(fm, name), Field::Unreadable));
    unread.map(|(name, lines)| (name, fm[lines].trim())).collect()
}

/// On one line, with one space between the words.
pub fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A value of an order as it goes into a note. Amazon breaks some of them into lines.
pub fn one_line(text: String) -> String {
    if text.contains(['\r', '\n']) {
        flat(&text)
    } else {
        text
    }
}

/// The value of a property that is no list. None when there is no such property, or it cannot be read.
pub fn text(fm: &str, name: &str) -> Option<String> {
    match field(fm, name) {
        Field::List(list) => Some(flat(&list.entries.join(", "))),
        _ => None,
    }
}

/// The list called `wanted` in the properties `fm`. One value without brackets is a list of one.
pub fn field(fm: &str, wanted: &str) -> Field {
    let Some((_, lines)) = each(fm).into_iter().find(|(name, _)| *name == wanted) else { return Field::Missing };
    let value = name(&fm[lines.clone()]).map_or(lines.start, |(_, value)| lines.start + value);
    let mut r = Reader { s: &fm[..lines.end], at: value, end: value, comments: Vec::new() };
    match r.value() {
        // Something is left that belongs to none of the entries.
        Some(entries) if r.at >= lines.end => Field::List(List { entries, range: lines.start..r.end, comments: r.comments }),
        _ => Field::Unreadable,
    }
}

struct Reader<'a> {
    s: &'a str,
    at: usize,
    /// Where the last entry, or its closing bracket, ends.
    end: usize,
    comments: Vec<(usize, String)>,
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
        while self.at < self.s.len() && self.at_line_end() {
            if self.next() == Some('#') {
                self.comments.push((self.at, self.s[self.at..self.line_end()].trim_end().to_string()));
            }
            self.at = self.rest().find('\n').map_or(self.s.len(), |n| self.at + n + 1);
            self.skip_space();
        }
    }
    /// How far the text here stands from the start of its line.
    fn indent(&self) -> usize {
        self.at - self.s[..self.at].rfind('\n').map_or(0, |n| n + 1)
    }
    /// Whether an entry on a line of its own starts here.
    fn at_dash(&self) -> bool {
        self.rest().strip_prefix('-').is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
    }

    /// All entries, and then to the end of the property. None when that is not a plain list.
    fn value(&mut self) -> Option<Vec<String>> {
        self.skip_space();
        let same_line = !self.at_line_end();
        self.skip_blank_lines();
        let mut entries = Vec::new();
        if self.next() == Some('[') {
            self.at += 1;
            entries = self.brackets()?;
            self.end = self.at;
            self.skip_blank_lines();
        } else if same_line || self.at < self.s.len() && self.indent() > 0 && !self.at_dash() {
            entries.push(self.entry(0)?);
        } else {
            let indent = self.indent();
            while self.at_dash() && self.indent() == indent {
                self.at += 1;
                self.end = self.at;
                self.skip_blank_lines();
                // The entry can stand below its dash.
                entries.push(if self.at < self.s.len() && self.indent() > indent { self.entry(indent)? } else { String::new() });
            }
        }
        Some(entries)
    }

    /// An entry that ends with its line or goes on in lines with a deeper indent, and what is
    /// blank below it.
    fn entry(&mut self, indent: usize) -> Option<String> {
        let start = self.at;
        if let Some(text) = self.quoted() {
            self.end = self.at;
            self.skip_space();
            if self.at_line_end() {
                self.skip_blank_lines();
                return Some(text);
            }
            // A quote in the middle of a name.
            let line = &self.s[start..self.line_end()];
            let text = self.s[self.end..].starts_with(char::is_alphanumeric).then(|| bare(line))?;
            self.at = start + line.len();
            self.end = self.at;
            self.skip_blank_lines();
            return Some(text);
        }
        let mut text = String::new();
        loop {
            text = format!("{} {}", text, self.plain_line(false)?);
            self.skip_blank_lines();
            if self.at >= self.s.len() || self.indent() <= indent {
                return plain(&text);
            }
        }
    }

    /// The entries up to the closing bracket.
    fn brackets(&mut self) -> Option<Vec<String>> {
        let mut entries = Vec::new();
        loop {
            self.skip_blank_lines();
            let start = self.at;
            if self.next()? == ']' {
                self.at += 1;
                return Some(entries);
            }
            let quoted = self.quoted();
            let after = self.next();
            self.skip_blank_lines();
            entries.push(match quoted {
                Some(text) if self.rest().starts_with([',', ']']) => text,
                quoted => {
                    if quoted.is_some() && !after?.is_alphanumeric() {
                        return None;
                    }
                    self.at = start;
                    let mut text = String::new();
                    while !self.rest().starts_with([',', ']']) {
                        text = format!("{} {}", text, if quoted.is_some() { self.line_in_brackets() } else { self.plain_line(true)? });
                        self.skip_blank_lines();
                        self.next()?;
                    }
                    if quoted.is_some() {
                        bare(&text)
                    } else {
                        plain(&text)?
                    }
                }
            });
            if self.next() == Some(',') {
                self.at += 1;
            }
        }
    }

    /// The text up to a comment or the end of the line, or in brackets up to the next sign. None
    /// when it starts with a sign that means something else in YAML.
    fn plain_line(&mut self, in_brackets: bool) -> Option<&str> {
        let special = self.next().is_some_and(|c| "|>{}[]&*!%@`\"'".contains(c)) || self.at_dash() || self.rest().starts_with("? ");
        (!special).then(|| self.line_up_to_a_sign(in_brackets))
    }

    fn line_in_brackets(&mut self) -> &str {
        self.line_up_to_a_sign(true)
    }

    fn line_up_to_a_sign(&mut self, in_brackets: bool) -> &str {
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
        self.end = start + line[..end].trim_end().len();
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

/// An entry without quotes. YAML writes an empty one as `null` or `~`, and one with a name of its
/// own with a colon.
fn plain(text: &str) -> Option<String> {
    let text = text.trim();
    match text {
        "null" | "Null" | "NULL" | "~" => Some(String::new()),
        _ if text.contains(": ") || text.ends_with(':') => None,
        _ => Some(text.to_string()),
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
            ("\n  -\n    One\n  - # two\n\n    \"Two\"", ["One", "Two"]),
            ("\n  -\n  - Two", ["", "Two"]),
            ("\n  - \"\"\n  - null", ["", ""]),
            ("\n  - One\n    two\n  - \"Three\n    four\"", ["One two", "Three four"]),
            ("\n  - \"Levi\"s\n  - Acme", ["\"Levi\"s", "Acme"]),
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
        for unclear in [
            "[\"One\", \"Two\"\nurl: [no]",
            "[One",
            "[\"One, Two]",
            "[[One], Two]",
            "[One, Two] Three",
            "[\"One\" \"Two\"]",
            "[One: Two]",
            "\"One\", \"Two\"",
            "|\n  One\n  Two",
            "\n  - >-\n    One\n  - Two",
            "\n  - - One\n  - Two",
            "\n  -\n    - One",
            "\n  - One\n - Two",
            "\n  - One\n  Two",
            "\n  - \"One\n  - Two",
            "\n  - &one One\n  - *one",
            "\n  - !!str One",
            "\n  - name: One",
            "\n  one: Two",
        ] {
            assert_eq!(entries(&format!("brand: {}", unclear)), None, "{}", unclear);
        }
        assert_eq!(entries("'brand': [One]\n\"url\": [no]").unwrap(), ["One"]);
        assert_eq!(entries("brand: [One]\nbrand: [Two]").unwrap(), ["One"]);
    }

    #[test]
    fn where_the_properties_are() {
        for (note, expected) in [
            ("---\na: 1\n---\nb", Some("a: 1")),
            ("---\r\na: 1\r\nb: 2\r\n---\r\n", Some("a: 1\r\nb: 2")),
            ("\u{feff}\n---\na: 1\n---", Some("a: 1")),
            ("a\n---\nb: 1\n---\n", None),
            ("--- \na: 1\n---\t\r\nb", Some("a: 1")),
            ("---\na: 1\n---b: 2\n---\n", Some("a: 1\n---b: 2")),
            ("---\norder_id: \"1\"\n# Order 1\n\n---\n", Some("order_id: \"1\"")),
            ("---\norder_id: 1\n# Order a spare\n---\n# Order 1\n", Some("order_id: 1\n# Order a spare")),
            ("---\n# Order \n---\n# Order 1\n", Some("# Order ")),
            ("---\n---\n", Some("")),
            ("--- \na: 1", None),
            ("", None),
        ] {
            assert_eq!(properties(note).map(|r| &note[r]), expected, "{:?}", note);
        }
    }
    #[test]
    fn what_somebody_added() {
        let own = "mood: |\n  good\n\n  so far\n# mine\ntags:\n  - gift\n  - \"for: me\"\n---note: \"hello\"";
        let fm = format!("# top\ntype: order # one\n{}\nrating:\n  - 5 # two\n  # three\n  - 4\n# four\nurl: [a]\nurl: [b]", own);
        for fm in [fm.clone(), fm.replace('\n', "\r\n")] {
            let added = added(&fm);
            let texts: Vec<_> = added.iter().map(|(name, text)| (*name, text.as_str())).collect();
            let expected = [
                ("", "# top"),
                ("type", "# one"),
                ("", "mood: |\n  good\n\n  so far\n# mine"),
                ("", "tags:\n  - gift\n  - \"for: me\""),
                ("", "---note: \"hello\""),
                ("rating", "# two"),
                ("rating", "# three"),
                ("", "# four"),
                ("", "url: [b]"),
            ];
            assert_eq!(texts, expected);
        }
    }
}
