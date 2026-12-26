//! Where each product of a note begins and ends, and where its review is. Reading, saving,
//! marking as posted, Regenerate and a sync all ask here, so that they mean the same words.
//!
//! People edit these notes: a heading, a link, a checkbox or a whole product can be gone, and a
//! review can hold lines that look like one of them. The number in its link or picture says
//! whose a section is. Its place counts only when the note has as many review sections as
//! products and nothing in it names another one. A section that stays in doubt has no product,
//! or is not `clear`, and is never written to.

use crate::js::{self, find, re};
use crate::lists::{self, Field};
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

const TITLE: &str = "**Title:**";

fn rows(note: &str, from: usize) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut start = from;
    while start < note.len() {
        let next = note[start..].find('\n').map_or(note.len(), |n| start + n + 1);
        let line = note[start..next].trim_end_matches(['\r', '\n']);
        let bare = line.trim_end();
        let kind = if bare == "---" {
            Kind::Rule
        } else if bare == "###" || line.starts_with("### ") || line.starts_with("###\t") {
            Kind::Name
        } else if line.starts_with("![image](") {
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
        };
        rows.push(Row { kind, start, end: start + line.len(), next });
        start = next;
    }
    rows
}

/// Rows that belong together: from a heading, or from the end of a product, to the next.
#[derive(Clone)]
struct Part {
    rows: Range<usize>,
    named: bool,
    boxed: bool,
    /// It has the line of a checkbox, with its brackets or without.
    ended: bool,
    /// The first and the highest of picture, features, heading and link, in the app's order.
    marks: Option<(u8, u8)>,
}

impl Part {
    fn new(all: &[Row], rows: Range<usize>) -> Part {
        let marks = || {
            all[rows.clone()].iter().filter_map(|r| match r.kind {
                Kind::Picture => Some(0),
                Kind::Features => Some(1),
                Kind::Header => Some(2),
                Kind::Link => Some(3),
                _ => None,
            })
        };
        Part {
            named: all[rows.start].kind == Kind::Name,
            boxed: all[rows.clone()].iter().any(|r| r.kind == Kind::Checkbox),
            ended: all[rows.clone()].iter().any(|r| matches!(r.kind, Kind::Checkbox | Kind::BareCheckbox)),
            marks: marks().next().zip(marks().max()),
            rows,
        }
    }
    /// It has the heading or the link of a review.
    fn is_review(&self) -> bool {
        self.marks.is_some_and(|(_, last)| last >= 2)
    }
    /// It may be a product whose review heading and link are gone, or words of the one before it.
    fn may_be_product(&self) -> bool {
        self.named || self.marks.is_some_and(|(_, last)| last >= 1)
    }
}

/// Whether no words stand between the heading of a product and its picture, features or review.
/// Such a heading may be a line of the review above.
fn begins_well(note: &str, part: &[Row]) -> bool {
    let after_name = |r: &&Row| r.kind != Kind::Name && !note[r.start..r.end].trim().is_empty();
    part.iter().find(after_name).is_none_or(|r| r.kind != Kind::Text)
}

/// Whether something that looks like a product stands outside every review. The number of reviews
/// then says nothing about which product each of them is of.
fn has_stray(parts: &[Part]) -> bool {
    let mut in_review = false;
    parts.iter().any(|part| {
        let stray = !in_review && !part.is_review() && part.may_be_product() && (part.boxed || part.marks.is_some());
        in_review = (in_review || part.is_review()) && !part.boxed;
        stray
    })
}

fn parts(rows: &[Row]) -> Vec<Part> {
    let mut cuts = vec![0];
    for i in 1..rows.len() {
        let start = cuts[cuts.len() - 1];
        let in_review = |r: &Row| matches!(r.kind, Kind::Header | Kind::Link);
        let is_mark = |r: &Row| in_review(r) || matches!(r.kind, Kind::Name | Kind::Picture | Kind::Features);
        // Text right below a checkbox still belongs to it.
        let after_checkbox = || {
            let last = rows[start..i].iter().rfind(|r| r.kind != Kind::Text);
            last.is_some_and(|r| matches!(r.kind, Kind::Checkbox | Kind::BareCheckbox))
        };
        if rows[i].kind == Kind::Name || rows[i - 1].kind == Kind::Rule || is_mark(&rows[i]) && after_checkbox() {
            cuts.push(i);
        } else if rows[i].kind == Kind::Header {
            // Another review without a heading or a line before it. Its picture and features are
            // right above.
            if let Some(last) = rows[start..i].iter().rposition(in_review) {
                let above = start + last + 1..i;
                let features = rows[above.clone()].iter().rposition(|r| r.kind == Kind::Features).map(|n| above.start + n);
                let blank = |r: &Row| r.kind == Kind::Text && r.start == r.end;
                let picture = features.and_then(|f| rows[above.start..f].iter().rposition(|r| !blank(r)).map(|n| above.start + n));
                cuts.push(picture.filter(|p| rows[*p].kind == Kind::Picture).or(features).unwrap_or(i));
            }
        }
    }
    cuts.push(rows.len());
    cuts.windows(2).filter(|w| w[0] < w[1]).map(|w| Part::new(rows, w[0]..w[1])).collect()
}

/// Features can hold a `---` line. Such a product goes on in the part with its review.
fn joined(parts: &[Part]) -> Vec<Part> {
    let mut out: Vec<Part> = Vec::new();
    for part in parts {
        let goes_on = |before: &Part| {
            !part.named && !before.ended && before.marks.zip(part.marks).is_some_and(|((_, last), (first, _))| last < first)
        };
        let before = out.iter().rposition(|p| p.may_be_product() || p.boxed);
        match before.filter(|n| goes_on(&out[*n])) {
            Some(n) => {
                let marks = out[n].marks.zip(part.marks).map(|(a, b)| (a.0, b.1));
                let whole = Part { rows: out[n].rows.start..part.rows.end, marks, named: out[n].named, ..part.clone() };
                out.truncate(n);
                out.push(whole);
            }
            None => out.push(part.clone()),
        }
    }
    out
}

pub struct Section<'a> {
    note: &'a str,
    /// Its place in the note's list of products.
    pub product: Option<usize>,
    /// Whether it is certain that all of it belongs to this product.
    pub clear: bool,
    pub name: &'a str,
    pub features: &'a str,
    picture: &'a str,
    link: &'a str,
    span: Range<usize>,
    /// The review, from the link to the checkbox. None when its heading and its link are gone.
    review: Option<Range<usize>>,
    /// What somebody typed between the heading of the review and the link.
    pub above: &'a str,
    /// What somebody typed behind the checkbox, and below it.
    pub remark: &'a str,
    pub below: &'a str,
    /// Without the heading of the review: text that may be a part of it.
    pub loose: &'a str,
    checkboxes: Vec<Range<usize>>,
    pub posted: bool,
}

/// The products of a note.
pub struct Layout<'a> {
    /// The product numbers in the note's properties. One can be empty.
    pub products: Vec<String>,
    pub sections: Vec<Section<'a>>,
}

impl<'a> Layout<'a> {
    pub fn read(note: &'a str) -> Layout<'a> {
        let properties = lists::properties(note);
        let products = match properties.clone().map(|r| lists::field(&note[r], "asin")) {
            Some(Field::List(list)) => list.entries,
            _ => Vec::new(),
        };
        let from = properties.map_or(0, |r| note[r.end..].find("---").map_or(r.end, |n| r.end + n + 3));
        let rows = rows(note, from);
        let parts = if rows.is_empty() { Vec::new() } else { parts(&rows) };
        let complete = |parts: &Vec<Part>| {
            !products.is_empty() && parts.iter().filter(|p| p.is_review()).count() == products.len() && !has_stray(parts)
        };
        let whole = Some(joined(&parts)).filter(complete);
        // When the numbers differ, every part that may be a product counts as one.
        let counted = whole.is_some() || complete(&parts);
        let parts = whole.unwrap_or(parts);
        let mut sections = Vec::new();
        let mut current: Option<(Range<usize>, bool, bool)> = None;
        for part in &parts {
            let starts = part.is_review() || !counted && part.may_be_product();
            match &mut current {
                Some((span, boxed, clear)) if !starts => {
                    *clear &= !(part.boxed && *boxed);
                    *boxed |= part.boxed;
                    span.end = part.rows.end;
                }
                _ if starts => {
                    let mut sure = true;
                    if let Some((span, boxed, clear)) = current.take() {
                        // Without its checkbox and the `---`, and before something that is not
                        // surely a product, nobody can tell where it ends.
                        let closed = boxed && rows[part.rows.start - 1].kind == Kind::Rule;
                        sure = closed || !part.is_review() || begins_well(note, &rows[part.rows.clone()]);
                        sections.push(Section::read(note, &rows[span], clear && sure && (boxed || part.is_review())));
                    }
                    current = Some((part.rows.clone(), part.boxed, sure));
                }
                _ => {}
            }
        }
        if let Some((span, _, clear)) = current {
            sections.push(Section::read(note, &rows[span], clear));
        }
        // With a product missing, a second title is the rest of its review.
        if sections.len() != products.len() {
            let titles = |s: &Section| note[s.span.clone()].lines().filter(|l| l.starts_with(TITLE)).count();
            sections.iter_mut().for_each(|s| s.clear &= titles(s) < 2);
        }
        let mut layout = Layout { products, sections };
        layout.assign(counted);
        layout
    }

    fn assign(&mut self, counted: bool) {
        let mut taken = vec![false; self.products.len()];
        let names: Vec<&str> = self.sections.iter().map(|s| s.name).collect();
        for section in &mut self.sections {
            section.product = (0..taken.len()).find(|n| !taken[*n] && section.names(&self.products[*n]));
            if let Some(n) = section.product {
                taken[n] = true;
            }
        }
        if !counted {
            return;
        }
        for (n, section) in self.sections.iter_mut().enumerate() {
            let text = &section.note[section.span.clone()];
            let another = |(i, asin): (usize, &String)| i != n && !asin.is_empty() && text.contains(asin.as_str());
            let named = section.number().is_some() || self.products.iter().enumerate().any(another);
            // Two with one heading may be a product and its copy.
            let copied = !section.name.is_empty() && names.iter().filter(|name| **name == section.name).count() > 1;
            if section.product.is_none() && !taken[n] && !named && !copied {
                section.product = Some(n);
            }
        }
    }

    /// The section of a product, when there is no doubt about it.
    pub fn of(&self, asin: &str) -> Option<&Section<'a>> {
        self.section(asin).filter(|s| s.clear)
    }

    /// The section of a product, even if some of it may belong to another.
    pub fn section(&self, asin: &str) -> Option<&Section<'a>> {
        match self.products.iter().position(|a| a == asin && !a.is_empty()) {
            Some(n) => self.sections.iter().find(|s| s.product == Some(n)),
            None => self.sections.iter().find(|s| s.names(asin)),
        }
    }
}

fn number_in(link: &str) -> Option<&str> {
    let number = link.split_once("asin=")?.1.split([')', '&', ' ', '"', '>']).next()?;
    // An item that came without a number has this one in its link.
    Some(number).filter(|n| !n.is_empty() && *n != "undefined")
}

impl<'a> Section<'a> {
    fn read(note: &'a str, rows: &[Row], clear: bool) -> Section<'a> {
        let first = |kind: Kind| rows.iter().position(|r| r.kind == kind);
        let text = |range: Range<usize>| note[range.start..range.end.max(range.start)].trim();
        let line = |n: Option<usize>| n.map_or("", |n| &note[rows[n].start..rows[n].end]);
        let header = first(Kind::Header);
        let link = rows.iter().enumerate().position(|(n, r)| r.kind == Kind::Link && header.is_none_or(|h| n > h));
        let link = link.filter(|n| !rows[header.unwrap_or(0)..*n].iter().any(|r| r.kind == Kind::Checkbox));
        let review = header.or(link);
        let from = link.or(header).unwrap_or(0);

        let mut checkboxes: Vec<usize> = (from..rows.len()).filter(|n| rows[*n].kind == Kind::Checkbox).collect();
        if checkboxes.is_empty() {
            checkboxes.extend((from..rows.len()).rfind(|n| rows[*n].kind == Kind::BareCheckbox));
        }
        // The section ends with the last `---` line. Without a checkbox, words can follow a line
        // that somebody typed.
        let last_rule = rows.iter().rposition(|r| r.kind == Kind::Rule).filter(|n| *n > checkboxes.last().copied().unwrap_or(from));
        let last_rule = last_rule.filter(|n| !checkboxes.is_empty() || note[rows[*n].end..rows[rows.len() - 1].end].trim().is_empty());
        let end = last_rule.map_or(rows[rows.len() - 1].next, |n| rows[n].start);

        // Words can stand on the line of the heading or of the link.
        let after_header = header.map(|n| rows[n].start + REVIEW_HEADER.len());
        let token = link.and_then(|n| {
            let found = find(re(LINK, ""), line(link))?;
            Some(rows[n].start + found.start..rows[n].start + found.end)
        });
        let next_text = |at: usize, row: usize| if text(at..rows[row].end).is_empty() { rows[row].next } else { at };
        let start = match (&token, link, after_header, header) {
            (Some(token), Some(row), _, _) => Some(next_text(token.end, row)),
            (_, _, Some(at), Some(row)) => Some(next_text(at, row)),
            _ => None,
        };
        let stop = checkboxes.first().map(|n| rows[*n].start);
        let own = start.map(|start| {
            let stop = stop.unwrap_or_else(|| start + note[start..end.max(start)].trim_end().len());
            start..stop.max(start)
        });

        let features = first(Kind::Features).filter(|n| review.is_none_or(|r| *n < r));
        let picture = first(Kind::Picture).filter(|n| review.is_none_or(|r| *n < r));
        let head = features.or(picture).or(first(Kind::Name).filter(|n| *n == 0)).map_or(rows[0].start, |n| rows[n].end);
        // Without the heading of the review, words above the link may be features or not.
        let loose = match (header, link) {
            (Some(_), _) => head..head,
            (None, Some(link)) => head..rows[link].start,
            (None, None) => head..stop.unwrap_or(end),
        };
        let marker = |n: usize| {
            let pattern = if rows[n].kind == Kind::Checkbox { CHECKBOX } else { BARE_CHECKBOX };
            let len = find(re(pattern, ""), line(Some(n))).map_or(0, |m| m.end);
            rows[n].start..rows[n].start + len
        };
        let ticked = |n: &usize| js::test(re(r"\[\s*[xX]\s*\]\s*$", ""), &note[marker(*n)]);
        // A link to another product inside a review means that the lines between the two are gone.
        let number = |n: usize| find(re(LINK, ""), line(Some(n))).and_then(|m| number_in(m.text(line(Some(n)))));
        let strange = |n: usize| rows[n].kind == Kind::Link && number(n).is_some() && number(n) != link.and_then(number);
        let between = header.zip(link).map_or(0..0, |(h, l)| h..l);
        let ended = rows.iter().position(|r| matches!(r.kind, Kind::Checkbox | Kind::BareCheckbox)).unwrap_or(rows.len());
        let once = |kind: Kind| rows[..review.unwrap_or(0)].iter().filter(|r| r.kind == kind).count() < 2;
        let clear = clear
            && once(Kind::Picture)
            && once(Kind::Features)
            && !rows[ended..].iter().any(|r| note[r.start..r.end].starts_with(TITLE))
            && !(link.map_or(0, |l| l + 1)..rows.len()).any(strange)
            && !rows[between].iter().any(|r| matches!(r.kind, Kind::Picture | Kind::Features));
        Section {
            note,
            product: None,
            clear,
            name: if rows[0].kind == Kind::Name { line(Some(0))[3..].trim() } else { "" },
            features: features.zip(review).map_or("", |(f, r)| text(rows[f].end..rows[r].start)),
            picture: line(picture),
            link: token.as_ref().map_or("", |t| &note[t.clone()]),
            span: rows[0].start..rows[rows.len() - 1].next,
            above: after_header.zip(token.as_ref()).map_or("", |(a, t)| text(a..t.start)),
            remark: checkboxes.first().map_or("", |n| note[marker(*n).end + "Posted to Amazon?".len()..rows[*n].end].trim_end()),
            below: checkboxes.first().map_or("", |n| text(rows[*n].next..end)),
            loose: text(loose),
            review: own,
            posted: checkboxes.iter().any(ticked),
            checkboxes: checkboxes.iter().map(|n| marker(*n)).collect(),
        }
    }

    /// Whether the link, or else the picture, is of this product.
    fn names(&self, asin: &str) -> bool {
        let ends = |rest: &str| !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if asin.is_empty() {
            return false;
        }
        match self.link.split_once("asin=") {
            Some((_, number)) => number.strip_prefix(asin).is_some_and(ends),
            None => self.number() == Some(&notes::sanitize_id_str(asin)),
        }
    }

    /// The number in the link, or else in the picture.
    fn number(&self) -> Option<&'a str> {
        if self.link.contains("asin=") {
            return number_in(self.link);
        }
        Some(self.picture.split_once("assets/")?.1.rsplit_once('.')?.0).filter(|n| !n.is_empty())
    }

    /// Whether all that the owner wrote here is in `other` as well.
    pub fn is_copy_of(&self, other: &Section) -> bool {
        let words = |s: &Section| [s.review(), s.above, s.remark, s.below, s.loose].map(String::from);
        words(self) == words(other) && (other.posted || !self.posted)
    }

    pub fn has_review(&self) -> bool {
        self.review.is_some()
    }

    /// The words of the review with its rating and title, as they stand in the note.
    pub fn review(&self) -> &'a str {
        self.review.clone().map_or("", |r| self.note[r].trim())
    }

    /// The note with another review here.
    pub fn with_review(&self, review: &str) -> Option<String> {
        let at = self.review.clone()?;
        let checkbox = if self.checkboxes.is_empty() { "- [ ] Posted to Amazon?" } else { "" };
        Some(format!("{}\n{}\n{}{}", &self.note[..at.start], review, checkbox, &self.note[at.end..]))
    }

    /// The note with this product marked as posted or not. None without a place for a checkbox.
    pub fn with_checkbox(&self, posted: bool) -> Option<String> {
        let mut note = self.note.to_string();
        if posted {
            match (self.checkboxes.first(), &self.review) {
                _ if self.posted => {}
                (Some(at), _) => note.replace_range(at.clone(), "- [x] "),
                (None, Some(review)) => note.insert_str(review.end, "\n- [x] Posted to Amazon?"),
                (None, None) => return None,
            }
        } else if self.posted {
            for at in self.checkboxes.iter().rev() {
                note.replace_range(at.clone(), "- [ ] ");
            }
        }
        Some(note)
    }
}
