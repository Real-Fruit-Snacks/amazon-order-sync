//! The order note format: building a note from a sync payload, reading one
//! back, and the in-place edits (review block, checkbox, frontmatter arrays).
//! Pure functions; the store does the file work.

use crate::js::{self, find, re, to_str, to_str_or_empty};
use crate::lists::{self, Field};
use crate::sections::{self, Layout, Section};
use serde_json::{json, Map, Value};

pub const REVIEW_HEADER: &str = "#### 📝 My Review";
pub const REVIEW_LINK: &str = "[✍️ Leave a Review on Amazon]";
pub const PLACEHOLDER: &str = "> *Write your review for this item below...*\n**Rating:** \n**Review:** ";

/// Property access on a JSON value: anything but an object yields undefined.
pub fn prop<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

// ---------------------------------------------------------------------------
// Frontmatter arrays
// ---------------------------------------------------------------------------

/// The entries of a list that are not empty, from a note or its properties.
pub fn parse_array_field(text: &str, field: &str) -> Vec<String> {
    parse_aligned_array(text, field).into_iter().filter(|v| !v.is_empty()).collect()
}

/// Every entry of a list, with the empty ones in their places.
pub fn parse_aligned_array(text: &str, field: &str) -> Vec<String> {
    match lists::field(frontmatter(text).unwrap_or(text), field) {
        Field::List(list) => list.entries,
        _ => Vec::new(),
    }
}

/// The product numbers in the properties, with an empty one for each item that has none. The first
/// versions wrote `null` or `undefined` there.
pub fn products(properties: &str) -> Vec<String> {
    let asins = parse_aligned_array(properties, "asin").into_iter();
    asins.map(|asin| if matches!(asin.as_str(), "null" | "undefined") { String::new() } else { asin }).collect()
}

/// One value of a list for each of the `products`. Fails when nobody can tell which value
/// belongs to which product, because the list has more or fewer.
pub fn values(properties: &str, field: &str, products: &[String]) -> Result<Vec<String>, String> {
    let entries = match lists::field(properties, field) {
        Field::Missing => Vec::new(),
        Field::List(list) => list.entries,
        Field::Unreadable => return Err(format!("its list \"{}\" cannot be read", field)),
    };
    if entries.len() == products.len() {
        return Ok(entries);
    }
    if entries.iter().all(|v| v.is_empty() || v == "0") {
        return Ok(vec![String::new(); products.len()]);
    }
    if entries.len() == products.iter().filter(|asin| !asin.is_empty()).count() {
        // Up to 3.2.0 such a list had no entry for an item without a number.
        let mut entries = entries.into_iter();
        return Ok(products.iter().map(|asin| if asin.is_empty() { None } else { entries.next() }.unwrap_or_default()).collect());
    }
    Err(format!("its lists \"asin\" and \"{}\" are not equally long", field))
}

/// One double-quoted YAML value: CR/LF become a space, `\` and `"` escaped.
pub fn yaml_escape(s: &str) -> String {
    let flat = js::replace_str(re(r"[\r\n]+", "g"), s, true, " ");
    format!("\"{}\"", flat.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn yaml_escape_v(v: Option<&Value>) -> String {
    yaml_escape(&to_str_or_empty(v))
}

// ---------------------------------------------------------------------------
// Ids and small helpers
// ---------------------------------------------------------------------------

pub fn sanitize_id_str(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
            out.push(c);
        } else {
            for _ in 0..c.len_utf16() {
                out.push('_');
            }
        }
    }
    out
}

pub fn sanitize_id(v: Option<&Value>) -> String {
    sanitize_id_str(&to_str_or_empty(v))
}

pub fn is_safe_id(s: &str) -> bool {
    !s.is_empty() && !s.contains("..")
}

fn first_unit(c: char) -> u32 {
    let mut buf = [0u16; 2];
    c.encode_utf16(&mut buf)[0] as u32
}

pub const REVIEW_SHAPES: [&str; 6] = [
    "Open with the single most useful concrete detail (a measurement, a texture, a behaviour you noticed), then widen out. Put the drawback in the middle. No closing recommendation; end on a specific observation.",
    "Open with the drawback, stated plainly in one sentence, then explain why the product still earns its rating. End with who it suits.",
    "Open with a specific moment of using it (where, when, what for). Keep paragraphs short. Mention the drawback in passing inside a sentence about something else. End without summarising.",
    "Compare it to what you used before or expected (without naming other brands or products). Lead with the difference that mattered most. Drawback near the end, one sentence, no softening.",
    "Short and direct: four to seven sentences total, no filler, each sentence carrying a fact. Title is a blunt verdict with one detail. Drawback is one clause.",
    "Structure around who it is for and who should skip it. Make the first sentence a scenario. Weave two concrete specs into the middle. Finish on the \"skip it if\" note rather than praise.",
];

pub fn seed_from_string(s: &str) -> u32 {
    let mut h: u32 = 2_166_136_261;
    for c in s.chars() {
        h ^= first_unit(c);
        h = h.wrapping_mul(16_777_619);
    }
    h
}

pub fn shape_for_seed(seed: u32) -> &'static str {
    REVIEW_SHAPES[(seed as usize) % REVIEW_SHAPES.len()]
}

pub fn pick_rotating<T: Clone>(pool: &[T], count: usize, seed: u32) -> Vec<T> {
    if pool.is_empty() {
        return Vec::new();
    }
    let n = count.min(pool.len());
    let start = (seed as usize) % pool.len();
    (0..n).map(|i| pool[(start + i) % pool.len()].clone()).collect()
}

/// Loose price parser; None when unparseable (unknown, not $0.00).
pub fn parse_price_number(v: Option<&Value>) -> Option<f64> {
    let Some(Value::String(s)) = v else { return None };
    parse_price_str(s)
}

pub fn parse_price_str(s: &str) -> Option<f64> {
    if js::trim(s).is_empty() {
        return None;
    }
    let cleaned: String = s.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == ',').collect();
    if cleaned.is_empty() || !cleaned.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let last_dot = cleaned.rfind('.');
    let last_comma = cleaned.rfind(',');
    let normalized = match (last_dot, last_comma) {
        (Some(d), Some(c)) => {
            if d > c {
                cleaned.replace(',', "")
            } else {
                cleaned.replace('.', "").replacen(',', ".", 1)
            }
        }
        (None, Some(c)) => {
            let trailing = cleaned.len() - c - 1;
            if (1..=2).contains(&trailing) && cleaned.find(',') == Some(c) {
                cleaned.replacen(',', ".", 1)
            } else {
                cleaned.replace(',', "")
            }
        }
        _ => cleaned,
    };
    let n = js::parse_float(&normalized);
    if n.is_nan() {
        None
    } else {
        Some(n)
    }
}

/// Non-negative integer or None (helpful_votes): Number() coercion first.
pub fn non_negative_int(v: Option<&Value>) -> Option<f64> {
    let n = js::to_number(v);
    if js::is_integer(n) && n >= 0.0 {
        Some(n + 0.0)
    } else {
        None
    }
}

pub fn non_negative_int_str(s: Option<&str>) -> Option<f64> {
    match s {
        None => None,
        Some(s) => {
            let n = js::string_to_number(s);
            if js::is_integer(n) && n >= 0.0 {
                Some(n + 0.0)
            } else {
                None
            }
        }
    }
}

pub fn context_asin_ok(s: &str) -> bool {
    (6..=12).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The assets/ path a cached image would get for this URL + ASIN.
pub fn image_path_from_url(url: Option<&Value>, asin: Option<&Value>) -> Option<Value> {
    let truthy = match url {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0 && !f.is_nan()).unwrap_or(false),
        _ => true,
    };
    if !truthy || !to_str(url).starts_with("http") {
        return url.cloned();
    }
    let u = to_str(url);
    let ext =
        find(re(r"\.([a-zA-Z0-9]+)(?:[?#]|$)", ""), &u).map(|m| m.group(&u, 1).unwrap_or("").to_string()).unwrap_or_else(|| "jpg".into());
    Some(Value::String(format!("assets/{}.{}", sanitize_id(asin), ext)))
}

/// Changes the lines of a review that would end it, or start another product, in a note.
pub fn safe_review_text(s: &str) -> String {
    let s = js::replace_str(re(r"^[ \t]*-{3,}[ \t]*$", "gm"), s, true, "- - -");
    let s = js::replace_str(re(r"^###(?=\s|$)", "gm"), &s, true, "####");
    let s = js::replace_str(re(r"^####[ \t]*(?=📝 My Review)", "gm"), &s, true, "");
    let checkbox = re(r"^([ \t]*[-*+][ \t]*)\[[^\]\n]*\][ \t]*(?=Posted to Amazon\?)", "gm");
    js::replace_with(checkbox, &s, true, |m, s| m.group(s, 1).unwrap_or("").to_string())
}

pub fn without_placeholder(block: &str) -> String {
    let r = re(r"^> \*Write your review for this item below\.\.\.\*[ \t]*\r?\n?", "m");
    let out = js::replace_str(r, block, false, "");
    js::trim(&out).to_string()
}

/// A rating as people write one: `4`, `4/5`, `4 out of 5 stars`, `4 ★` or `★★★★☆`.
const RATING: &str =
    r"\*\*Rating:\*\*[ \t]*((?:[\d.,]+[ \t]*(?:(?:\/|(?:out[ \t]+)?of)[ \t]*[\d.,]+)?)?[ \t]*(?:[Ss]tars?\b|[★☆⭐\uFE0F]+)?)";

/// The star rating written in a review, if there is one.
pub fn written_rating(review: &str) -> Option<f64> {
    js::find_all(re(RATING, "g"), review).iter().find_map(|m| {
        let rating = m.group(review, 1).unwrap_or("");
        if let Some(number) = find(re(r"^([1-5])(?!\d)(?:[.,]\d+)?[ \t]*(?:(?:\/|(?:out[ \t]+)?of)[ \t]*(\d+))?", ""), rating) {
            // Four of ten is not four stars.
            let out_of_five = number.group(rating, 2).is_none_or(|n| n == "5");
            return number.group(rating, 1).filter(|_| out_of_five)?.parse().ok();
        }
        let stars = rating.chars().filter(|c| matches!(c, '★' | '⭐')).count();
        (rating.starts_with(['★', '⭐']) && stars <= 5).then_some(stars as f64)
    })
}

/// The line with the rating as it is written, when something is.
pub fn rating_line(review: &str) -> Option<String> {
    let lines = js::find_all(re(RATING, "g"), review);
    lines.iter().find(|m| !js::trim(m.group(review, 1).unwrap_or("")).is_empty()).map(|m| js::trim(m.text(review)).to_string())
}

/// Identifies a draft by its words, so that spacing, punctuation and capitals do not count as
/// an edit. None when there are no words.
pub fn draft_key(text: &str) -> Option<String> {
    let words: String = text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    if words.is_empty() {
        return None;
    }
    let hash = words.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    Some(format!("{:016x}", hash))
}

/// Identifies a draft by its title and words. None when there are no words.
pub fn titled_draft_key(title: &str, text: &str) -> Option<String> {
    draft_key(text).and_then(|_| draft_key(&format!("{} {}", title, text)))
}

/// The key that 3.2.0 gave a text with a line that starts with `- [` or `---`: of the words before it.
pub fn earlier_draft_key(text: &str) -> Option<String> {
    let end = ["\n- [", "\n---"].iter().filter_map(|stop| text.find(stop)).min()?;
    draft_key(&text[..end])
}

/// What the owner has written in the review section of a note, or None without a title or words.
/// Words above the empty "Review" label, or without that label, go behind it, where the
/// dashboard and the review form look for them.
pub fn own_review(section: &str) -> Option<String> {
    let own = without_placeholder(section);
    let mut words = own.clone();
    let mut take = |label: &str| {
        let found = find(re(label, "m"), &words)?;
        let text = js::trim(found.text(&words)).to_string();
        words.replace_range(found.start..found.end, "");
        Some(text)
    };
    let rating = take(&format!("^{}", RATING));
    let title = take(r"^\*\*Title:\*\*.*$").filter(|line| line != "**Title:**");
    take(r"\*\*Review:\*\*");
    let words = js::trim(&words);
    if words.is_empty() {
        return title.map(|_| own);
    }
    if js::test(re(r"\*\*Review:\*\*\s*\S", ""), &own) {
        return Some(own);
    }
    let lines = [rating, title, Some(format!("**Review:** {}", words))];
    Some(lines.into_iter().flatten().collect::<Vec<_>>().join("\n"))
}

// ---------------------------------------------------------------------------
// Canned drafts
// ---------------------------------------------------------------------------

pub const FALLBACK_REVIEWS: [(&str, &str); 5] = [
    ("Did not work out for me", "I wanted to like this, but it fell short in the ways that matter most for how I use it. The core issues outweighed anything positive, so I would not buy it again."),
    ("Fell short of expectations", "It technically works, but the execution has enough rough edges that I kept noticing them in daily use. I would look at alternatives before buying this one again."),
    ("Decent, with real caveats", "Mixed feelings on this one. Some parts work well and others feel average, so it is fine for what it is but not a standout. Worth it only if the tradeoffs fit your needs."),
    ("Good overall, one small gripe", "Happy with it overall: it handles the main job well and feels well made. There is one small thing I would tweak, but it does not change my recommendation."),
    ("Very happy with this one", "Really happy with this purchase. It does exactly what I needed, the quality feels right for daily use, and I have no real complaints so far."),
];

pub fn normalize_rating(r: f64) -> i64 {
    if js::is_integer(r) && (1.0..=5.0).contains(&r) {
        r as i64
    } else {
        5
    }
}

pub fn fallback_review(rating: f64) -> (String, String) {
    let (t, x) = FALLBACK_REVIEWS[(normalize_rating(rating) - 1) as usize];
    (t.to_string(), x.to_string())
}

pub fn is_template_draft(block: &str) -> bool {
    let Some(t) = find(re(r"\*\*Title:\*\*\s*(.*)", ""), block) else { return false };
    let Some(x) = find(re(r"\*\*Review:\*\*\s*([\s\S]*)$", ""), block) else { return false };
    let title = js::trim(t.group(block, 1).unwrap_or(""));
    let body = js::trim(x.group(block, 1).unwrap_or(""));
    FALLBACK_REVIEWS.iter().any(|(ft, fx)| *ft == title && *fx == body)
}

// ---------------------------------------------------------------------------
// Building a note
// ---------------------------------------------------------------------------

#[derive(Default, Clone)]
pub struct ItemExtra {
    /// None = undefined (derive from the URL); Some(Null) behaves the same.
    pub image: Option<Value>,
    pub review: Option<String>,
    pub posted: bool,
    pub rating: Option<Value>,
    pub helpful_votes: Option<f64>,
    pub tone: String,
    /// None = those of the item.
    pub features: Option<String>,
    /// What the owner typed around the review: above the link, behind the checkbox and below it.
    pub above: String,
    pub remark: String,
    pub below: String,
}

fn nullish(v: &Option<Value>) -> bool {
    matches!(v, None | Some(Value::Null))
}

/// The features that an import from Amazon's export writes. The product page has better ones.
pub fn imported_features(quantity: i64) -> String {
    format!("- Quantity: {}\n- Source: Amazon data export", quantity)
}

/// The features in a note, when they are worth keeping: somebody may have changed them.
pub fn kept_features(features: &str) -> Option<String> {
    let imported = |line: &str| line.trim().is_empty() || js::test(re(r"^\s*- (?:Quantity: \d+|Source: Amazon data export)\s*$", ""), line);
    Some(features.replace("\r\n", "\n")).filter(|text| !text.lines().all(imported))
}

/// `depth` counts the directories between this file and the Orders root. `marketplace` is the
/// Amazon store that the review links open.
pub fn build_note(payload: &Value, extras: &[ItemExtra], depth: usize, marketplace: &str) -> String {
    let empty = Vec::new();
    let items = match prop(payload, "items") {
        Some(Value::Array(a)) => a,
        _ => &empty,
    };
    let mut brands = Vec::new();
    let mut prices = Vec::new();
    let mut asins = Vec::new();
    let mut urls = Vec::new();
    let mut revieweds = Vec::new();
    let mut ratings = Vec::new();
    let mut votes_out = Vec::new();
    let mut any_votes = false;
    let mut tones = Vec::new();
    let mut any_tone = false;
    let mut items_content = String::new();
    let default_extra = ItemExtra::default();
    for (i, item) in items.iter().enumerate() {
        let extra = extras.get(i).unwrap_or(&default_extra);
        brands.push(yaml_escape_v(prop(item, "brand")));
        prices.push(yaml_escape_v(prop(item, "current_price")));
        asins.push(yaml_escape_v(prop(item, "asin")));
        urls.push(yaml_escape_v(prop(item, "link")));
        let posted = extra.posted;
        revieweds.push(if posted { "true" } else { "false" });
        let rating = if !nullish(&extra.rating) { extra.rating.clone() } else { prop(item, "review_rating").cloned() };
        ratings.push(yaml_escape_v(rating.as_ref()));
        let votes = extra.helpful_votes.or_else(|| non_negative_int(prop(item, "helpful_votes")));
        if votes.is_some() {
            any_votes = true;
        }
        votes_out.push(js::num_to_string(votes.unwrap_or(0.0)));
        if !extra.tone.is_empty() {
            any_tone = true;
        }
        tones.push(yaml_escape(&extra.tone));
        let image = if !nullish(&extra.image) { extra.image.clone() } else { image_path_from_url(prop(item, "image"), prop(item, "asin")) };
        // Dashboard image paths are relative to Orders. A Markdown reader
        // resolves them relative to the note, which may be in a month folder.
        let mut href = to_str(image.as_ref());
        if href.strip_prefix("assets/").is_some_and(|name| !name.is_empty() && !name.contains(['/', '\\'])) {
            href.insert_str(0, &"../".repeat(depth));
        }
        let review = extra.review.clone().unwrap_or_else(|| PLACEHOLDER.to_string());
        let above = if extra.above.is_empty() { String::new() } else { format!("{}\n\n", extra.above) };
        let below = if extra.below.is_empty() { String::new() } else { format!("\n{}\n", extra.below) };
        items_content.push_str(&format!(
            "\n### {}\n\n![image]({})\n\n#### Features\n{}\n\n{}\n{}{}(https://www.{}/review/create-review?asin={})\n\n{}\n- [{}] Posted to Amazon?{}\n{}\n---\n",
            to_str(prop(item, "name")),
            href,
            sections::safe_features(&extra.features.clone().unwrap_or_else(|| to_str(prop(item, "features")))),
            REVIEW_HEADER,
            above,
            REVIEW_LINK,
            marketplace,
            to_str(prop(item, "asin")),
            review,
            if posted { "x" } else { " " },
            extra.remark,
            below,
        ));
    }
    let votes_line = if any_votes { format!("helpful_votes: [{}]\n", votes_out.join(", ")) } else { String::new() };
    let tone_line = if any_tone { format!("tone: [{}]\n", tones.join(", ")) } else { String::new() };
    let backfill_line = if prop(payload, "backfill") == Some(&Value::Bool(true)) { "backfill: true\n" } else { "" };
    format!(
        "---\ntype: order\norder_id: {}\ndate: {}\ntotal: {}\nstatus: {}\nship_to: {}\n{}brand: [{}]\nprice: [{}]\nasin: [{}]\nurl: [{}]\nreviewed: [{}]\nrating: [{}]\n{}{}---\n# Order {}\n\n**Order Date:** {}\n**Total:** {}\n**Status:** {}\n**Ship To:** {}\n\n---\n\n## 📦 Items\n{}\n",
        yaml_escape_v(prop(payload, "order_id")),
        yaml_escape_v(prop(payload, "date")),
        yaml_escape_v(prop(payload, "total")),
        yaml_escape_v(prop(payload, "status")),
        yaml_escape_v(prop(payload, "ship_to")),
        backfill_line,
        brands.join(", "),
        prices.join(", "),
        asins.join(", "),
        urls.join(", "),
        revieweds.join(", "),
        ratings.join(", "),
        votes_line,
        tone_line,
        to_str(prop(payload, "order_id")),
        to_str(prop(payload, "date")),
        to_str(prop(payload, "total")),
        to_str(prop(payload, "status")),
        to_str(prop(payload, "ship_to")),
        items_content,
    )
}

/// A new note with what somebody added to the properties of the old one.
pub fn keep_properties(note: String, old: &str) -> String {
    let added = lists::added(frontmatter(old).unwrap_or_default());
    let Some(at) = lists::properties(&note).filter(|_| !added.is_empty()) else { return note };
    let mut lines: Vec<String> = note[at.clone()].lines().map(String::from).collect();
    for (name, text) in added {
        match lines.iter_mut().find(|line| !name.is_empty() && line.starts_with(&format!("{}:", name))) {
            Some(line) => line.push_str(&format!(" {}", text)),
            None => lines.push(text),
        }
    }
    format!("{}{}{}", &note[..at.start], lines.join("\n"), &note[at.end..])
}

// ---------------------------------------------------------------------------
// Reading a note
// ---------------------------------------------------------------------------

pub fn scalar_field(fm: &str, name: &str) -> String {
    let q = re(&format!(r#"^{}:\s*"((?:\\.|[^"\\])*)"\s*$"#, name), "m");
    if let Some(m) = find(q, fm) {
        let inner = m.group(fm, 1).unwrap_or("");
        return js::replace_with(re(r#"\\(["'\\])"#, "g"), inner, true, |mm, s| mm.group(s, 1).unwrap_or("").to_string());
    }
    let p = re(&format!(r"^{}:\s*(.*?)\s*$", name), "m");
    match find(p, fm) {
        Some(m) => m.group(fm, 1).unwrap_or("").to_string(),
        None => String::new(),
    }
}

/// The properties at the top of a note.
pub fn frontmatter(content: &str) -> Option<&str> {
    lists::properties(content).map(|r| &content[r])
}

/// Every product number a lookup can find in a note.
pub fn listed_asins(content: &str) -> std::collections::HashSet<String> {
    frontmatter(content).map(|fm| parse_array_field(fm, "asin")).unwrap_or_default().into_iter().collect()
}

pub fn parse_order_date(s: &str) -> Option<f64> {
    crate::jsdate::parse(&s.replacen("Ordered on ", "", 1))
}

pub struct ParsedNote {
    pub order: Value,
    pub sort_key: f64,
}

/// One note -> the /api/orders order object (no absolute paths).
pub fn parse_note(content: &str, rel_path: &str, modified: f64, image_for: &dyn Fn(&str) -> Option<String>) -> Option<ParsedNote> {
    let fm = frontmatter(content)?;
    let layout = Layout::read(content);
    let list = |field: &str| values(fm, field, &layout.products).unwrap_or_default();
    let (brands, prices, ratings, urls) = (list("brand"), list("price"), list("rating"), list("url"));
    let (revieweds, votes, tones) = (list("reviewed"), list("helpful_votes"), list("tone"));
    let date_str = scalar_field(fm, "date");
    let parsed_date = parse_order_date(&date_str);

    let get = |v: &Vec<String>, i: Option<usize>| i.and_then(|i| v.get(i)).cloned().unwrap_or_default();
    let mut items = Vec::new();
    for section in &layout.sections {
        let i = section.product;
        let asin = layout.asin(section).to_string();
        // Words that may be another product's are not shown as this one's.
        let review = if section.clear { section.review() } else { "" };
        let (title, review_text) = title_and_text(review);
        let draft_rating = written_rating(review).map(js::num_to_string);
        let image = if asin.is_empty() { Value::Null } else { image_for(&asin).map(Value::String).unwrap_or(Value::Null) };
        let hv = non_negative_int_str(Some(&get(&votes, i))).unwrap_or(0.0);
        let mut it = Map::new();
        it.insert("asin".into(), json!(asin));
        it.insert("name".into(), json!(if section.name.is_empty() || !section.clear { &asin } else { section.name }));
        it.insert("brand".into(), json!(get(&brands, i)));
        it.insert("price".into(), json!(get(&prices, i)));
        it.insert("helpfulVotes".into(), js::jnum(hv));
        it.insert("tone".into(), json!(get(&tones, i)));
        it.insert("rating".into(), json!(get(&ratings, i)));
        it.insert("draftRating".into(), json!(draft_rating.unwrap_or_default()));
        it.insert("url".into(), json!(get(&urls, i)));
        it.insert("image".into(), image);
        it.insert("reviewed".into(), json!(get(&revieweds, i) == "true"));
        it.insert("hasDraft".into(), json!(!review_text.is_empty()));
        it.insert("posted".into(), json!(section.posted && section.clear));
        it.insert("reviewTitle".into(), json!(title));
        it.insert("reviewText".into(), json!(review_text));
        if !section.clear {
            it.insert("unclear".into(), json!(true));
        }
        items.push(Value::Object(it));
    }
    let mut o = Map::new();
    o.insert("orderId".into(), json!(scalar_field(fm, "order_id")));
    o.insert("date".into(), json!(date_str));
    o.insert("total".into(), json!(scalar_field(fm, "total")));
    o.insert("status".into(), json!(scalar_field(fm, "status")));
    o.insert("shipTo".into(), json!(scalar_field(fm, "ship_to")));
    o.insert("path".into(), json!(rel_path));
    o.insert("modified".into(), js::jnum(modified));
    o.insert("items".into(), Value::Array(items));
    Some(ParsedNote { order: Value::Object(o), sort_key: parsed_date.unwrap_or(modified) })
}

// ---------------------------------------------------------------------------
// Editing a note
// ---------------------------------------------------------------------------

/// The title and the words of a review, without its rating.
pub fn title_and_text(review: &str) -> (String, String) {
    let part = |pattern: &str| find(re(pattern, ""), review).map_or("", |m| js::trim(m.group(review, 1).unwrap_or("")));
    (part(r"\*\*Title:\*\*[ \t]*(.+)").to_string(), part(r"\*\*Review:\*\*([\s\S]*)$").to_string())
}

/// The title and text of a review, as the review form gets them. None while one is empty.
pub fn review_in_section(section: &Section) -> Option<(String, String)> {
    let (title, text) = title_and_text(section.review());
    let written = !title.is_empty() && !text.is_empty() && !text.contains("Write your review for this item below");
    written.then_some((title, text))
}

/// The title and the words of a review as they go into a note.
pub fn review_lines(title: &str, text: &str) -> String {
    let title = js::replace_str(re(r"\r?\n", "g"), &safe_review_text(title), true, " ");
    format!("**Title:** {}\n**Review:** {}", title, safe_review_text(text))
}

pub fn update_review_block(md: &str, asin: &str, title: &str, text: &str, rating: Option<f64>) -> Option<String> {
    let layout = Layout::read(md);
    let section = layout.of(asin)?;
    let rating_line = match rating {
        Some(r) => Some(format!("**Rating:** {}", normalize_rating(r))),
        None => find(re(r"^\*\*Rating:\*\*[^\n]*$", "m"), section.review()).map(|m| m.text(section.review()).to_string()),
    };
    Some(section.with_review(&format!("{}{}", rating_line.map(|l| l + "\n").unwrap_or_default(), review_lines(title, text))))
}

/// Put one value into a list. Fails when the list does not have a value for each product, or
/// cannot be read: writing it back would move or lose the others.
pub fn set_frontmatter_array_value(md: &str, field: &str, asin: &str, value: &str) -> Result<String, String> {
    let at = lists::properties(md).unwrap_or_default();
    let fm = &md[at.clone()];
    let products = products(fm);
    let index = products.iter().position(|a| a == asin).ok_or_else(|| format!("its list \"asin\" does not have {}", asin))?;
    let mut values = values(fm, field, &products)?;
    values[index] = value.to_string();
    let mut line = format!("{}: [{}]", field, values.iter().map(|v| yaml_escape(v)).collect::<Vec<_>>().join(", "));
    let mut out = md.to_string();
    match lists::field(fm, field) {
        Field::List(old) => {
            for (_, comment) in old.comments.iter().filter(|(at, _)| *at < old.range.end) {
                line.push_str(&format!(" {}", comment));
            }
            out.replace_range(at.start + old.range.start..at.start + old.range.end, &line);
        }
        _ => out.insert_str(at.end, &format!("{}{}", if md[at.end..].starts_with('\r') { "\r\n" } else { "\n" }, line)),
    }
    Ok(out)
}

/// Tick or clear the checkbox of a product. Returns (new content, changed).
pub fn set_checkbox(content: &str, asin: &str, posted: bool) -> (String, bool) {
    let new = Layout::read(content).of(asin).map_or_else(|| content.to_string(), |section| section.with_checkbox(posted));
    let changed = new != content;
    (new, changed)
}

// ---------------------------------------------------------------------------
// Misc
// ---------------------------------------------------------------------------

pub fn guidance_for(err: &str) -> Value {
    let g = |message: &str, steps: &[&str]| json!({ "message": message, "steps": steps });
    if err.contains("login-required") {
        return g(
            "Your Amazon session expired.",
            &[
                "Run SETUP LOGIN to open the setup browser window.",
                "Log in to your Amazon account in that window.",
                "If you use Brave, turn Shields down for amazon.com.",
                "Close the window, then retry the sync.",
            ],
        );
    }
    if err.contains("no-browser") {
        return g(
            "No Chromium-based browser found.",
            &[
                "Install Brave, Edge or Chromium (Google Chrome no longer loads the extension in headless runs).",
                "Or set \"browserPath\" in config.json to your browser executable.",
            ],
        );
    }
    if err.starts_with("timeout") {
        return g("The sync browser didn't finish in time.", &[
            "This is usually a login or Shields issue — run SETUP LOGIN and check that the page loads.",
            "Google Chrome ignores the extension in headless runs (since Chrome 137): use Brave, Edge or Chromium, or point \"browserPath\" at one.",
        ]);
    }
    if err.contains("browser-stalled") {
        return g("The sync browser started but the extension never responded.", &[
            "Run SETUP LOGIN and confirm the orders page loads while logged in.",
            "If it persists, delete the browser-profile folder (see the SYNC tab for its path) and run SETUP LOGIN again.",
            "Make sure Brave Shields are down for amazon.com in the setup window.",
            "Google Chrome ignores the extension in headless runs (since Chrome 137): use Brave, Edge or Chromium, or point \"browserPath\" at one.",
        ]);
    }
    if err.contains("browser-exited") {
        return g(
            "The sync browser crashed or closed on its own.",
            &[
                "Run SETUP LOGIN and check the window opens and stays open.",
                "If it closes instantly, delete the browser-profile folder (see the SYNC tab for its path) and run SETUP LOGIN again.",
                "Make sure your browser is up to date.",
            ],
        );
    }
    if err.contains("gemini-limit") {
        return g(
            "Daily Gemini request budget reached.",
            &["Sync writes no new review drafts until midnight.", "Raise geminiDailyLimit if your AI Studio tier allows."],
        );
    }
    json!({ "message": err, "steps": [] })
}

pub fn csv_escape(s: &str) -> String {
    let mut s = s.to_string();
    if js::test(re(r"^\s*[=+\-@]", ""), &s) {
        s = format!("'{}", s);
    }
    if s.contains('"') || s.contains(',') || s.contains('\r') || s.contains('\n') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

/// Drop later items whose ASIN already appeared (first occurrence wins).
pub fn dedupe_items_by_asin(items: &[Value], order_id: Option<&Value>) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let asin = to_str_or_empty(match item {
            Value::Object(m) => m.get("asin"),
            _ => None,
        });
        if asin.is_empty() {
            out.push(item.clone());
            continue;
        }
        if !seen.insert(asin.clone()) {
            crate::log!("[Dedupe] Dropped duplicate ASIN {} in order {}", asin, to_str(order_id));
            continue;
        }
        out.push(item.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_arrays() {
        let c = "brand: [\"Acme, Inc.\", \"\", \"Foo]Bar\"]\nasin: [\"A1\", \"B2\"]\n";
        assert_eq!(parse_aligned_array(c, "brand"), vec!["Acme, Inc.", "", "Foo]Bar"]);
        assert_eq!(parse_array_field(c, "asin"), vec!["A1", "B2"]);
        assert_eq!(yaml_escape("a\"b\\c\r\nd"), "\"a\\\"b\\\\c d\"");
    }

    #[test]
    fn prices() {
        assert_eq!(parse_price_str("$1,234.56"), Some(1234.56));
        assert_eq!(parse_price_str("1.234,56 €"), Some(1234.56));
        assert_eq!(parse_price_str("12,99"), Some(12.99));
        assert_eq!(parse_price_str("1,234"), Some(1234.0));
        assert_eq!(parse_price_str("free"), None);
    }

    #[test]
    fn seeds() {
        assert_eq!(seed_from_string(""), 2_166_136_261);
        assert_eq!(seed_from_string("a"), 0xe40c292c);
    }
}
