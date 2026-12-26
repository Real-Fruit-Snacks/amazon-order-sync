//! One rule for every note, however somebody edited it and whichever way the app then writes to
//! it: the file stays as it is, or nothing of the owner's is lost and nothing goes to another
//! product. The notes are those of 3.2.0 and of now. The edits are every line gone, twice or
//! typed in, two lines swapped, and what people do to a whole product.

use super::*;
use std::collections::BTreeSet;

const A: &str = "B0EDITED0A";
const B: &str = "B0EDITED0B";
const C: &str = "B0EDITED0C";

/// An item of the order. Its words, stars and votes are its own: they have its letter, or are in
/// `STARS`.
#[derive(Clone, Copy)]
struct Item {
    id: usize,
    asin: &'static str,
    name: &'static str,
    reviewed: bool,
    posted: bool,
}

const LETTERS: [&str; 5] = ["a", "b", "c", "d", "e"];
/// The rating in the review, the one in the properties, the votes and the tone.
const STARS: [(&str, &str, &str, &str); 5] = [
    ("★★", "2", "3", "critical"),
    ("4 out of 5", "4", "9", "concise"),
    ("1", "5", "7", "casual"),
    ("3/5", "3", "6", "balanced"),
    ("5 stars", "1", "8", "detailed"),
];

const fn item(id: usize, asin: &'static str, name: &'static str, reviewed: bool, posted: bool) -> Item {
    Item { id, asin, name, reviewed, posted }
}
const LAMP: Item = item(0, A, "Lamp", true, true);
const BULB: Item = item(1, B, "Bulb", true, false);
const CORD: Item = item(2, C, "Cord", false, false);
const CARD: Item = item(3, "", "Gift Card", true, false);

/// A line of a note, what it is, and the items whose words it may be.
#[derive(Clone)]
struct Line {
    text: String,
    what: &'static str,
    of: BTreeSet<usize>,
}

/// How a note was written.
#[derive(Clone, Copy, PartialEq)]
enum By {
    /// As 3.2.0 writes it.
    Old,
    /// With what only this version keeps: words around the review.
    Now,
    /// The same with Windows line ends, and words that look like parts of the note.
    Typed,
}

fn written(items: &[Item], pictures: bool, by: By) -> Vec<Line> {
    let now = by != By::Old;
    let mut note = Vec::new();
    let mut add = |what: &'static str, of: Option<usize>, text: &str| {
        note.extend(text.split('\n').map(|line| Line { text: line.into(), what, of: of.into_iter().collect() }));
    };
    let list = |value: &dyn Fn(&Item) -> String| items.iter().map(value).collect::<Vec<_>>().join(", ");
    let of = |item: &Item, value: &str| if item.reviewed { format!("\"{}\"", value) } else { "\"\"".into() };
    add(
        "",
        None,
        "---\ntype: order\norder_id: \"7-1\"\ndate: \"August 1, 2026\"\ntotal: \"$9.99\"\nstatus: \"Delivered\"\nship_to: \"Tester\"",
    );
    add("", None, &format!("brand: [{}]\nprice: [{}]", list(&|_| "\"Acme\"".into()), list(&|_| "\"$9.99\"".into())));
    add("", None, &format!("asin: [{}]", list(&|i| format!("\"{}\"", i.asin))));
    add("", None, &format!("url: [{}]", list(&|i| format!("\"https://www.amazon.com/dp/{}\"", i.asin))));
    add("", None, &format!("reviewed: [{}]", list(&|i| i.posted.to_string())));
    add("rating", None, &format!("rating: [{}]", list(&|i| of(i, STARS[i.id].1))));
    add("votes", None, &format!("helpful_votes: [{}]", list(&|i| if i.reviewed { STARS[i.id].2.into() } else { "0".into() })));
    add("tone", None, &format!("tone: [{}]", list(&|i| of(i, STARS[i.id].3))));
    add(
        "",
        None,
        "---\n# Order 7-1\n\n**Order Date:** August 1, 2026\n**Total:** $9.99\n**Status:** Delivered\n**Ship To:** Tester\n\n---\n",
    );
    add("", None, "## 📦 Items\n");
    for item in items {
        let letter = LETTERS[item.id];
        let mut add = |what: &'static str, text: &str| add(what, Some(item.id), text);
        add("name", &format!("### {}\n", item.name));
        let picture = if pictures && !item.asin.is_empty() { format!("../../assets/{}.jpg", item.asin) } else { String::new() };
        add("picture", &format!("![image]({})\n", picture));
        add("features", "#### Features");
        add("feature", "- soft\n- warm\n");
        add("header", notes::REVIEW_HEADER);
        if now {
            add("above", &format!("above-{letter}\n"));
        }
        let number = if item.asin.is_empty() { "null" } else { item.asin };
        add("link", &format!("[✍️ Leave a Review on Amazon](https://www.amazon.com/review/create-review?asin={})", number));
        add("", "");
        if item.reviewed {
            add("words", &format!("**Rating:** {}\n**Title:** title-{letter}\n**Review:** one-{letter}\n\ntwo-{letter}", STARS[item.id].0));
            if by == By::Typed {
                add("words", &format!("\n### three-{letter}\n- [ ] four-{letter}\n\n---\n#### Features\nfive-{letter}\nPosted to Amazon? No, six-{letter}."));
            }
        } else {
            add("words", notes::PLACEHOLDER);
        }
        let tick = if item.posted { "x" } else { " " };
        add("box", &format!("- [{}] Posted to Amazon?{}", tick, if now { format!(" remark-{letter}") } else { String::new() }));
        add("below", &if now { format!("\nbelow-{letter}\n") } else { String::new() });
        add("rule", "---");
        add("", "");
    }
    note
}

fn text_of(edit: &Edit) -> String {
    let end = if edit.windows { "\r\n" } else { "\n" };
    edit.lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join(end) + end
}

/// The owner's words and stars in a line.
fn tokens(text: &str) -> Vec<String> {
    let stars =
        STARS.iter().map(|(stars, ..)| format!("**Rating:** {}", stars)).filter(|stars| text.replace("**Review:**", "").trim() == *stars);
    js::find_all(js::re(r"[a-z]+-[a-e]\b", "g"), text).iter().map(|m| m.text(text).to_string()).chain(stars).collect()
}

struct Edit {
    what: String,
    lines: Vec<Line>,
    /// Something that people do every day, and that no sync may refuse.
    ordinary: bool,
    windows: bool,
}

/// Every edit of a note, in an order that never changes. `share` of the swaps are tried.
fn edits(note: &[Line], share: usize, windows: bool) -> Vec<Edit> {
    let mut all = vec![Edit { what: "nothing".into(), lines: note.to_vec(), ordinary: true, windows }];
    let mut add = |what: String, lines: Vec<Line>| all.push(Edit { what, lines, ordinary: false, windows });
    let shown = |n: usize| format!("line {} \"{}\"", n + 1, note[n].text);
    for n in (0..note.len()).filter(|n| !note[*n].text.is_empty()) {
        add(format!("{} gone", shown(n)), [&note[..n], &note[n + 1..]].concat());
        add(format!("{} twice", shown(n)), [&note[..=n], &note[n..]].concat());
    }
    let mut count = 0;
    for a in 0..note.len() {
        for b in a + 1..note.len() {
            count += 1;
            if note[a].text != note[b].text && count % share == 0 {
                let mut lines = note.to_vec();
                lines.swap(a, b);
                // A line that is moved to another product may be that one's from then on.
                let both: BTreeSet<_> = note[a].of.union(&note[b].of).copied().collect();
                (lines[a].of, lines[b].of) = (both.clone(), both);
                if [note[a].what, note[b].what].contains(&"box") {
                    (lines[a].what, lines[b].what) = ("moved", "moved");
                }
                add(format!("{} and {} swapped", shown(a), shown(b)), lines);
            }
        }
    }
    // From a line of one product to a line of the same or the next one.
    let at = |id: usize, what: &str| note.iter().position(|line| line.what == what && line.of.contains(&id));
    let ids: Vec<usize> =
        note.iter().filter(|line| line.what == "name" && line.text.starts_with('#')).flat_map(|line| line.of.clone()).collect();
    for (n, id) in ids.iter().enumerate() {
        let next = ids.get(n + 1).copied().unwrap_or(9);
        for (from, of, to) in [
            ("name", *id, "link"),
            ("name", *id, "words"),
            ("picture", *id, "link"),
            ("picture", *id, "features"),
            ("header", *id, "link"),
            ("name", *id, "rule"),
            ("words", *id, "rule"),
            ("box", *id, "rule"),
            ("box", next, "name"),
            ("box", next, "features"),
            ("box", next, "link"),
            ("rule", next, "name"),
            ("rule", next, "header"),
            ("rule", next, "link"),
            ("link", next, "picture"),
            ("words", next, "words"),
        ] {
            if let Some((from_line, to_line)) = at(*id, from).zip(at(of, to)) {
                let mut rest = note[to_line + 1..].to_vec();
                if to == "words" && of != *id {
                    // What is left of them stands below the other link now.
                    rest.iter_mut().filter(|line| line.of.contains(&of)).for_each(|line| line.of = [*id, of].into());
                }
                add(format!("{} of {} to {} of {} gone", from, id, to, of), [&note[..from_line], &rest].concat());
            }
        }
        let (first, last) = (at(*id, "name").unwrap(), at(*id, "rule").unwrap() + 1);
        add(format!("product {} twice", id), [&note[..=last], &note[first..]].concat());
        let whole = &note[first..=last];
        add(format!("product {} last", id), [&note[..first], &note[last + 1..], whole].concat());
        add(
            format!("the brackets of {} gone", id),
            note.iter()
                .map(|line| {
                    let gone = line.what == "box" && line.of.contains(id);
                    let text = if gone { js::replace_str(js::re(r"^- \[.\] ", ""), &line.text, false, "") } else { line.text.clone() };
                    Line { text, ..line.clone() }
                })
                .collect(),
        );
    }
    let typed = [
        "typed-@",
        "### typed-@",
        "---\ntyped-@",
        "![image](typed-@.jpg)",
        "#### Features\ntyped-@",
        "- [x] typed-@",
        "**Title:** typed-@",
    ];
    for n in 1..note.len() {
        let of: BTreeSet<_> = note[n - 1].of.union(&note[n].of).copied().collect();
        let letter = LETTERS[of.first().copied().unwrap_or(4)];
        let line = |text: &str| Line { text: text.replace('@', letter), what: "typed", of: of.clone() };
        let lines: Vec<_> = typed[n % typed.len()].split('\n').map(line).collect();
        let ordinary = note[n - 1].of == note[n].of && ["words", "box"].contains(&note[n].what);
        let what = format!("\"{}\" typed above {}", lines[0].text, shown(n));
        all.push(Edit { what, lines: [&note[..n], &lines, &note[n..]].concat(), ordinary, windows });
    }
    all
}

const LINK: &str = "\n[✍️ Leave a Review on Amazon](https://www.amazon.com/review/create-review?asin=";

/// The parts of a note that the app has just written for the `listed` items, by the names and in the
/// order it wrote them, and for those of `items` that the order no longer has: they stay below the
/// others. This does not ask the app how it reads them.
fn parts<'a>(note: &'a str, items: &[Item], listed: &[Item]) -> (Vec<Item>, Vec<&'a str>) {
    let (mut all, mut gone) = (listed.to_vec(), items.to_vec());
    let mut starts = Vec::new();
    let mut from = 0;
    for item in listed {
        // Lines that somebody typed can stand between the name and the picture.
        let head = format!("\n### {}\n", item.name);
        let has_picture = |at: &usize| {
            let below = &note[from + at + head.len()..];
            below.find("![image](").is_some_and(|picture| !below[..picture].lines().any(|line| line == "---" || line.starts_with("### ")))
        };
        let found = note[from..].match_indices(&head).map(|(at, _)| at).find(has_picture);
        from += found.unwrap_or_else(|| panic!("no {:?} in\n{}", item.name, note)) + 1;
        starts.push(from);
        if let Some(n) = gone.iter().position(|i| i.id == item.id) {
            gone.remove(n);
        }
    }
    let first = from;
    for (link, _) in note.match_indices(LINK).filter(|(link, _)| *link > first) {
        // One that somebody put among the features is not that of the product.
        let start = note[from..link].rfind("\n---\n\n### ").filter(|start| note[from + start..link].contains(notes::REVIEW_HEADER));
        let item = gone.iter().position(|i| note[link + LINK.len()..].starts_with(&format!("{})", i.asin)));
        if let Some((n, start)) = item.zip(start) {
            all.push(gone.remove(n));
            starts.push(from + start + 6);
            from = link;
        }
    }
    starts.push(note.len());
    (all, starts.windows(2).map(|w| &note[w[0]..w[1]]).collect())
}

/// The values of a list on one line, as the app writes it.
fn values(note: &str, name: &str) -> Vec<String> {
    let line =
        note.split("\n# Order").next().unwrap().lines().find_map(|line| line.strip_prefix(&format!("{}: [", name))?.strip_suffix(']'));
    line.map(|line| line.split(", ").map(|v| v.trim_matches('"').to_string()).collect()).unwrap_or_default()
}

fn value_of(item: &Item, what: &str) -> &'static str {
    let (_, rating, votes, tone) = STARS[item.id];
    match what {
        _ if !item.reviewed => "",
        "rating" => rating,
        "votes" => votes,
        _ => tone,
    }
}

fn payload(items: &[Item], price: &str, status: &str) -> Value {
    let items: Vec<Value> = items
        .iter()
        .map(|item| {
            let asin = if item.asin.is_empty() { Value::Null } else { json!(item.asin) };
            json!({ "asin": asin, "name": item.name, "brand": "Acme", "current_price": price, "image": "",
                "link": format!("https://www.amazon.com/dp/{}", item.asin), "features": "- soft\n- warm" })
        })
        .collect();
    json!({ "order_id": "7-1", "date": "August 1, 2026", "total": "$9.99", "status": status, "ship_to": "Tester", "items": items })
}

/// Everything of the owner's in the edited note is in the new one, and with its own product.
fn nothing_lost(edit: &Edit, new: &str, items: &[Item], listed: &[Item]) -> Result<(), String> {
    let (items, parts) = parts(new, items, listed);
    // A line can be moved out of its product altogether, and stay there.
    let above = &new[..new.find(parts[0]).unwrap()];
    let holds = |id: usize, token: &str| {
        items.iter().zip(&parts).any(|(i, part)| i.id == id && tokens_of(part).contains(token)) || tokens_of(above).contains(token)
    };
    for line in &edit.lines {
        for token in tokens(&line.text) {
            if !line.of.is_empty() && !line.of.iter().any(|id| holds(*id, &token)) || !tokens_of(new).contains(&token) {
                return Err(format!("{:?} of {:?} is lost or moved", token, line.of));
            }
        }
        let ticked = line.text.starts_with("- [x] Posted");
        if ticked
            && !above.contains("\n- [x] Posted")
            && !items.iter().zip(&parts).any(|(i, part)| line.of.contains(&i.id) && part.contains("\n- [x] Posted"))
        {
            return Err("a tick is lost or moved".into());
        }
    }
    let ticks: BTreeSet<_> =
        edit.lines.iter().filter(|line| line.text.starts_with("- [x] Posted")).flat_map(|line| line.of.clone()).collect();
    if items.iter().zip(&parts).any(|(i, part)| part.contains("\n- [x] Posted") && !ticks.contains(&i.id)) {
        return Err("a tick is with another product".into());
    }
    for (what, name) in [("rating", "rating"), ("votes", "helpful_votes"), ("tone", "tone")] {
        let Some(line) = edit.lines.iter().find(|line| line.what == what) else { continue };
        let value = |item: &Item| value_of(item, what);
        let found = values(new, name);
        let right = items.iter().enumerate().all(|(n, i)| found.get(n).is_some_and(|v| v == value(i) || value(i).is_empty() && v == "0"));
        // It can have been moved into the words.
        if !right && !new.contains(&line.text) {
            return Err(format!("{} is {:?}", name, found));
        }
    }
    Ok(())
}

fn tokens_of(text: &str) -> BTreeSet<String> {
    text.lines().flat_map(tokens).collect()
}

/// A write to one product changed that one only, where it stood.
fn changed_only(edit: &Edit, new: &str, item: &Item, way: &str) -> Result<(), String> {
    // The one line in the properties that the request may change as well.
    let list = |line: &str| (way == "regenerate" && line.starts_with("tone:")) || (way == "check" && line.starts_with("helpful_votes:"));
    let was: Vec<&Line> = edit.lines.iter().filter(|line| !list(&line.text)).collect();
    let is: Vec<&str> = new.lines().filter(|line| !list(line)).collect();
    if ["mark", "check"].contains(&way) && was.len() == is.len() && was.iter().zip(&is).all(|(a, b)| a.text == **b) {
        // It is right already, when its tick was gone or another one stands below its link.
        let ticked = was.iter().any(|line| line.of.contains(&item.id) && line.text.starts_with("- [x] Posted"));
        return if item.posted || ticked { Ok(()) } else { Err("there is no tick".into()) };
    }
    let same = was.iter().zip(&is).take_while(|(a, b)| a.text == **b).count();
    let left = was.len().min(is.len()) - same;
    let below = was.iter().rev().zip(is.iter().rev()).take(left).take_while(|(a, b)| a.text == **b).count();
    let gone = &was[same..was.len() - below];
    if let Some(line) = gone.iter().find(|line| !line.of.contains(&item.id)) {
        return Err(format!("{:?} is changed", line.text));
    }
    let above = was[..same].iter().rfind(|line| !line.text.is_empty()).unwrap();
    if !above.of.contains(&item.id) {
        return Err(format!("the change stands below {:?}", above.text));
    }
    if way == "mark" && tokens_of(new) != tokens_of(&text_of(edit)) {
        return Err("words are changed".into());
    }
    let fresh = is[same..is.len() - below].join("\n").contains(if way == "regenerate" { "**Title:** " } else { "Fresh words." });
    // The review check leaves the owner's words alone, and any that somebody typed.
    let empty = format!("{})\n\n{}\n- [ ]", item.asin, notes::PLACEHOLDER);
    let worded = || !text_of(edit).replace("\r\n", "\n").contains(&empty);
    if way != "mark" && !fresh && !(way == "check" && worded()) {
        return Err("the new words are not there".into());
    }
    if way == "check" && !tokens_of(&text_of(edit)).is_subset(&tokens_of(new)) {
        return Err("words are gone".into());
    }
    let read = Layout::read(new);
    let ticked = read.of(item.asin).ok_or("the next request cannot read it")?.posted;
    // Its box stands where it did, once.
    let mut boxes = edit.lines.iter().filter(|line| line.what == "box" && line.text.starts_with("- [") && line.of == [item.id].into());
    let boxed = boxes.next().is_some() && boxes.next().is_none();
    let named = edit.lines.iter().filter(|line| line.text == format!("### {}", item.name)).count();
    if ticked != (way == "check" || (way == "mark") != item.posted) && boxed && named == 1 {
        return Err(format!("the tick is {}", ticked));
    }
    Ok(())
}

/// Nothing is shown with another product than its own.
fn read_right(edit: &Edit, text: &str, items: &[Item]) -> Result<(), String> {
    let layout = Layout::read(text);
    for section in layout.sections.iter().filter(|s| s.clear) {
        // What stands below the checkbox is not shown, and stays there.
        let shown = [section.review(), section.above, section.remark].join("\n");
        let own = |token: &String| {
            let mut lines = edit.lines.iter().filter(|line| tokens(&line.text).contains(token));
            lines.any(|line| line.of.is_empty() || items.iter().any(|i| line.of.contains(&i.id) && i.asin == layout.asin(section)))
        };
        if let Some(token) = tokens_of(&shown).iter().find(|token| !own(token)) {
            return Err(format!("{:?} is shown with {:?}", token, layout.asin(section)));
        }
    }
    Ok(())
}

/// Try one edit with a sync and with one of the other ways to write. Gives the reason when the
/// sync refused.
fn try_edit(v: &Site, file: &Path, edit: &Edit, items: &[Item], n: usize) -> Result<Option<String>, String> {
    let store = &v.app.store;
    let text = text_of(edit);
    read_right(edit, &text, items)?;
    let numbered: Vec<&Item> = items.iter().filter(|i| !i.asin.is_empty()).collect();
    if !numbered.is_empty() {
        let item = numbered[n % numbered.len()];
        store.overwrite(file, &text).unwrap();
        let target = json!({ "asin": item.asin, "orderId": "7-1" });
        let with = |more: Value| {
            let mut body = target.clone();
            more.as_object().unwrap().iter().for_each(|(key, value)| body[key] = value.clone());
            body
        };
        let (way, status) = match n / numbered.len() % 4 {
            0 => ("save", v.post("/api/save-review", with(json!({ "title": "New", "text": "Fresh words.", "rating": 3 })))),
            1 => ("mark", v.post("/api/mark-posted", with(json!({ "posted": !item.posted })))),
            2 => ("regenerate", v.post("/api/regenerate-review", with(json!({ "rating": 4, "tone": "enthusiastic" })))),
            _ => (
                "check",
                v.post(
                    "/api/review-check-result",
                    with(json!({ "reviewed": true, "title": "New", "text": "Fresh words.", "helpful_votes": 12 })),
                ),
            ),
        };
        let new = store::read_text(file).unwrap();
        if status == 200 {
            changed_only(edit, &new, item, way).map_err(|why| format!("{} of {}: {}\n=>\n{}", way, item.name, why, new))?;
        } else if way == "check" && new != text {
            // Only the votes have no place in it.
            changed_only(edit, &new, item, way).map_err(|why| format!("{} of {}: {}\n=>\n{}", way, item.name, why, new))?;
        } else if new != text {
            return Err(format!("{} of {} is refused and the note is changed", way, item.name));
        } else if edit.ordinary {
            return Err(format!("{} of {} is refused", way, item.name));
        }
    }

    // The same order again, or as Amazon may show it later. Up to 2.1 an order could have one
    // product twice.
    let mut listed: Vec<Item> = Vec::new();
    for item in items {
        if item.asin.is_empty() || !listed.iter().any(|i| i.asin == item.asin) {
            listed.push(*item);
        }
    }
    let (mut price, mut status) = ("$9.99", "Delivered");
    match n % 5 {
        1 => (price, status) = ("$7.50", "Returned"),
        2 => {
            // The names go round, as when a product gets the name that another one had.
            let names: Vec<_> = listed.iter().filter(|i| !i.asin.is_empty()).map(|i| i.name).collect();
            listed.iter_mut().filter(|i| !i.asin.is_empty()).enumerate().for_each(|(n, i)| i.name = names[(n + 1) % names.len()]);
        }
        3 => listed.push(item(4, "B0EDITED0E", "Shade", false, false)),
        4 if listed.len() > 1 => listed.truncate(listed.len() - 1),
        _ => {}
    }
    store.overwrite(file, &text).unwrap();
    let order = payload(&listed, price, status);
    if let Err(why) = store.create_or_update_order(&mut order.clone(), true) {
        if store::read_text(file).unwrap() != text {
            return Err("the sync is refused and the note is changed".into());
        }
        if edit.ordinary {
            return Err(format!("the sync is refused: {}", why));
        }
        return Ok(Some(why));
    }
    let new = store::read_text(file).unwrap();
    // The order has no pictures, and the app writes no Windows line ends.
    let as_written = !text.contains("assets/") && !edit.windows && listed.len() == items.len();
    if edit.what == "nothing" && n.is_multiple_of(5) && as_written && new != text {
        return Err(format!("the same order changes a note that nobody touched\n=>\n{}", new));
    }
    nothing_lost(edit, &new, items, &listed).map_err(|why| format!("sync: {}\n=>\n{}", why, new))?;
    store.create_or_update_order(&mut order.clone(), true).map_err(|why| format!("the next sync is refused: {}\n=>\n{}", why, new))?;
    if store::read_text(file).unwrap() != new {
        return Err(format!("the next sync changes something\n=>\n{}", new));
    }
    Ok(None)
}

#[test]
fn nothing_is_lost_or_changes_hands_however_a_note_was_edited() {
    let _g = global();
    let second_card = item(4, "", "Gift Card", false, false);
    let notes = [
        (vec![LAMP, BULB], true, By::Old),
        (vec![LAMP, BULB], false, By::Now),
        (vec![BULB, CORD, LAMP], true, By::Now),
        (vec![LAMP, BULB, CORD], false, By::Old),
        (vec![LAMP], false, By::Old),
        (vec![LAMP, LAMP, BULB], true, By::Old),
        (vec![CARD, BULB], true, By::Typed),
        (vec![CARD, second_card, LAMP], false, By::Old),
        (vec![LAMP, BULB], false, By::Typed),
    ];
    // Every edit takes a minute or more: AOS_SHOW=<folder> tries them all, and writes there what
    // was refused.
    let show = std::env::var_os("AOS_SHOW");
    let (every, share) = if show.is_some() { (1, 4) } else { (41, 60) };
    let next = std::sync::atomic::AtomicUsize::new(0);
    let (refused, failed) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
    let tried = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..notes.len() {
            s.spawn(|| loop {
                let k = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let Some((items, pictures, by)) = notes.get(k) else { break };
                let t = TempDir::new(&format!("edited{}", k));
                let site = Site::new(t.path(), json!({}));
                let file = t.path().join("Orders/2026/08-August/Order-7-1.md");
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                for (n, edit) in edits(&written(items, *pictures, *by), share, *by == By::Typed).iter().enumerate() {
                    // The first is no edit at all: it is tried with every order.
                    let ways = if n == 0 {
                        k..k + 5
                    } else if (n + k).is_multiple_of(every) {
                        n / every..n / every + 1
                    } else {
                        continue;
                    };
                    let text = text_of(edit);
                    for way in ways {
                        tried.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let what = format!("note {}, {}, way {}", k, edit.what, way);
                        match try_edit(&site, &file, edit, items, way) {
                            Ok(None) => {}
                            Ok(Some(why)) => refused.lock().unwrap().push(format!("{}: {}", what, why)),
                            Err(why) => failed.lock().unwrap().push(format!("{}: {}\n<=\n{}", what, why, text)),
                        }
                    }
                }
            });
        }
    });
    let (refused, failed, tried) = (refused.into_inner().unwrap(), failed.into_inner().unwrap(), tried.into_inner());
    if let Some(dir) = show {
        std::fs::write(Path::new(&dir).join("refused.txt"), refused.join("\n")).unwrap();
        std::fs::write(Path::new(&dir).join("failed.txt"), failed.join("\n=====\n")).unwrap();
        println!("{} tried, {} refused, {} failed", tried, refused.len(), failed.len());
    }
    assert!(failed.is_empty(), "{} of {} edits, the first {}", failed.len(), tried, failed[0]);
    assert!(refused.len() * 5 < tried * 3, "{} of {} edits were not synced:\n{}", refused.len(), tried, refused.join("\n"));
}
