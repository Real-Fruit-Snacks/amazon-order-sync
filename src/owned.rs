//! The last look before a note is written over. Whatever the app read in the old note and however
//! it made the new one: all that is the owner's has to be in the new note, with the same product,
//! apart from what this write is meant to change. Otherwise the old file stays as it is.
//!
//! The owner's are the words, stars and ticks in the reviews, what is typed around them, the
//! stars, votes and tones in the properties, and every line or property that the app does not
//! write. The rest the app can write again: the names, pictures and features of the products and
//! what an order says about itself.

use crate::lists::{self, Field};
use crate::notes;
use crate::sections::{self, Layout};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum What {
    /// A line of a review, and the line with its stars.
    Words,
    Stars,
    Features,
    /// Typed above the link, behind the checkbox or below it.
    Beside,
    Posted,
    /// From the lists in the properties.
    Rating,
    Votes,
    Tone,
    /// Another property, or a comment.
    Property,
    /// A line that belongs to no product, or nobody can tell to which.
    Loose,
}

#[derive(PartialEq, Eq, Hash)]
struct Owned {
    /// The number of the product. Items without one have an empty one.
    of: String,
    what: What,
    text: String,
}

/// What a write changes in one product.
#[derive(Default)]
pub struct Meant {
    pub asin: String,
    pub what: Vec<What>,
    /// The review that is written. It has to be there when the note is read again.
    pub review: Option<String>,
}

impl Meant {
    pub fn new(asin: &str, what: &[What]) -> Meant {
        Meant { asin: asin.into(), what: what.to_vec(), review: None }
    }
    /// Another review, with other stars when there are some.
    pub fn review(asin: &str, title: &str, text: &str, rating: Option<f64>) -> Meant {
        let what = if rating.is_some() { vec![What::Words, What::Stars] } else { vec![What::Words] };
        Meant { asin: asin.into(), what, review: Some(notes::review_lines(title, text)) }
    }
}

/// The words in a line of a review, without the labels that the app writes.
fn words(line: &str) -> Vec<(What, String)> {
    let line = line.replace("**Review:**", " ");
    let mut words = line.trim();
    let mut found = Vec::new();
    if words.starts_with("**Rating:**") {
        let stars = notes::rating_line(words);
        words = &words[stars.as_ref().map_or("**Rating:**".len(), |stars| stars.len())..];
        found.extend(stars.map(|stars| (What::Stars, stars)));
    }
    let words = words.trim();
    if !words.is_empty() && words != "**Title:**" && Some(words) != notes::PLACEHOLDER.lines().next() {
        found.push((What::Words, words.into()));
    }
    found
}

fn owned(note: &str, layout: &Layout) -> HashSet<Owned> {
    let mut all = HashSet::new();
    let mut add = |of: &str, what: What, text: &str| {
        all.insert(Owned { of: of.into(), what, text: text.into() });
    };
    let mut add_loose = |line: &str| match sections::checkbox(line) {
        Some((true, _)) => add("", What::Loose, line),
        Some((false, "")) => {}
        _ if sections::is_picture(line, &layout.products) => {}
        _ => words(line).iter().for_each(|(_, words)| add("", What::Loose, words)),
    };
    layout.loose.iter().for_each(|line| add_loose(line));
    for section in &layout.sections {
        if section.clear {
            section.loose.iter().for_each(|line| add_loose(line));
        } else {
            section.text.lines().map(str::trim).filter(|line| !line.is_empty() && *line != "---").for_each(&mut add_loose);
        }
    }
    for section in layout.sections.iter().filter(|s| s.clear) {
        let asin = layout.asin(section);
        section.review().lines().flat_map(words).for_each(|(what, words)| add(asin, what, &words));
        for line in [section.above, section.remark, section.below].iter().flat_map(|text| text.lines()) {
            if !line.trim().is_empty() {
                add(asin, What::Beside, line.trim());
            }
        }
        let features = notes::kept_features(section.features).unwrap_or_default();
        features.lines().filter(|line| !line.trim().is_empty()).for_each(|line| add(asin, What::Features, line.trim()));
        if section.posted {
            add(asin, What::Posted, "Posted to Amazon?");
        }
    }
    let properties = notes::frontmatter(note).unwrap_or_default();
    for (name, what) in [("rating", What::Rating), ("helpful_votes", What::Votes), ("tone", What::Tone)] {
        match (notes::values(properties, name, &layout.products), lists::field(properties, name)) {
            (Ok(values), _) => {
                for (asin, value) in layout.products.iter().zip(values).filter(|(_, value)| !matches!(value.as_str(), "" | "0")) {
                    add(asin, what, &format!("{}: {}", name, value));
                }
            }
            // Nobody can tell whose the values are.
            (_, Field::List(list)) => add("", What::Loose, properties[list.range].trim()),
            _ => add("", What::Loose, &format!("{}:", name)),
        }
    }
    lists::strange(properties).iter().for_each(|line| add("", What::Loose, line));
    lists::added(properties).iter().for_each(|(_, text)| add("", What::Property, text));
    all
}

/// Whether `new` may be written over `old`. The reason when it may not.
pub fn check(old: &str, new: &str, meant: &[Meant]) -> Result<(), String> {
    let (before, after) = (Layout::read(old), Layout::read(new));
    let (was, is) = (owned(old, &before), owned(new, &after));
    let is_meant = |o: &Owned| meant.iter().any(|m| m.asin == o.of && m.what.contains(&o.what));

    // A loose line may be one of the app's own, and be back in its place.
    let own = after.sections.iter().flat_map(|s| s.head.lines().filter(|line| !s.above.contains(line.trim())));
    // The way to a picture is another one from another folder.
    let plain = |line: &str| line.trim().replace("../", "");
    let own: HashSet<String> =
        own.chain(after.head.lines()).chain(notes::frontmatter(new).unwrap_or_default().lines()).map(plain).collect();
    let properties = notes::frontmatter(new).unwrap_or_default().replace("\r\n", "\n");
    let stays = |o: &Owned| match o.what {
        What::Loose => is.contains(o) || own.contains(&plain(&o.text)),
        What::Property => properties.contains(&o.text),
        // They go with a product that the order no longer lists.
        What::Features => is.contains(o) || !after.products.contains(&o.of),
        _ => is.contains(o) || is_meant(o),
    };
    let whose = |o: &Owned| if o.of.is_empty() { "an item without a number".to_string() } else { o.of.clone() };
    // Name the first line in the note, or else a value.
    let place = |o: &&Owned| (old.find(&o.text).unwrap_or(old.len()), o.text.clone());
    if let Some(o) = was.iter().filter(|o| !stays(o)).min_by_key(place) {
        return Err(match o.what {
            What::Loose => format!(
                "it is not clear which product \"{}\" belongs to. Each product needs its name, the heading \"{}\", its link to \
                 Amazon and its checkbox, once and in the order of the list \"asin\". Correct that, or move the line below the link \
                 of its product, then try again.",
                o.text,
                notes::REVIEW_HEADER
            ),
            What::Property => format!("the property \"{}\" would be lost.", o.text),
            _ if !after.products.contains(&o.of) => format!(
                "it has \"{}\" of {}, which this sync does not list. Move that product to a note of its own, then sync again.",
                o.text,
                whose(o)
            ),
            _ => format!("\"{}\" of {} would be lost.", o.text, whose(o)),
        });
    }
    let moved = |o: &&Owned| !matches!(o.what, What::Loose | What::Property | What::Features) && !was.contains(o) && !is_meant(o);
    if let Some(o) = is.iter().filter(moved).min_by_key(place) {
        return Err(format!("\"{}\" would then be with {}.", o.text, whose(o)));
    }
    // What was written is what the next request reads.
    for m in meant {
        let Some(review) = &m.review else { continue };
        let same = |found: &str| notes::title_and_text(found) == notes::title_and_text(review);
        if !after.sections.iter().any(|s| s.clear && after.asin(s) == m.asin && same(s.review())) {
            return Err(format!("the app could not find this review of {} in it again. Change the words, then try again.", m.asin));
        }
    }
    Ok(())
}
