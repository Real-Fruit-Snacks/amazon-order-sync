//! Where each product of a note begins and ends, and where its review is. Reading, saving,
//! marking as posted, Regenerate and a sync all ask here, so that they mean the same words.
//!
//! There is a product where the heading of a review is, or its link, and what stands right above
//! belongs to it. The number in its link or picture says which one it is. People edit these
//! notes, so a line can be gone or stand twice. A section that nothing speaks for, or that two
//! things in it contradict, is not `clear`: it is not shown and not written to. Lines that belong
//! to no review are `loose`. Nothing here has to find a good place for them: the check in `owned`
//! stops every write that would lose one.

use crate::js::{self, find, re};
use crate::lists;
use crate::notes::{self, REVIEW_HEADER};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// `### Name of the product`
    Name,
    Picture,
    Features,
    Header,
    Link,
    /// `- [ ] Posted to Amazon?`
    Checkbox,
    /// The same line after somebody deleted the brackets.
    BareCheckbox,
    /// The `---` between two products.
    Rule,
    Text,
}

struct Row {
    kind: Kind,
    start: usize,
    /// Without the line break.
    end: usize,
    next: usize,
}

const CHECKBOX: &str = r"^[ \t]*[-*+][ \t]*\[([^\]\n]*)\][ \t]*(?=Posted to Amazon\?)";
const BARE_CHECKBOX: &str = r"^[ \t]*(?:[-*+][ \t]+)?(?=Posted to Amazon\?[ \t]*$)";
/// The link as the app writes it, or as Amazon does, or its text alone.
const LINK: &str = r"\[[^\]\n]*\]\([^)\n]*create-review[^)\n]*\)|\S*create-review\S*[?&]asin=\S*|\[[^\]\n]*Leave a Review on Amazon\]|^[^A-Za-z\n]*Leave a Review on Amazon[ \t]*$";
/// A picture as the app writes it: its own copy, or the address it could not load.
const PICTURE: &str = r"^!\[image\]\((?:null|undefined|data:[^)]*|(?:[a-z]+:)?//[^)]*|(?:\.\./)*assets/[^)]*)?\)[ \t]*$";
/// The app's own copy, as the app writes it.
const COPY: &str = r"^!\[image\]\((?:\.\./)*assets/[^/)]*\.[A-Za-z0-9]+\)[ \t]*$";
/// One of a file in the notes folder, in any way that editors write it.
const LOCAL_PICTURE: &str =
    r#"^!(?:\[[^\]\n]*\]\([ \t]*<?([^)>:"\n]*?)>?(?:[ \t]+"[^"\n]*")?[ \t]*\)|\[\[([^\]|:\n]*)(?:\|[^\]\n]*)?\]\])[ \t]*$"#;
/// Where Amazon keeps its pictures.
const AMAZON: &str = r"^(?:https?:)?//(?:[a-z0-9-]+\.)+(?:(?:media-amazon|ssl-images-amazon|images-amazon)\.com|amazon\.[a-z.]{2,6})/";
/// The app's link, for any store.
const OWN_LINK: &str = r"^\[✍️ Leave a Review on Amazon\]\(https://www\.[a-z.]+/review/create-review\?asin=[^)]*\)$";
/// The lines above the first product, and the properties with the same value.
const ORDER: [(&str, &str); 5] = [
    ("# Order ", "order_id"),
    ("**Order Date:**", "date"),
    ("**Total:**", "total"),
    ("**Status:**", "status"),
    ("**Ship To:**", "ship_to"),
];
/// What the app writes above the review of a product.
const TOP: [Kind; 3] = [Kind::Name, Kind::Picture, Kind::Features];
const LABELS: [&str; 3] = ["**Rating:**", "**Title:**", "**Review:**"];

/// `products` are the numbers of those in the note.
fn kind_of(line: &str, products: &[String]) -> Kind {
    let bare = line.trim_end();
    if bare == "---" {
        Kind::Rule
    } else if bare == "###" || line.starts_with("### ") || line.starts_with("###\t") {
        Kind::Name
    } else if line.starts_with("![") && (js::test(re(PICTURE, ""), line) || is_copy(line, products)) {
        Kind::Picture
    } else if bare == "#### Features" {
        Kind::Features
    } else if line.starts_with(REVIEW_HEADER) {
        Kind::Header
    } else if line.contains("Posted to Amazon?") && js::test(re(CHECKBOX, ""), line) {
        Kind::Checkbox
    } else if line.contains("Posted to Amazon?") && js::test(re(BARE_CHECKBOX, ""), line) {
        Kind::BareCheckbox
    } else if (line.contains("create-review") || line.contains("Leave a Review on Amazon")) && js::test(re(LINK, ""), line) {
        Kind::Link
    } else {
        Kind::Text
    }
}

fn rows(note: &str, from: usize, products: &[String]) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut start = from;
    for whole in note[from..].split_inclusive('\n') {
        let line = whole.trim_end_matches(['\r', '\n']);
        rows.push(Row { kind: kind_of(line, products), start, end: start + line.len(), next: start + whole.len() });
        start += whole.len();
    }
    // Features can read like a link or a checkbox. When the review has a heading and a link of its own,
    // such lines between the heading of the features and that one are not the app's.
    let (mut features, mut above) = (None, None);
    for n in 0..rows.len() {
        match rows[n].kind {
            Kind::Features => (features, above) = (Some(n), None),
            Kind::Name | Kind::Picture => (features, above) = (None, None),
            Kind::Header => above = features.take().map(|from| from..n),
            Kind::Link => {
                let is_like = |row: &&mut Row| matches!(row.kind, Kind::Link | Kind::Checkbox | Kind::BareCheckbox);
                rows[above.take().unwrap_or(n..n)].iter_mut().filter(is_like).for_each(|row| row.kind = Kind::Text);
            }
            _ => {}
        }
    }
    rows
}

/// Whether this is the app's own copy of the picture of one of the products.
fn is_copy(line: &str, products: &[String]) -> bool {
    number_in_picture(line).is_some_and(|number| products.iter().any(|asin| is(asin, number)))
}

/// Whether the app wrote this picture: its own copy for one of the products, or when it could not
/// load that, Amazon's or the few signs that a page has there until its picture has come.
fn is_picture(line: &str, products: &[String]) -> bool {
    let Some(at) = line.trim_end().strip_prefix("![image](").and_then(|rest| rest.strip_suffix(')')) else {
        return is_copy(line, products);
    };
    is_copy(line, products)
        || matches!(at, "" | "null" | "undefined")
        || js::test(re(AMAZON, "i"), at)
        || at.starts_with("data:") && at.len() < 500
}

/// Whether the app writes this line the same way into every note with these products. Nobody
/// loses anything when one of several is gone.
pub fn is_form(line: &str, products: &[String]) -> bool {
    matches!(line, "" | "---" | "#### Features" | REVIEW_HEADER | "## 📦 Items" | "**Title:**")
        || notes::PLACEHOLDER.lines().any(|own| own.trim() == line)
        || is_picture(line, products)
        || checkbox(line) == Some(("", ""))
        || js::test(re(OWN_LINK, ""), line) && products.iter().any(|asin| is(asin, number_in_link(line)))
}

/// The line in these words that the app would take for a part of the note itself.
pub fn part_in(words: &str) -> Option<&str> {
    let part = |line: &&str| !matches!(kind_of(line, &[]), Kind::Text | Kind::Rule | Kind::BareCheckbox);
    words.lines().find(|line| line.starts_with(notes::REVIEW_LINK)).or_else(|| words.lines().find(part))
}

/// Features without lines that the app would take for a part of the note itself. A `---` does no
/// harm there, and `rows` knows a link and a checkbox among them.
pub fn safe_features(features: &str) -> String {
    let is_part = |line: &str| matches!(kind_of(line, &[]), Kind::Name | Kind::Picture | Kind::Features | Kind::Header);
    let safe = |line: &str| if is_part(line) { format!(" {}", line) } else { line.to_string() };
    features.split('\n').map(safe).collect::<Vec<_>>().join("\n")
}

/// The sign in a checkbox, and what stands behind its line.
pub fn checkbox(line: &str) -> Option<(&str, &str)> {
    let found = find(re(CHECKBOX, ""), line)?;
    let (start, end) = found.groups.get(1).copied().flatten()?;
    Some((line[start..end].trim(), line[found.end + "Posted to Amazon?".len()..].trim()))
}

/// The number that `text` starts with. An item that came without one has `null` or `undefined`.
fn number<'a>(text: &'a str, end: &[char]) -> &'a str {
    text.split(end).next().filter(|number| !matches!(*number, "null" | "undefined")).unwrap_or("")
}

fn number_in_link(link: &str) -> &str {
    link.split_once("asin=").map_or("", |(_, rest)| number(rest, &[')', '&', ' ', '"', '>']))
}

/// Where the file of a picture is.
fn local_picture(line: &str) -> Option<&str> {
    let found = find(re(LOCAL_PICTURE, ""), line)?;
    let (start, end) = found.groups.into_iter().skip(1).flatten().next()?;
    Some(&line[start..end])
}

/// The number that a picture is named after, as the app's own copies are: nothing but the number and
/// one of the types that the app saves. In a line just as the app writes it, the type can be another
/// one, as in the first versions, and the name of an item without a number is empty.
fn number_in_picture(line: &str) -> Option<&str> {
    let (name, kind) = local_picture(line)?.rsplit(['/', '\\']).next()?.rsplit_once('.')?;
    let number = number(name, &[]);
    let saved = !number.is_empty() && crate::store::asset_type(&kind.to_lowercase()).is_some();
    (saved || js::test(re(COPY, ""), line)).then_some(number)
}

fn is(asin: &str, number: &str) -> bool {
    asin == number || notes::sanitize_id_str(asin) == number
}

pub struct Section<'a> {
    note: &'a str,
    /// Its place in the note's list of products.
    pub product: Option<usize>,
    /// Whether it is certain which product this is, and that all of it is of this one.
    pub clear: bool,
    /// The number in its link, or else in its picture.
    pub number: &'a str,
    pictured: bool,
    boxed: bool,
    /// Which parts of `TOP` it has, and which are below its link.
    top: [bool; 3],
    swallowed: [bool; 3],
    named: bool,
    pub name: &'a str,
    /// The lines between the name and the picture. Up to 3.2.0 the app wrote a name with line breaks as
    /// it was.
    pub below_name: &'a str,
    /// Where its picture is, as from the folder "Orders".
    pub image: &'a str,
    pub features: &'a str,
    review: Range<usize>,
    /// What somebody typed between the heading of the review and the link.
    pub above: &'a str,
    /// What somebody typed behind the checkbox, and below it.
    pub remark: &'a str,
    pub below: &'a str,
    checkbox: Option<Range<usize>>,
    pub posted: bool,
    /// The sign in the checkbox.
    pub mark: &'a str,
    /// All of it, and the part that the app writes: down to the link.
    pub text: &'a str,
    /// The lines that the app writes above the review.
    pub own: Vec<&'a str>,
    /// Lines in it that belong to nothing.
    pub loose: Vec<&'a str>,
}

/// The products of a note.
pub struct Layout<'a> {
    /// The product numbers in the note's properties. One can be empty.
    pub products: Vec<String>,
    pub sections: Vec<Section<'a>>,
    /// The lines above the first product: what the app says about the order, and the others.
    pub own: Vec<&'a str>,
    pub loose: Vec<&'a str>,
}

impl<'a> Layout<'a> {
    pub fn read(note: &'a str) -> Layout<'a> {
        let (properties, from) = lists::split(note).unwrap_or_default();
        let properties = &note[properties];
        let products = notes::products(properties);
        let rows = rows(note, from, &products);
        let starts = starts(note, &rows);
        let missing = starts.len() < products.len();
        let first = starts.first().copied().unwrap_or(rows.len());
        let mut layout = Layout { own: Vec::new(), loose: loose(note, &rows[..first]), sections: Vec::new(), products };
        layout.take_order(properties);
        for (n, start) in starts.iter().enumerate() {
            let end = starts.get(n + 1).copied().unwrap_or(rows.len());
            let mut section = Section::read(note, &rows[*start..end], &layout.products, missing);
            if let Some(before) = layout.sections.last_mut() {
                // When a checkbox is gone or in another place, what this one lacks may be among
                // the words of the one before.
                let mixed = (0..TOP.len()).any(|n| !section.top[n] && before.swallowed[n]);
                // Without a checkbox and without the `---` below it, nobody can tell where that ends.
                if mixed || !before.boxed && rows[start - 1].kind != Kind::Rule {
                    before.clear = false;
                    section.clear = false;
                }
            }
            layout.sections.push(section);
        }
        layout.assign();
        layout
    }

    /// Take what the app wrote about the order out of the loose lines. Up to 3.2.0 a value could
    /// go on in the lines below. The property has all of it.
    fn take_order(&mut self, properties: &str) {
        for (label, name) in ORDER {
            let Some(at) = self.loose.iter().position(|line| line.starts_with(label.trim_end())) else { continue };
            let whole = lists::text(properties, name).unwrap_or_default();
            let is_all = |end: &usize| lists::flat(&self.loose[at..*end].join(" ")[label.trim_end().len()..]) == whole;
            let end = (at + 1..=self.loose.len()).take(20).find(is_all).unwrap_or(at + 1);
            self.own.extend(self.loose.drain(at..end));
        }
    }

    /// Say which product each section is.
    fn assign(&mut self) {
        let whole = self.sections.len() == self.products.len();
        let numbers: Vec<&str> = self.sections.iter().map(|s| s.number).collect();
        let in_place = |n: usize| whole && is(&self.products[n], numbers[n]);
        // The place says which product it is only when all is clear and every number in its own.
        let ordered = whole && (0..numbers.len()).all(|n| self.sections[n].clear && (numbers[n].is_empty() || in_place(n)));
        let mut taken = vec![false; self.products.len()];
        for (n, section) in self.sections.iter_mut().enumerate() {
            let number = section.number;
            if number.is_empty() {
                section.clear &= ordered && section.named;
                section.product = ordered.then_some(n);
            } else {
                // An order can list one product twice. More sections than that claim its number
                // when a link was changed.
                let entries: Vec<usize> = (0..taken.len()).filter(|i| is(&self.products[*i], number)).collect();
                let claims = numbers.iter().filter(|other| **other == number).count();
                section.clear &= claims <= entries.len().max(1) && (section.pictured || !whole || in_place(n));
                section.product = entries.get(numbers[..n].iter().filter(|other| **other == number).count()).copied();
            }
            if let Some(n) = section.product.filter(|_| section.clear) {
                taken[n] = true;
            }
        }
        // The dashboard shows what is left as unclear.
        let mut left = (0..taken.len()).filter(|n| !taken[*n]);
        for section in self.sections.iter_mut().filter(|s| !s.clear) {
            section.product = left.next();
        }
    }

    pub fn asin(&self, section: &Section<'a>) -> &str {
        section.product.map_or(section.number, |n| self.products[n].as_str())
    }

    /// The place of the section of a product, when there is no doubt about it.
    pub fn find(&self, asin: &str) -> Option<usize> {
        self.sections.iter().position(|s| s.clear && !asin.is_empty() && self.asin(s) == asin)
    }
    pub fn of(&self, asin: &str) -> Option<&Section<'a>> {
        self.find(asin).map(|n| &self.sections[n])
    }

    /// The place of the section of each item of an order, given its number and its name on one line.
    pub fn place(&self, items: &[(String, String)]) -> Vec<Option<usize>> {
        let of = |(asin, name): &(String, String)| {
            // Without a number in it, a section of another name may be of the other product.
            let is = |s: &Section, name: &str| lists::flat(s.name) == name || s.whole_name() == name;
            let other = |s: &Section| !is(s, name) && items.iter().any(|(_, other)| is(s, other));
            self.find(asin).filter(|n| !self.sections[*n].number.is_empty() || !other(&self.sections[*n]))
        };
        let mut placed: Vec<Option<usize>> = items.iter().map(of).collect();
        // Items without a number, such as gift cards, have only their names, in the same order.
        let is_card = |n: &usize| self.sections[*n].clear && self.asin(&self.sections[*n]).is_empty();
        let mut cards: Vec<usize> = (0..self.sections.len()).filter(is_card).collect();
        let mut left: Vec<usize> = (0..items.len()).filter(|n| items[*n].0.is_empty()).collect();
        left.retain(|n| {
            let same = cards.iter().position(|card| {
                let (name, whole) = (lists::flat(self.sections[*card].name), self.sections[*card].whole_name());
                // The first line can be the whole name of another one.
                whole == items[*n].1 || name == items[*n].1 && !items.iter().any(|(_, other)| *other == whole)
            });
            placed[*n] = same.map(|card| cards.remove(card));
            same.is_none()
        });
        if let ([n], [card]) = (&left[..], &cards[..]) {
            placed[*n] = Some(*card);
        }
        placed
    }
}

/// The first row of each product.
fn starts(note: &str, rows: &[Row]) -> Vec<usize> {
    let mut starts = Vec::new();
    // The rows from here on belong to no review yet, or to one whose checkbox has not come.
    let (mut from, mut open) = (0, false);
    for (n, row) in rows.iter().enumerate() {
        match row.kind {
            Kind::Checkbox => (from, open) = (n + 1, false),
            Kind::Header | Kind::Link if !open || row.kind == Kind::Header => {
                let blank = |n: &usize| note[rows[*n].start..rows[*n].end].trim().is_empty();
                let last = |kind: Kind, to: usize| (from..to).rfind(|n| rows[*n].kind == kind);
                // Up from the heading: its features, the picture right above them, and then all
                // that follows the last `---`. Without that line, only the name.
                let mut start = last(Kind::Features, n).unwrap_or(n);
                start = (from..start).rfind(|n| !blank(n)).filter(|n| rows[*n].kind == Kind::Picture).unwrap_or(start);
                if let Some(rule) = last(Kind::Rule, start) {
                    start = rule + 1;
                } else if !open {
                    while start > from && (blank(&(start - 1)) || rows[start - 1].kind == Kind::Name) {
                        start -= 1;
                    }
                }
                starts.push(start);
                (from, open) = (n + 1, true);
            }
            _ => {}
        }
    }
    starts
}

/// The lines with something in them.
fn loose<'a>(note: &'a str, rows: &[Row]) -> Vec<&'a str> {
    rows.iter().filter(|row| row.kind != Kind::Rule).map(|row| note[row.start..row.end].trim()).filter(|line| !line.is_empty()).collect()
}

impl<'a> Section<'a> {
    /// `missing` says that one of the `products` has no section.
    fn read(note: &'a str, rows: &[Row], products: &[String], missing: bool) -> Section<'a> {
        let text = |range: Range<usize>| note[range.start..range.end.max(range.start)].trim();
        let line = |n: usize| &note[rows[n].start..rows[n].end];
        let top = rows.iter().position(|r| matches!(r.kind, Kind::Header | Kind::Link)).unwrap_or(0);
        let link = (top..rows.len()).find(|n| rows[*n].kind == Kind::Link);
        let header = Some(top).filter(|n| rows[*n].kind == Kind::Header);

        // Above the review: one name, one picture and the features. Whatever else is there, or
        // there twice, is loose.
        let only = |kind: Kind, to: usize| {
            let mut all = (0..to).filter(|n| rows[*n].kind == kind);
            all.next().filter(|_| all.next().is_none())
        };
        // The app writes the features right below the picture. One of them can look like that heading.
        let below_picture = only(Kind::Picture, top).and_then(|n| (n + 1..top).find(|n| !line(*n).trim().is_empty()));
        let last = (0..top).rfind(|n| rows[*n].kind == Kind::Features);
        let features = below_picture.filter(|n| rows[*n].kind == Kind::Features).or(last);
        let picture = only(Kind::Picture, features.unwrap_or(top));
        let name = only(Kind::Name, picture.or(features).unwrap_or(top));
        // Somebody can have put another picture there.
        let own_picture = picture.filter(|n| is_picture(line(*n), products));
        let own = [name, own_picture, features];
        let above_features = features.filter(|_| header.is_some()).unwrap_or(top);
        let is_own = |n: &usize| *n >= above_features || own.contains(&Some(*n));
        let (written, others): (Vec<usize>, Vec<usize>) = (0..=top).chain(link.filter(|n| *n > top)).partition(is_own);
        // With the picture below them, these can be a part of the name.
        let below_name = name.zip(picture).map_or(0..0, |(name, picture)| name + 1..picture);
        let others = others.into_iter().filter(|n| !below_name.contains(n)).collect();
        let lines = |all: Vec<usize>| all.into_iter().flat_map(|n| loose(note, &rows[n..=n])).collect::<Vec<&str>>();
        let mut left = lines(others);

        // Words can stand on the line of the heading or of the link.
        let next_text = |at: usize, row: usize| if text(at..rows[row].end).is_empty() { rows[row].next } else { at };
        let after_header = header.map_or(rows[top].start, |n| rows[n].start + REVIEW_HEADER.len());
        let token = link.and_then(|n| find(re(LINK, ""), line(n)).map(|m| rows[n].start + m.start..rows[n].start + m.end));
        let start = match (&token, link) {
            (Some(token), Some(row)) => next_text(token.end, row),
            _ => next_text(after_header, top),
        };
        let from = link.unwrap_or(top);
        let boxes: Vec<usize> = (from..rows.len()).filter(|n| rows[*n].kind == Kind::Checkbox).collect();
        let boxed = boxes.first().copied().or_else(|| (from..rows.len()).rfind(|n| rows[*n].kind == Kind::BareCheckbox));
        // It ends with its last `---`. Without a checkbox, words can follow a line that somebody
        // typed.
        let rule = (boxed.unwrap_or(from)..rows.len()).rfind(|n| rows[*n].kind == Kind::Rule);
        let rule = rule.filter(|n| boxed.is_some() || text(rows[*n].end..rows[rows.len() - 1].end).is_empty());
        let end = rule.map_or(rows[rows.len() - 1].next, |n| rows[n].start);
        left.extend(rule.into_iter().flat_map(|n| loose(note, &rows[n..])));
        let stop = boxed.map_or_else(|| start + note[start..end.max(start)].trim_end().len(), |n| rows[n].start);

        let marker = boxed.map(|n| {
            let pattern = if rows[n].kind == Kind::Checkbox { CHECKBOX } else { BARE_CHECKBOX };
            rows[n].start..rows[n].start + find(re(pattern, ""), line(n)).map_or(0, |m| m.end)
        });
        if let Some(token) = token.as_ref().filter(|_| header.is_none()) {
            // Typed in front of a link that has no heading above it.
            left.extend(Some(text(rows[top].start..token.start)).filter(|typed| !typed.is_empty()));
        }
        let linked = token.as_ref().map_or("", |t| number_in_link(&note[t.clone()]));
        let pictured = own_picture.and_then(|n| number_in_picture(line(n))).unwrap_or("");
        let mark = boxed.and_then(|n| checkbox(line(n))).map_or("", |(mark, _)| mark);
        // The rest of a product that has lost its top looks like a part of this one.
        let below = || rows[from + 1..].iter();
        let linked_again = below().any(|r| note[r.start..r.end].starts_with(notes::REVIEW_LINK));
        // Between the heading and the link there are only words.
        let together = rows[top..from].iter().skip(1).all(|r| matches!(r.kind, Kind::Text | Kind::BareCheckbox));
        let once = |label: &&'static str| rows.iter().filter(|r| note[r.start..r.end].starts_with(*label)).count() < 2;
        let single = || LABELS.iter().all(once) && !below().any(|r| matches!(r.kind, Kind::Picture | Kind::Features));
        Section {
            note,
            product: None,
            clear: (header.is_some() || name.is_some())
                && together
                && !linked_again
                && boxes.len() < 2
                && (linked.is_empty() || pictured.is_empty() || is(linked, pictured))
                && (!missing || single()),
            number: if linked.is_empty() { pictured } else { linked },
            pictured: !pictured.is_empty(),
            boxed: !boxes.is_empty(),
            top: [name, picture, features].map(|n| n.is_some()),
            swallowed: TOP.map(|kind| below().any(|r| r.kind == kind)),
            named: name.is_some(),
            name: name.map_or("", |n| line(n)[3..].trim()),
            below_name: if below_name.is_empty() { "" } else { note[rows[below_name.start].start..rows[below_name.end].start].trim_end() },
            image: own_picture.map_or("", |n| {
                let app = || line(n).trim_end().strip_prefix("![image](").and_then(|rest| rest.strip_suffix(')'));
                let at = local_picture(line(n)).or_else(app).unwrap_or("");
                Some(at.trim_start_matches("../")).filter(|at| at.starts_with("assets/")).unwrap_or(at)
            }),
            features: features.filter(|_| header.is_some()).map_or("", |n| text(rows[n].end..rows[top].start)),
            review: start..stop.max(start),
            above: header.and(token.as_ref()).map_or("", |t| text(after_header..t.start)),
            remark: boxed.map_or("", |n| line(n).split_once("Posted to Amazon?").map_or("", |(_, remark)| remark.trim_end())),
            below: boxed.map_or("", |n| text(rows[n].next..end)),
            posted: matches!(mark, "x" | "X"),
            mark,
            checkbox: marker,
            text: &note[rows[0].start..rows[rows.len() - 1].next],
            own: lines(written),
            loose: left,
        }
    }

    /// Its name with the lines below it.
    pub fn whole_name(&self) -> String {
        lists::flat(&format!("{} {}", self.name, self.below_name))
    }

    /// The words of the review with its rating and title, as they stand in the note.
    pub fn review(&self) -> &'a str {
        self.note[self.review.clone()].trim()
    }

    /// The note with these lines as the review here.
    pub fn with_text(&self, review: &str) -> String {
        let checkbox = if self.checkbox.is_none() { format!("- [ ] Posted to Amazon?{}", self.gap()) } else { String::new() };
        let new = self.with_its_line_ends(&format!("\n{}\n{}", review, checkbox));
        format!("{}{}{}", &self.note[..self.review.start], new, &self.note[self.review.end..])
    }

    /// The end of a line that is put behind the review.
    fn gap(&self) -> &str {
        let rest = &self.note[self.review.end..];
        if rest.is_empty() || rest.starts_with(['\r', '\n']) {
            ""
        } else {
            "\n"
        }
    }

    /// `text` with the line ends that the note has.
    fn with_its_line_ends(&self, text: &str) -> String {
        let text = text.replace("\r\n", "\n");
        if self.note.contains("\r\n") {
            text.replace('\n', "\r\n")
        } else {
            text
        }
    }

    /// The note with this product marked as posted or not.
    pub fn with_checkbox(&self, posted: bool) -> String {
        let mut note = self.note.to_string();
        match &self.checkbox {
            _ if self.posted == posted => {}
            Some(at) => note.replace_range(at.clone(), if posted { "- [x] " } else { "- [ ] " }),
            None => note.insert_str(self.review.end, &self.with_its_line_ends(&format!("\n- [x] Posted to Amazon?{}", self.gap()))),
        }
        note
    }
}
