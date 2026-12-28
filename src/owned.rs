//! The last look before a note is written over. Whatever the app read in the old note and however
//! it made the new one: all that is the owner's has to be in the new note, as often as before and
//! with the same product, apart from what this write is meant to change in one product. Otherwise
//! the old file stays as it is.
//!
//! The owner's is all that the app cannot tell to be its own: the words, stars and ticks in the
//! reviews, what is typed around them, the features, the stars, votes and tones in the
//! properties, and every line or property that the app does not write. The rest the app can write
//! again: the names and pictures of the products and what an order says about itself.

use crate::lists::{self, Field};
use crate::notes;
use crate::sections::{self, Layout, Section};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    /// The title and the words of a review, as the dashboard shows them.
    Words,
    /// Typed among the labels of the review, above the link, behind the checkbox or below it.
    Beside,
    Stars,
    Features,
    Posted,
    /// From the lists in the properties.
    Rating,
    Votes,
    Tone,
}

#[derive(Debug)]
struct Thing {
    what: What,
    text: String,
}

impl Thing {
    fn is(&self, other: &Thing) -> bool {
        // A sync puts words that stand among the labels behind the last one.
        let kind = |what: What| if what == What::Beside { What::Words } else { what };
        kind(self.what) == kind(other.what) && self.text == other.text
    }
}

/// Where a note has something of a product: in the section at this place, or only in the properties
/// at this place of their lists.
#[derive(Clone, Copy, PartialEq)]
pub enum Place {
    Section(usize),
    Listed(usize),
}

impl Default for Place {
    fn default() -> Place {
        Place::Section(0)
    }
}

/// The owner's things in one product.
struct Holder {
    /// Items without a number have an empty one.
    asin: String,
    place: Place,
    things: Vec<Thing>,
}

/// What a write does to one product. All others stay as they are.
#[derive(Default)]
pub struct Change {
    /// Where it is in the old note, when it is there, and in the new one.
    pub from: Option<Place>,
    pub to: Place,
    /// What may be new there, and what may go from there.
    pub adds: Vec<What>,
    pub drops: Vec<What>,
    /// The review as somebody typed it, when one is written: title, words and stars.
    pub review: Option<(String, String, Option<f64>)>,
    /// The address of its picture in the order. The note has that as long as it cannot be loaded.
    pub picture: String,
}

impl Change {
    /// A change of these things in the product at this place.
    pub fn of(place: Place, what: &[What]) -> Change {
        Change { from: Some(place), to: place, adds: what.to_vec(), drops: what.to_vec(), ..Change::default() }
    }
    /// Another review in this section, with other stars when there are some.
    pub fn review(section: usize, title: &str, text: &str, rating: Option<f64>) -> Change {
        let what: &[What] = if rating.is_some() { &[What::Words, What::Stars] } else { &[What::Words] };
        Change { review: Some((title.into(), text.into(), rating)), ..Change::of(Place::Section(section), what) }
    }
    /// Let these things be new there, and others of the same kind go.
    pub fn also(&mut self, what: What) {
        self.adds.push(what);
        self.drops.push(what);
    }
}

fn things(section: &Section) -> Vec<Thing> {
    let review = notes::Parts::of(section.review());
    let mut all = Vec::new();
    let mut add = |what: What, text: &str| {
        let text = notes::without_labels(text);
        all.extend(text.lines().map(str::trim).filter(|line| !line.is_empty()).map(|line| Thing { what, text: line.into() }));
    };
    add(What::Words, &format!("**Title:** {}", review.title()));
    add(What::Words, &review.words());
    add(What::Stars, review.rating().unwrap_or_default());
    for beside in [&review.rest(), section.above, section.remark, section.below] {
        add(What::Beside, beside);
    }
    add(What::Features, &notes::kept_features(section.features).unwrap_or_default());
    if !section.mark.is_empty() {
        add(What::Posted, &format!("- [{}] Posted to Amazon?", if section.posted { "x" } else { section.mark }));
    }
    all
}

fn holders(note: &str, layout: &Layout) -> Vec<Holder> {
    let mut all: Vec<Holder> = Vec::new();
    let mut places: Vec<Option<usize>> = vec![None; layout.products.len()];
    for (n, section) in layout.sections.iter().enumerate().filter(|(_, section)| section.clear) {
        if let Some(product) = section.product {
            places[product] = Some(all.len());
        }
        all.push(Holder { asin: layout.asin(section).into(), place: Place::Section(n), things: things(section) });
    }
    let properties = notes::frontmatter(note).unwrap_or_default();
    for (name, what) in LISTS {
        for (n, value) in notes::values(properties, name, &layout.products).unwrap_or_default().into_iter().enumerate() {
            // Votes are a number, however it is written.
            let votes = notes::non_negative_int_str(Some(&value)).filter(|_| what == What::Votes);
            let value = votes.map_or(value, crate::js::num_to_string);
            if !matches!(value.as_str(), "" | "0") {
                let place = *places[n].get_or_insert(all.len());
                if place == all.len() {
                    all.push(Holder { asin: layout.products[n].clone(), place: Place::Listed(n), things: Vec::new() });
                }
                all[place].things.push(Thing { what, text: format!("{}: {}", name, value) });
            }
        }
    }
    all
}

const LISTS: [(&str, What); 3] = [("rating", What::Rating), ("helpful_votes", What::Votes), ("tone", What::Tone)];

/// The places of the sections that hold something of the owner's.
pub fn held(note: &str, layout: &Layout) -> Vec<usize> {
    let section = |holder: &Holder| match holder.place {
        // Nobody can tell a line below the name from the rest of a long name.
        Place::Section(n) if !holder.things.is_empty() || !layout.sections[n].below_name.is_empty() => Some(n),
        _ => None,
    };
    holders(note, layout).iter().filter_map(section).collect()
}

/// The lines outside the reviews that belong to no product, or nobody can tell to which, and
/// those that the app writes. `names` are the products of the new note.
fn outside(layout: &Layout, names: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut loose, mut own) = (layout.loose.clone(), layout.own.clone());
    for section in &layout.sections {
        if !section.clear {
            loose.extend(section.text.lines());
            continue;
        }
        loose.extend(&section.loose);
        own.extend(&section.own);
        if !names.contains(&section.whole_name()) {
            loose.extend(section.below_name.lines().filter(|line| !line.trim().is_empty()));
        }
    }
    // The way to a picture is another one from another folder.
    let plain = |lines: Vec<&str>| lines.into_iter().map(|line| line.trim().replace("../", "")).collect::<Vec<_>>();
    (plain(loose), plain(own))
}

/// Properties that the app cannot read, or not to the last value.
fn unreadable(note: &str, layout: &Layout) -> Vec<(String, String)> {
    let properties = notes::frontmatter(note).unwrap_or_default();
    let mut all: Vec<(String, String)> = lists::strange(properties).into_iter().map(|(name, text)| (name.into(), text.into())).collect();
    for (name, _) in LISTS {
        if let (Err(_), Field::List(list)) = (notes::values(properties, name, &layout.products), lists::field(properties, name)) {
            all.push((name.into(), properties[list.range].trim().into()));
        }
    }
    all
}

/// Take `text` out of `all`, once, where it is not a part of another word.
fn take(all: &mut String, text: &str) -> bool {
    let apart = |c: Option<char>| c.is_none_or(char::is_whitespace);
    let is_whole = |at: &usize| apart(all[..*at].chars().next_back()) && apart(all[at + text.len()..].chars().next());
    let found = all.match_indices(text).map(|(at, _)| at).find(is_whole);
    found.map(|at| all.replace_range(at..at + text.len(), "")).is_some()
}

/// Whether `new` may be written over `old`. The reason when it may not.
pub fn check(old: &str, new: &str, changes: &[Change]) -> Result<(), String> {
    let (before, after) = (Layout::read(old), Layout::read(new));

    // What was written is what the next request reads.
    for change in changes {
        let Some((title, text, stars)) = &change.review else { continue };
        let place = |n: &usize| change.to == Place::Section(*n);
        let read =
            (0..after.sections.len()).find(place).map(|n| &after.sections[n]).filter(|section| section.clear).is_some_and(|section| {
                let review = section.review().replace("\r\n", "\n");
                let typed = |text: &str| crate::js::trim(&notes::safe_review_text(text)).replace("\r\n", "\n");
                let same = notes::title_and_text(&review) == (typed(title).replace('\n', " "), typed(text));
                same && stars.is_none_or(|stars| notes::written_rating(&review) == Some(notes::normalize_rating(stars) as f64))
            });
        if !read {
            let review = format!("{}\n{}", title, text);
            let label =
                || review.lines().find(|line| ["**Rating:**", "**Title:**", "**Review:**"].iter().any(|label| line.contains(label)));
            let part = sections::part_in(&review).or_else(label).unwrap_or(title);
            return Err(format!(
                "the review has a line that the app would take for a part of the note: \"{}\". Change it, then try again.",
                part
            ));
        }
    }

    // First the properties, and in them the longest text, which can have another one in it.
    let mut added: String = lists::added(notes::frontmatter(new).unwrap_or_default()).into_iter().map(|(_, text)| text + "\n").collect();
    let mut texts: Vec<String> = lists::added(notes::frontmatter(old).unwrap_or_default()).into_iter().map(|(_, text)| text).collect();
    texts.sort_by_key(|text| std::cmp::Reverse(text.len()));
    if let Some(text) = texts.iter().find(|text| !take(&mut added, text)) {
        return Err(format!("\"{}\" in its properties would be lost.", text));
    }
    let still = unreadable(new, &after);
    if let Some((name, text)) = unreadable(old, &before).into_iter().find(|property| !still.contains(property)) {
        return Err(format!(
            "the app cannot read its property \"{}\": \"{}\". Put its value on one line and in quotes, then try again.",
            name, text
        ));
    }

    // Then the lines of no product. One can be the app's own, and be back in its place.
    // Name the first of them in the note, or else a value.
    let place = |text: &str| old.find(text).unwrap_or(old.len());
    let names: Vec<String> = after.sections.iter().map(|section| lists::flat(section.name)).collect();
    let ((loose, own), (still, again)) = (outside(&before, &names), outside(&after, &names));
    let count = |line: &String, all: [&Vec<String>; 2]| all.into_iter().flatten().filter(|other| *other == line).count();
    let pictures: Vec<String> = changes.iter().map(|change| format!("![image]({})", change.picture)).collect();
    let is_form = |line: &String| sections::is_form(line, &before.products) || pictures.contains(line);
    let is_lost = |line: &&String| !is_form(line) && count(line, [&loose, &own]) > count(line, [&still, &again]);
    if let Some(line) = loose.iter().filter(is_lost).min_by_key(|line| place(line)) {
        if before.sections.iter().all(|section| section.clear) {
            return Err(format!(
                "\"{}\" stands where the app writes the note anew. Move it below the link of a product, or delete it, then try again.",
                line
            ));
        }
        return Err(format!(
            "it is not clear which product \"{}\" belongs to. Each product needs its name, the heading \"{}\", its link to \
             Amazon and its checkbox, once and in the order of the list \"asin\". Correct that, or move the line below the link \
             of its product, then try again.",
            line,
            notes::REVIEW_HEADER
        ));
    }

    // And each product.
    let (was, mut is) = (holders(old, &before), holders(new, &after));
    let change_from = |place: Place| changes.iter().find(|change| change.from == Some(place));
    // Where the things of this product can be now. When only the properties have something of it,
    // nobody can tell two of the same number apart.
    let heirs = |holder: &Holder, is: &[Holder]| -> Vec<usize> {
        let here = |other: &Holder| match (change_from(holder.place), holder.place) {
            (Some(change), _) => other.place == change.to,
            (None, Place::Section(_)) => other.place == holder.place && !changes.iter().any(|change| change.to == other.place),
            (None, Place::Listed(_)) => true,
        };
        (0..is.len()).filter(|n| is[*n].asin == holder.asin && here(&is[*n])).collect()
    };
    let mut lost: Vec<(&Holder, &Thing)> = Vec::new();
    for may_go in [false, true] {
        for holder in &was {
            let drops = change_from(holder.place).map_or(&[][..], |change| &change.drops);
            let heirs = heirs(holder, &is);
            for thing in holder.things.iter().filter(|thing| drops.contains(&thing.what) == may_go) {
                let find =
                    |same: &dyn Fn(&Thing) -> bool| heirs.iter().find_map(|n| is[*n].things.iter().position(same).map(|at| (*n, at)));
                // New words can also be ones that stand beside them.
                let found = find(&|other| other.what == thing.what && other.is(thing)).or_else(|| find(&|other| other.is(thing)));
                match found {
                    Some((n, at)) => drop(is[n].things.remove(at)),
                    None if may_go => {}
                    // Its part of the note is gone, and its values go with it.
                    None if matches!(holder.place, Place::Listed(_)) && heirs.is_empty() => {}
                    None => lost.push((holder, thing)),
                }
            }
        }
    }
    let whose = |asin: &str| if asin.is_empty() { "an item without a number".to_string() } else { asin.to_string() };
    if let Some((holder, thing)) = lost.into_iter().min_by_key(|(_, thing)| place(&thing.text)) {
        let whose = whose(&holder.asin);
        return Err(if is.iter().any(|other| other.asin == holder.asin) {
            format!("\"{}\" of {} would be lost.", thing.text, whose)
        } else {
            format!("it has \"{}\" of {}, which this sync does not list. Delete that from the note, then sync again.", thing.text, whose)
        });
    }
    for holder in &is {
        let adds = changes.iter().find(|change| change.to == holder.place).map_or(&[][..], |change| &change.adds);
        if let Some(thing) = holder.things.iter().find(|thing| thing.what != What::Features && !adds.contains(&thing.what)) {
            return Err(format!("\"{}\" would then be with {}.", thing.text, whose(&holder.asin)));
        }
    }
    Ok(())
}
