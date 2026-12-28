//! Notes that somebody edited by hand: what the app reads in them, and what it leaves alone when
//! it cannot tell which product a review belongs to.

use super::*;
use crate::owned::{Change, Place, What};

pub(super) const A: &str = "B0UNTIDY0A";
pub(super) const B: &str = "B0UNTIDY0B";

/// One order in a folder of its own, with the web server the dashboard and the extension use.
pub(super) struct Vault {
    pub(super) site: Site,
    _dir: TempDir,
}

impl Vault {
    pub(super) fn new(tag: &str) -> Vault {
        let dir = TempDir::new(tag);
        let vault = Vault { site: Site::new(dir.path(), json!({})), _dir: dir };
        assert_eq!(vault.sync(), 200);
        vault
    }
    /// Two products with a review each, the first one posted.
    pub(super) fn written(tag: &str) -> Vault {
        let vault = Vault::new(tag);
        for (asin, title, text, rating) in [(A, "First", "Words one.", 3), (B, "Second", "Words two.", 5)] {
            assert_eq!(vault.save(asin, title, text, rating), 200);
        }
        assert_eq!(vault.mark(A, true), 200);
        vault
    }
    pub(super) fn store(&self) -> &Store {
        &self.site.app.store
    }
    pub(super) fn items() -> Value {
        // Names without the product number, so that only the link has it.
        let (mut a, mut b) = (widget(A), widget(B));
        (a["name"], b["name"]) = (json!("Lamp"), json!("Bulb"));
        json!([a, b])
    }
    pub(super) fn sync(&self) -> u16 {
        self.site.post("/api/sync", order("7-1", Vault::items()))
    }
    pub(super) fn save(&self, asin: &str, title: &str, text: &str, rating: i64) -> u16 {
        self.site.post("/api/save-review", json!({ "asin": asin, "orderId": "7-1", "title": title, "text": text, "rating": rating }))
    }
    pub(super) fn mark(&self, asin: &str, posted: bool) -> u16 {
        self.site.post("/api/mark-posted", json!({ "asin": asin, "orderId": "7-1", "posted": posted }))
    }
    pub(super) fn text(&self) -> String {
        note_text(self.store(), "7-1")
    }
    pub(super) fn write(&self, text: &str) {
        self.store().overwrite(&self.store().find_order_file("7-1").unwrap(), text).unwrap();
    }
    /// Change the note as an editor would. The change must be one.
    pub(super) fn edit(&self, change: impl Fn(&str) -> String) {
        let before = self.text();
        let after = change(&before);
        assert_ne!(before, after);
        self.write(&after);
    }
    /// What the dashboard shows of a product.
    pub(super) fn item(&self, asin: &str) -> Value {
        let orders = self.site.get("/api/orders");
        let items = orders["orders"][0]["items"].as_array().unwrap().clone();
        items.into_iter().find(|i| i["asin"] == asin).unwrap_or(Value::Null)
    }
    /// What the review form on Amazon gets for a product.
    pub(super) fn form(&self, asin: &str) -> Option<Value> {
        let reply = http::find_review(self.store(), asin);
        (reply.status == 200).then(|| js::json_parse(&String::from_utf8_lossy(&reply.body)).unwrap())
    }
}

/// Without the lines that match.
fn without(text: &str, line: &str) -> String {
    js::replace_str(js::re(&format!("^{}.*\n", line), "gm"), text, true, "")
}

/// With the picture of each product.
fn with_pictures(text: &str) -> String {
    [A, B].iter().fold(text.into(), |t, asin| t.replacen("![image]()", &format!("![image](../../assets/{asin}.jpg)"), 1))
}

/// Without the first product, from its heading to the next one.
fn without_first_product(text: &str) -> String {
    let (start, end) = (text.find("### Lamp").unwrap(), text.find("### Bulb").unwrap());
    format!("{}{}", &text[..start], &text[end..])
}

#[test]
fn a_product_without_its_part_leaves_its_neighbour_alone() {
    for link in [true, false] {
        let v = Vault::written("neighbour");
        assert_eq!(v.mark(A, false), 200);
        v.edit(|t| {
            let t = without_first_product(t);
            if link {
                t
            } else {
                without(&t, r"\[.*create-review")
            }
        });
        let before = v.text();
        assert_ne!(v.mark(A, true), 200, "there is no checkbox of this product to tick");
        assert_ne!(v.save(A, "Mine", "Other words.", 1), 200);
        assert_eq!(v.form(A), None);
        assert_eq!(v.text(), before);
        let answer = v.sync();
        if !link {
            // Nothing says whose review this is.
            assert_ne!(answer, 200);
            assert_eq!(v.text(), before);
            continue;
        }
        assert_eq!(answer, 200);
        let (a, b) = (v.item(A), v.item(B));
        assert_eq!((&a["reviewText"], &a["posted"], &a["draftRating"]), (&json!(""), &json!(false), &json!("")));
        assert_eq!((&b["reviewText"], &b["posted"], &b["draftRating"]), (&json!("Words two."), &json!(false), &json!("5")));
    }
}

#[test]
fn a_review_whose_product_is_no_longer_listed_stays() {
    let v = Vault::written("unlisted");
    let only_b = || v.site.post("/api/sync", order("7-1", json!([Vault::items()[1]])));
    assert_eq!(v.sync(), 200);
    let before = v.item(A);
    assert_eq!((only_b(), v.item(A)), (200, before));
    // Without a word or a tick of the owner's there is nothing to keep.
    assert_eq!(v.mark(A, false), 200);
    let review = "**Rating:** 3\n**Title:** First\n**Review:** Words one.";
    v.edit(|t| t.replace(review, notes::PLACEHOLDER).replace("- feature\n", "\n"));
    assert_eq!(only_b(), 200);
    assert_eq!((v.item(A), &v.item(B)["reviewText"]), (Value::Null, &json!("Words two.")));
}

#[test]
fn words_between_two_products_that_grew_together_stay() {
    for with_heading in [true, false] {
        let v = Vault::written("together");
        let header = format!("{}\n", notes::REVIEW_HEADER);
        v.edit(|t| t.replacen(&header, &format!("{}So far so good.\n", header), 1));
        // From the first link to the heading of the second product, and the heading of the first
        // review: its words now stand above the review of the second product.
        v.edit(|t| {
            let end = t.find("### Bulb").unwrap() + "### Bulb".len();
            format!("{}{}", &t[..t.find("[✍️").unwrap()], &t[end..]).replacen(&header, "", 1)
        });
        if !with_heading {
            v.edit(|t| without(t, "### Lamp"));
        }
        let before = v.text();
        assert!(before.contains("So far so good."));
        assert_ne!(v.sync(), 200);
        assert_eq!(v.text(), before);
    }
}

#[test]
fn products_in_another_order_without_links_are_not_guessed() {
    let v = Vault::written("swapped");
    v.edit(|t| {
        let (lamp, bulb) = (t.find("### Lamp").unwrap(), t.find("### Bulb").unwrap());
        without(&format!("{}{}\n{}", &t[..lamp], &t[bulb..], &t[lamp..bulb]), r"\[.*create-review")
    });
    let before = v.text();
    assert_ne!(v.sync(), 200, "the headings say that the first review is of the second product");
    assert_eq!(v.text(), before);
}

#[test]
fn a_review_that_may_be_of_two_products_is_not_shown() {
    let v = Vault::written("mixed");
    // From the first checkbox to the heading of the second review.
    v.edit(|t| {
        let end = t.rfind(notes::REVIEW_HEADER).unwrap() + notes::REVIEW_HEADER.len();
        format!("{}{}", &t[..t.find("- [x] Posted").unwrap()], &t[end..])
    });
    let before = v.text();
    let a = v.item(A);
    assert_eq!((&a["unclear"], &a["reviewText"], &a["hasDraft"], &a["posted"]), (&json!(true), &json!(""), &json!(false), &json!(false)));
    assert_eq!((v.form(A), v.mark(A, true), v.save(A, "Mine", "Other words.", 1)), (None, 404, 404));
    assert_ne!(v.sync(), 200);
    assert_eq!(v.text(), before);
}

#[test]
fn the_review_form_never_gets_another_products_words() {
    let v = Vault::written("form");
    v.edit(|t| with_lists_on_lines(t).replacen(notes::REVIEW_HEADER, "", 1));
    assert_eq!(v.form(B).unwrap()["text"], "Words two.");
    // Its link still says whose review the first one is.
    assert!(v.form(A).is_none_or(|form| form["text"] == "Words one." && form["rating"] == 3));
    v.edit(without_first_product);
    assert_eq!(v.form(A), None);
}

#[test]
fn a_checkbox_line_in_the_words_does_not_end_a_review() {
    let v = Vault::new("boxes");
    let words = "Good:\n- [ ] cheap\n- [x] light\nBad: nothing.";
    assert_eq!(v.save(A, "Mine", words, 4), 200);
    v.edit(|t| t.replacen("- [ ] Posted to Amazon?", "Posted to Amazon?", 1));
    assert_eq!(v.item(A)["reviewText"], words);
    assert_eq!(v.sync(), 200);
    assert_eq!(v.item(A)["reviewText"], words);
    v.edit(|t| t.replacen("- [ ] Posted to Amazon?", "Posted to Amazon?", 1));
    assert_eq!(v.mark(A, true), 200);
    assert_eq!((&v.item(A)["reviewText"], &v.item(A)["posted"]), (&json!(words), &json!(true)));
    v.edit(|t| t.replacen("- [x] Posted to Amazon?", "Posted to Amazon?", 1));
    assert_eq!(v.save(A, "Mine", "Other words.", 4), 200);
    assert!(!v.text().contains("cheap") && !v.text().contains("light"), "{}", v.text());
}

#[test]
fn only_the_checkbox_line_ends_a_review() {
    for words in [
        "First.\nPosted to Amazon? No, still testing.\nLast.",
        "First.\n- Not [x] Posted to Amazon? yet\nLast.",
        "First.\n- [x] The list says: Posted to Amazon? Yes\nLast.",
    ] {
        let v = Vault::new("asked");
        v.edit(|t| t.replacen(notes::PLACEHOLDER, &format!("**Rating:** 4\n**Title:** Mine\n**Review:** {}", words), 1));
        for _ in 0..2 {
            assert_eq!(v.item(A)["reviewText"], words);
            assert_eq!(v.form(A).unwrap()["text"], words);
            assert_eq!(v.sync(), 200);
        }
        assert_eq!(v.mark(A, true), 200);
        assert_eq!((&v.item(A)["reviewText"], &v.item(A)["posted"]), (&json!(words), &json!(true)));
    }
}

#[test]
fn a_line_typed_in_an_editor_does_not_end_a_review() {
    for words in ["Before.\n---\nAfter.", "Before.\n\n---\n\n### After\n\nMore.\n---\nEnd."] {
        let v = Vault::new("rule");
        v.edit(|t| t.replacen(notes::PLACEHOLDER, &format!("**Title:** Mine\n**Review:** {}", words), 1));
        for _ in 0..2 {
            assert_eq!(v.item(A)["reviewText"], words);
            assert_eq!(v.sync(), 200);
        }
        assert_eq!(v.mark(A, true), 200);
        assert_eq!((&v.item(A)["reviewText"], &v.item(A)["posted"]), (&json!(words), &json!(true)));
        assert_eq!(v.item(B)["posted"], false);
        assert_eq!(v.text().matches("Posted to Amazon?").count(), 2, "{}", v.text());
        // Nor when all below the words is gone.
        assert_eq!(v.save(B, "Mine", "Words of the last one.", 4), 200);
        v.edit(|t| t.replace("Words of the last one.", words));
        v.edit(|t| t[..t.rfind("- [ ] Posted").unwrap()].into());
        for _ in 0..2 {
            assert_eq!(v.item(B)["reviewText"], words);
            assert_eq!(v.sync(), 200);
        }
    }
}

#[test]
fn stars_and_votes_stay_with_their_product_however_the_list_is_written() {
    let list = |field: &str, a: &str, b: &str| {
        vec![
            format!("{field}: [\"{a}\", \"{b}\"]"),
            format!("{field}: ['{a}', '{b}']"),
            format!("{field}: [{a}, {b}] # mine"),
            format!("{field}: [\n  \"{a}\", # one\n\n  {b},\n]"),
            format!("{field}:\n  [{a}, {b}]"),
            format!("{field}:\n  - \"{a}\"\n  - '{b}'"),
            format!("{field}:\n- {a}\n- {b}"),
            format!("{field}:\n  - {a}\n\n  - {b}\n"),
            format!("{field}: # mine\n\n  - {a} # one\n  # two\n  - {b}"),
        ]
    };
    let v = Vault::written("stars");
    let tidy = v.text();
    for (rating, votes) in list("rating", "2", "4").iter().zip(list("helpful_votes", "3", "9")) {
        let edited = js::replace_with(js::re("^rating: .*$", "m"), &tidy, false, |_, _| format!("{}\n{}", rating, votes));
        for edited in [edited.clone(), edited.replace('\n', "\r\n")] {
            v.write(&edited);
            for _ in 0..2 {
                let (a, b) = (v.item(A), v.item(B));
                assert_eq!((&a["rating"], &b["rating"]), (&json!("2"), &json!("4")), "{}", rating);
                assert_eq!((&a["helpfulVotes"], &b["helpfulVotes"]), (&json!(3), &json!(9)), "{}", votes);
                assert_eq!(v.sync(), 200);
            }
            v.write(&edited);
            assert_eq!(v.site.post("/api/review-check-result", json!({ "asin": B, "reviewed": false, "helpful_votes": 12 })), 200);
            let (a, b) = (v.item(A), v.item(B));
            assert_eq!((&a["helpfulVotes"], &b["helpfulVotes"]), (&json!(3), &json!(12)), "{}", v.text());
            assert_eq!((&a["rating"], &b["rating"]), (&json!("2"), &json!("4")), "{}", v.text());
        }
    }
}

#[test]
fn a_list_with_a_value_missing_is_not_guessed() {
    let v = Vault::written("short");
    v.edit(|t| js::replace_str(js::re("^rating: .*$", "m"), t, false, "rating: [\"4\"]"));
    let before = v.text();
    assert_ne!(v.sync(), 200, "the value may be of either product");
    assert_eq!(v.text(), before);
    assert_eq!((&v.item(A)["rating"], &v.item(B)["rating"]), (&json!(""), &json!("")));
    v.edit(|t| js::replace_str(js::re("^rating: .*$", "m"), t, false, "rating: []"));
    assert_eq!(v.sync(), 200);
}

#[test]
fn lists_are_read_from_the_properties_only() {
    let v = Vault::new("properties");
    v.edit(|t| {
        let t = js::replace_str(js::re("^rating: .*$", "m"), t, false, "my_rating: [2, 2]\nrating:\n  - 5\n  - 3");
        t.replacen(notes::PLACEHOLDER, "**Title:** Mine\n**Review:** My notes:\nrating: [1, 1]\nhelpful_votes: [7, 7]", 1)
    });
    for _ in 0..2 {
        let (a, b) = (v.item(A), v.item(B));
        assert_eq!((&a["rating"], &b["rating"]), (&json!("5"), &json!("3")), "{}", v.text());
        assert_eq!(a["helpfulVotes"], 0, "{}", v.text());
        assert_eq!(v.sync(), 200);
    }
}

#[test]
fn a_rating_in_words_or_stars_is_kept() {
    for (typed, stars) in [
        ("4 out of 5", "4"),
        ("4 out of 5 stars", "4"),
        ("4/5", "4"),
        ("4 of 5", "4"),
        ("★★★★", "4"),
        ("★★★★☆", "4"),
        ("⭐⭐⭐⭐", "4"),
        ("⭐️⭐️⭐️⭐️", "4"),
        ("10/10", ""),
    ] {
        for (words, review) in [("", ""), ("\nMy words.", "My words.")] {
            let v = Vault::new("typed");
            v.edit(|t| t.replacen("**Rating:** \n**Review:** ", &format!("**Rating:** {}\n**Review:** {}", typed, words), 1));
            for _ in 0..2 {
                assert_eq!(v.sync(), 200);
                assert!(v.text().contains(&format!("**Rating:** {}\n", typed)), "{}", v.text());
                let a = v.item(A);
                assert_eq!((&a["draftRating"], &a["reviewText"]), (&json!(stars), &json!(review)), "{}", typed);
            }
        }
    }
    // Words after the label that are no rating are words.
    let v = Vault::new("typed");
    v.edit(|t| t.replacen("**Rating:** \n**Review:** ", "**Rating:** 4 of my friends like it\n**Review:** ", 1));
    assert_eq!(v.sync(), 200);
    assert_eq!(v.item(A)["reviewText"], "of my friends like it");
}

#[test]
fn a_link_that_was_changed_is_no_review() {
    for link in [
        "[✍ Leave a Review on Amazon](https://www.amazon.com/review/create-review?asin=B0UNTIDY0A)",
        "[Review it](https://www.amazon.com/review/create-review/?ie=UTF8&asin=B0UNTIDY0A)",
        "https://www.amazon.com/review/create-review?asin=B0UNTIDY0A",
        "[✍️ Leave a Review on Amazon]",
        "Leave a Review on Amazon",
    ] {
        let v = Vault::new("link");
        v.edit(|t| js::replace_with(js::re(r"^\[.*create-review.*$", "m"), t, false, |_, _| link.to_string()));
        for _ in 0..2 {
            assert_eq!(v.sync(), 200);
            assert_eq!(v.item(A)["hasDraft"], false, "{}", v.text());
            assert!(v.text().contains(notes::PLACEHOLDER));
            assert_eq!(v.text().matches("Leave a Review on Amazon").count(), 2, "{}", v.text());
        }
    }
}

#[test]
fn words_beside_the_review_stay_where_they_are() {
    let v = Vault::written("beside");
    v.edit(|t| {
        let t = t.replacen(notes::REVIEW_HEADER, &format!("{}\nTyped above the link.", notes::REVIEW_HEADER), 1);
        t.replacen("- [x] Posted to Amazon?", "- [x] Posted to Amazon? ✅ 2026-08-02\n\nTyped below the box.\n---\nAnd below a line.", 1)
    });
    for _ in 0..2 {
        let text = v.text();
        for words in ["Typed above the link.", "? ✅ 2026-08-02\n", "Typed below the box.", "And below a line."] {
            assert_eq!(text.matches(words).count(), 1, "{}: {}", words, text);
        }
        assert_eq!((&v.item(A)["reviewText"], &v.item(A)["posted"]), (&json!("Words one."), &json!(true)));
        assert_eq!(v.form(A).unwrap()["text"], "Words one.");
        assert_eq!(v.sync(), 200);
    }
    assert_eq!(v.save(A, "First", "Changed.", 3), 200);
    assert!(v.text().contains("Typed above the link.") && v.text().contains("Typed below the box."));
}

#[test]
fn a_change_anywhere_in_a_draft_makes_it_the_owners() {
    let draft = "Good:\n--- Fit ---\nIt fits.";
    let t = TempDir::new("whole");
    let mock = Mock::new(move |_, _, _| draft_reply("A title", draft));
    let store = drafting_store(t.path(), &mock);
    sync(&store, order("7-2", json!([widget(A)])));
    let file = store.find_order_file("7-2").unwrap();
    let drafted = store::read_text(&file).unwrap();
    assert!(drafted.contains(draft) && offered(&store, A)["error"].is_string());
    for own in ["Good:\n--- Fit ---\nToo wide for me.", "Good:\n--- Fit ---\nIt fits.\n- [x] my own words"] {
        store.overwrite(&file, &drafted.replace(draft, own)).unwrap();
        assert_eq!(offered(&store, A)["text"], own);
    }
}

#[test]
fn a_draft_of_3_2_0_still_counts_as_unedited() {
    let draft = "Good:\n--- Fit ---\nIt fits.";
    let t = TempDir::new("earlier");
    let mock = Mock::new(move |_, _, _| draft_reply("A title", draft));
    let store = drafting_store(t.path(), &mock);
    sync(&store, order("7-6", json!([widget(A)])));
    // That version knew a draft by the words before such a line.
    let record = json!([notes::draft_key("Good:")]).to_string();
    std::fs::write(t.path().join(".generated-drafts.json"), record).unwrap();
    assert!(offered(&store, A)["error"].is_string());
    store.record_earlier_drafts();
    assert!(offered(&store, A)["error"].is_string());
    let file = store.find_order_file("7-6").unwrap();
    let own = store::read_text(&file).unwrap().replace("It fits.", "Too wide for me.");
    store.overwrite(&file, &own).unwrap();
    assert_eq!(offered(&store, A)["text"], "Good:\n--- Fit ---\nToo wide for me.");
}

#[test]
fn a_review_posted_during_a_regenerate_stays() {
    let t = TempDir::new("posted");
    let bare = store_with(t.path(), json!({}));
    sync(&bare, order("7-3", json!([widget(A)])));
    let file = bare.find_order_file("7-3").unwrap();
    let own = notes::update_review_block(&store::read_text(&file).unwrap(), A, "Mine", "My own words.", Some(3.0)).unwrap();
    bare.overwrite(&file, &own).unwrap();
    let note = file.clone();
    let mock = Mock::new(move |_, _, _| {
        std::fs::write(&note, notes::set_checkbox(&std::fs::read_to_string(&note).unwrap(), A, true).0).unwrap();
        draft_reply("T", "From Gemini.")
    });
    let store = drafting_store(t.path(), &mock);
    assert_eq!(http::regenerate(&store, &json!({ "asin": A, "orderId": "7-3" })).unwrap().status, 409);
    let text = store::read_text(&file).unwrap();
    assert!(text.contains("My own words.") && text.contains("- [x] Posted to Amazon?"), "{}", text);
}

#[test]
fn a_note_moved_during_a_sync_is_not_written_twice() {
    let t = TempDir::new("moved");
    let store = store_with(t.path(), json!({}));
    sync(&store, order("7-4", json!([widget(A)])));
    let file = store.find_order_file("7-4").unwrap();
    let own = notes::update_review_block(&store::read_text(&file).unwrap(), A, "Mine", "My own words.", None).unwrap();
    store.overwrite(&file, &own).unwrap();
    // While the sync waits for a picture, the note goes to another folder and gets another word.
    let archive = t.path().join("Orders/Archive/Order-7-4.md");
    let (from, to) = (file.clone(), archive.clone());
    let mock = Mock::new(move |n, _, _| {
        if n == 0 {
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::rename(&from, &to).unwrap();
            std::fs::write(&to, std::fs::read_to_string(&to).unwrap().replace("My own words.", "My own words, and more.")).unwrap();
        }
        json_reply(404, json!({}))
    });
    let mut item = widget(A);
    item["image"] = json!(format!("{}/picture.jpg", mock.url));
    sync(&store, order("7-4", json!([item])));
    assert!(mock.count() > 0);
    assert_eq!(store.walk_orders().len(), 1, "{:?}", store.walk_orders());
    assert!(note_text(&store, "7-4").contains("My own words, and more."));
}

#[test]
fn an_import_never_makes_a_second_note() {
    let t = TempDir::new("restored");
    let store = store_with(t.path(), json!({}));
    sync(&store, order("7-5", json!([widget(A)])));
    let restored = t.path().join("Orders/Restored/Order-7-5.md");
    std::fs::create_dir_all(restored.parent().unwrap()).unwrap();
    std::fs::rename(store.find_order_file("7-5").unwrap(), &restored).unwrap();
    let before = std::fs::read_to_string(&restored).unwrap();
    // The import looked before the note came back, and now gets to writing it.
    let _ = store.create_order(&mut order("7-5", json!([widget(B)])));
    assert_eq!(store.walk_orders(), std::slice::from_ref(&restored));
    assert_eq!(std::fs::read_to_string(&restored).unwrap(), before);
}

// ---------------------------------------------------------------------------
// What a write over an old note must never do
// ---------------------------------------------------------------------------

impl Vault {
    /// The two products as `items`, each with its number unless it is empty.
    pub(super) fn sync_items(&self, items: &[(&str, &str)]) -> (u16, String) {
        let items: Vec<Value> = items
            .iter()
            .map(|(name, asin)| {
                let mut item = widget(asin);
                item["name"] = json!(name);
                if asin.is_empty() {
                    item["asin"] = Value::Null;
                }
                item
            })
            .collect();
        self.answer("/api/sync", order("7-1", json!(items)))
    }
    /// The status and the reason.
    pub(super) fn answer(&self, path: &str, body: Value) -> (u16, String) {
        self.site.answer(path, body)
    }
    /// The request is refused with a reason that has these words, and the note stays as it is.
    pub(super) fn refuses(&self, (status, why): (u16, String), before: &str, words: &str) {
        assert_ne!(status, 200, "{}", self.text());
        assert_eq!(self.text(), before);
        assert!(why.contains(words), "{}", why);
    }
}

#[test]
fn two_sections_that_claim_one_product_are_nobodys() {
    let v = Vault::written("claims");
    v.edit(|t| t.replacen(&format!("create-review?asin={A}"), &format!("create-review?asin={B}"), 1));
    let before = v.text();
    for asin in [A, B] {
        assert_eq!(v.form(asin), None);
        assert_ne!(v.save(asin, "Mine", "Other words.", 1), 200);
        assert_ne!(v.mark(asin, true), 200);
        assert_ne!(v.site.post("/api/regenerate-review", json!({ "asin": asin, "orderId": "7-1", "rating": 2 })), 200);
        assert_eq!(v.text(), before);
    }
    assert_ne!(v.sync(), 200);
    assert_eq!(v.text(), before);
}

#[test]
fn what_speaks_for_two_products_or_twice_for_one_is_nobodys() {
    let link = |asin: &str| format!("create-review?asin={asin})");
    let swapped = |t: String| t.replacen(&link(A), "@", 1).replacen(&link(B), &link(A), 1).replacen('@', &link(B), 1);
    for what in ["the links changed places", "the links and not the pictures", "a second checkbox"] {
        let v = Vault::written("claims-two");
        v.edit(|t| match what {
            "a second checkbox" => t.replacen("- [x] Posted", "- [ ] Posted to Amazon?\n- [x] Posted", 1),
            "the links changed places" => swapped(t.into()),
            _ => swapped(with_pictures(t)),
        });
        let before = v.text();
        let unclear = if what == "a second checkbox" { vec![A] } else { vec![A, B] };
        for asin in unclear {
            assert_eq!(v.form(asin), None, "{}", what);
            assert_ne!(v.save(asin, "Mine", "Other words.", 1), 200, "{}", what);
        }
        assert_eq!((v.sync(), v.text()), (500, before), "{}", what);
    }
}

#[test]
fn a_review_above_the_first_product_is_not_lost() {
    let v = Vault::written("above");
    // The first product from its heading down to its link.
    v.edit(|t| format!("{}{}", &t[..t.find("### Lamp").unwrap()], &t[t.find("**Rating:** 3").unwrap()..]));
    let before = v.text();
    v.refuses(v.sync_items(&[("Lamp", A), ("Bulb", B)]), &before, "Rating:** 3");
}

#[test]
fn a_product_that_lost_its_top_keeps_its_review() {
    // What the words end with, and from where to where the note is deleted.
    let link = |asin: &str| format!("create-review?asin={asin})\n");
    let (first, second) = (link(A), link(B));
    let features = "#### Features\n- soft\n";
    for (typed, from, to) in [
        ("![image](mine.jpg)", "![image](", first.as_str()),
        ("#### Features\nfine", "![image](", &first),
        ("### My own words.", "- [x] Posted", features),
        ("### My own words.", "---\n\n### Bulb", features),
        ("### My own words.", "- [x] Posted", &second),
        ("More words.", "- [x] Posted", notes::REVIEW_HEADER),
        ("More words.", "### Lamp", "**Rating:** 3\n"),
        ("More words.", "**Rating:** 3", notes::REVIEW_HEADER),
        ("More words.", "---\n\n### Bulb", notes::REVIEW_HEADER),
    ] {
        let v = Vault::new("lost-top");
        assert_eq!((v.save(A, "First", "Words one.", 3), v.save(B, "Second", "Words two.", 5), v.mark(A, true)), (200, 200, 200));
        v.edit(|t| {
            let t = t.replacen("Words one.", &format!("Words one.\n{}", typed), 1).replace("- feature", "- soft");
            let t = t.replacen(&format!("{}\n[", notes::REVIEW_HEADER), &format!("{}\nTyped here.\n[", notes::REVIEW_HEADER), 2);
            let start = t.rfind(from).filter(|_| from.starts_with("---")).or(t.find(from)).unwrap();
            let end = if to.starts_with("####") { t.rfind(to) } else { t.find(to) }.unwrap() + to.len();
            format!("{}{}", &t[..start], &t[end..])
        });
        let before = v.text();
        for asin in [A, B] {
            let shown = v.item(asin)["reviewText"].as_str().unwrap_or("").to_string();
            assert!(!shown.contains(if asin == A { "two" } else { "one" }), "{} shows {:?} of\n{}", asin, shown, before);
        }
        let (status, why) = v.sync_items(&[("Lamp", A), ("Bulb", B)]);
        assert_eq!((status, v.text()), (500, before), "{} to {}", from, to);
        assert!(why.contains("was not changed, because"), "{}", why);
    }
}

#[test]
fn what_the_app_can_write_again_may_be_gone() {
    // A line between two products.
    let v = Vault::written("line-gone");
    assert_eq!(v.sync(), 200);
    let tidy = v.text();
    let rule = tidy.find("---\n\n### Bulb").unwrap();
    let without_rule = format!("{}{}", &tidy[..rule], &tidy[rule + 4..]);
    for write in [&|| v.sync(), &|| v.save(B, "Second", "Words two.", 5), &|| v.mark(A, true)] as [&dyn Fn() -> u16; 3] {
        v.write(&without_rule);
        assert_eq!(write(), 200);
        assert_eq!((v.sync(), v.text()), (200, tidy.clone()));
    }
    // Any part of a note without a word of the owner's.
    let v = Vault::new("blank-parts");
    let tidy = v.text();
    let pictured = with_pictures(&tidy);
    let lines: Vec<&str> = pictured.split_inclusive('\n').collect();
    let from = lines.iter().position(|line| line.starts_with("### Lamp")).unwrap();
    for start in (from..lines.len()).step_by(3) {
        for end in (start + 1..lines.len()).step_by(4) {
            v.write(&[&lines[..start], &lines[end..]].concat().concat());
            assert_eq!(v.sync(), 200, "without {:?}", &lines[start..end]);
            // The name of a product that is left alone stays below the one before, as a typed line would.
            let left_alone = "- [ ] Posted to Amazon?\n\n---\n\n### Bulb\n\n---\n\n### Bulb";
            let written = v.text().replacen(left_alone, "- [ ] Posted to Amazon?\n\n---\n\n### Bulb", 1);
            assert_eq!(written, tidy, "without {:?}", &lines[start..end]);
        }
    }
}

#[test]
fn the_check_before_writing_names_what_would_be_lost() {
    let v = Vault::written("check");
    v.edit(|t| {
        t.replacen("rating: ", "mine: \"yes\"\nhelpful_votes: [7, 0]\ntone: [\"casual\", \"\"]\nrating: ", 1)
            .replacen("\nbrand:", "\n  under: 5\nbrand:", 1)
            .replacen("- feature", "- my feature", 1)
            .replacen("- [x] Posted to Amazon?", "- [x] Posted to Amazon? on Monday", 1)
            .replacen("**Status:**", "Call the seller.\n**Status:**", 1)
    });
    let old = v.text();
    let check = |new: &str, changes: &[Change]| crate::owned::check(&old, new, changes);
    assert_eq!(check(&old, &[]), Ok(()));
    for (line, without) in [
        ("mine: \"yes\"", ""),
        ("  under: 5\n", ""),
        ("helpful_votes: [7, 0]", "helpful_votes: [0, 0]"),
        ("tone: [\"casual\", \"\"]", ""),
        ("Call the seller.", ""),
        ("- my feature", "- feature"),
        ("**Rating:** 3", "**Rating:** 4"),
        ("Words one.", "Words."),
        ("Posted to Amazon? on Monday", "Posted to Amazon?"),
        ("- [x] Posted to Amazon?", "- [ ] Posted to Amazon?"),
    ] {
        let why = check(&old.replacen(line, without, 1), &[]).unwrap_err();
        let named = line.trim().trim_start_matches("- [x] ").trim_start_matches("Posted to Amazon? o").split([':', '[']).next().unwrap();
        assert!(why.contains(named), "{} is gone: {}", line, why);
    }
    // The same line can stand there twice.
    let twice = old.replacen("Call the seller.\n", "Call the seller.\nCall the seller.\n", 1);
    assert!(crate::owned::check(&twice, &old, &[]).unwrap_err().contains("Call the seller."));
    // Nothing may appear with a product either, and a review that is written must be found again.
    let ticked = old.replacen("- [ ] Posted", "- [x] Posted", 1);
    assert!(check(&ticked, &[]).unwrap_err().contains(B));
    assert_eq!(check(&ticked, &[Change::of(Place::Section(1), &[What::Posted])]), Ok(()));
    assert!(check(&ticked, &[Change::of(Place::Section(0), &[What::Posted])]).unwrap_err().contains(B));
    let review = |text: &str| Change::review(1, "Second", text, None);
    assert_eq!(check(&old, &[review("Words two.")]), Ok(()));
    assert!(check(&old, &[review("Words three.")]).unwrap_err().contains("Second"));
}

#[test]
fn a_line_typed_outside_the_products_is_named() {
    for above in ["**Status:**", "## 📦 Items", "### Bulb", "the end"] {
        let v = Vault::written("outside");
        v.edit(|t| {
            t.replacen(above, &format!("Call the seller.\n{}", above), 1) + if above == "the end" { "Call the seller." } else { "" }
        });
        assert_eq!(v.save(B, "Mine", "Other words.", 1), 200);
        let before = v.text();
        v.refuses(v.sync_items(&[("Lamp", A), ("Bulb", B)]), &before, "\"Call the seller.\"");
    }
}

#[test]
fn a_review_saved_without_its_checkbox_gets_one() {
    let v = Vault::written("box-gone");
    let tidy = v.text().replacen("- [x]", "- [ ]", 1);
    v.write(&without(&tidy, r"- \[ \] Posted"));
    assert_eq!((v.save(A, "First", "Words one.", 3), v.save(B, "Second", "Words two.", 5)), (200, 200));
    // With a blank line above the `---`: right below a text it makes that a heading.
    assert_eq!(v.text().matches("- [ ] Posted to Amazon?\n\n---").count(), 2, "{}", v.text());
    assert_eq!((v.sync(), v.text()), (200, tidy));
}

#[test]
fn a_gift_card_with_another_name_keeps_its_review() {
    let v = Vault::new("card-renamed");
    assert_eq!(v.sync_items(&[("Gift Card", ""), ("Lamp", A)]).0, 200);
    v.edit(|t| t.replacen(notes::PLACEHOLDER, "**Rating:** 3\n**Review:** Words of the card.", 1));
    let before = v.text();
    assert_eq!(v.sync_items(&[("eGift Card", ""), ("Lamp", A)]).0, 200);
    assert_eq!(v.text(), before.replace("### Gift Card", "### eGift Card"));
}

#[test]
fn a_product_without_an_end_is_not_written_to() {
    let link = |t: &str| format!("{}\n", t.lines().find(|line| line.starts_with("[✍")).unwrap());
    let header = format!("{}\n", notes::REVIEW_HEADER);
    for what in ["the end of one and the top of the next gone", "the link above the heading"] {
        let v = Vault::written("no-end");
        v.edit(|t| match what {
            "the link above the heading" => t.replacen(&format!("{}{}", header, link(t)), &format!("{}{}", link(t), header), 1),
            _ => {
                let (end, features) = (t.find("- [x] Posted").unwrap(), t.rfind("#### Features\n").unwrap() + 14);
                format!("{}{}", &t[..end], &t[features..])
            }
        });
        let before = v.text();
        assert_eq!((v.save(A, "Mine", "Other words.", 1), v.mark(A, true), v.form(A)), (404, 404, None), "{}", what);
        assert_eq!((v.sync(), v.text()), (500, before), "{}", what);
    }
}

#[test]
fn a_part_of_a_product_among_the_lines_of_the_order_is_nobodys() {
    for part in [notes::REVIEW_HEADER, "[✍"] {
        let v = Vault::written("moved-up");
        v.edit(|t| {
            let line = t.lines().find(|line| line.starts_with(part)).unwrap();
            t.replacen(&format!("{}\n", line), "", 1).replacen("**Total:**", &format!("{}\n**Total:**", line), 1)
        });
        let before = v.text();
        assert_eq!(v.form(A), None, "{}", part);
        assert_eq!((v.save(A, "Mine", "Other words.", 1), v.mark(A, false)), (404, 404), "{}", part);
        assert_eq!((v.sync(), v.text()), (500, before), "{}", part);
    }
}

#[test]
fn a_product_without_its_heading_and_link_is_not_part_of_the_one_above() {
    // What is left between the link of the first product and the words of the second one.
    for left in ["![image]()\n\n", "#### Features\n", "**Title:** First\n"] {
        let v = Vault::written("one-above");
        v.edit(|t| {
            let (above, below) = (t.find("**Rating:** 3").unwrap(), t.find("**Title:** Second").unwrap());
            format!("{}{}{}", &t[..above], left, &t[below..])
        });
        let before = v.text();
        assert_eq!(v.form(A), None, "{}", left);
        assert_eq!((v.sync(), v.text()), (500, before), "{}", left);
    }
    // The same above the link of the second one.
    let v = Vault::written("one-below");
    v.edit(|t| {
        let t = t.replacen(&format!("{}\n", t.lines().find(|line| line.contains(A) && line.starts_with('[')).unwrap()), "", 1);
        let (box_of_a, header) = (t.find("- [x] Posted").unwrap(), t.rfind(notes::REVIEW_HEADER).unwrap());
        format!("{}{}", &t[..box_of_a], &t[header..]).replacen(&format!("{}\n", notes::REVIEW_HEADER), "", 1)
    });
    let before = v.text();
    assert_eq!((v.sync(), v.text()), (500, before));
}

#[test]
fn a_review_without_its_link_is_not_given_to_a_product_that_is_gone() {
    // The heading and the link of the first product are gone, and the link of the second one is
    // at the end of the note. The review stands in the first of two places then.
    let v = Vault::new("link-at-the-end");
    assert_eq!(v.save(B, "Second", "Words two.", 5), 200);
    v.edit(|t| {
        let links: Vec<String> = t.lines().filter(|line| line.starts_with("[✍")).map(|line| format!("{}\n", line)).collect();
        let without_first = t.replacen(&format!("{}\n{}", notes::REVIEW_HEADER, links[0]), "", 1);
        without_first.replacen(&links[1], "", 1) + &links[1]
    });
    let before = v.text();
    assert_eq!((v.form(A), v.save(A, "First", "Words one.", 3)), (None, 404), "{}", before);
    assert_eq!((v.sync(), v.text()), (500, before));
}

#[test]
fn a_picture_that_somebody_put_there_stays() {
    let v = Vault::written("own-picture");
    v.edit(|t| t.replacen("![image]()", "![image](../../assets/mine.jpg)", 1));
    assert_eq!((v.save(A, "Mine", "Other words.", 1), v.mark(A, false)), (200, 200));
    let before = v.text();
    assert!(before.contains("mine.jpg"));
    v.refuses(v.sync_items(&[("Lamp", A), ("Bulb", B)]), &before, "mine.jpg");
    // The app's own is written anew.
    v.edit(|t| t.replacen("mine.jpg", &format!("{A}.png"), 1));
    assert_eq!(v.sync(), 200);
    // And so is one of another name that the order brings, as the first versions wrote it.
    let mut item = widget(A);
    item["image"] = json!("assets/x.jpg");
    let note = notes::build_note(&order("7-1", json!([item])), &[], 0, "amazon.com");
    assert!(note.contains("\n![image](assets/x.jpg)\n"), "{}", note);
    v.write(&note);
    assert_eq!(v.site.post("/api/sync", order("7-1", json!([item]))), 200);
    assert!(v.text().contains("\n![image](../../assets/x.jpg)\n"), "{}", v.text());
}

#[test]
fn stars_and_votes_of_a_product_that_is_no_longer_listed_stay() {
    let v = Vault::new("unlisted-stars");
    v.edit(|t| t.replace("- feature\n", "\n"));
    let tidy = v.text();
    for list in ["rating: [2, 4]", "rating: [\"\", 4]\nhelpful_votes: [3, 9]", "rating: [2, 4]\ntone: [\"balanced\", \"\"]"] {
        v.write(&js::replace_str(js::re("^rating: .*$", "m"), &tidy, false, list));
        let (a, b) = (v.item(A), v.item(B));
        assert_eq!((v.sync_items(&[("Bulb", B)]).0, v.item(A), &v.item(B)["rating"]), (200, a.clone(), &b["rating"]), "{}", v.text());
        // Whoever deletes its part of the note does not want it any more, and the others keep theirs.
        v.write(&js::replace_str(js::re("^rating: .*$", "m"), &without_first_product(&tidy), false, list));
        let b = v.item(B);
        for _ in 0..2 {
            assert_eq!(v.sync_items(&[("Bulb", B)]), (200, String::new()), "{}", v.text());
            assert_eq!((v.item(A), v.item(B)), (Value::Null, b.clone()), "{}", v.text());
            assert!(!v.text().contains(A), "{}", v.text());
        }
        // An order that still has it gives it its values back.
        v.write(&js::replace_str(js::re("^rating: .*$", "m"), &without_first_product(&tidy), false, list));
        assert_eq!((v.sync(), &v.item(A)["rating"]), (200, &a["rating"]), "{}", v.text());
        assert_eq!((&v.item(A)["helpfulVotes"], &v.item(A)["tone"]), (&a["helpfulVotes"], &a["tone"]), "{}", v.text());
    }
    // So do a template and its rating.
    let (title, words) = notes::FALLBACK_REVIEWS[3];
    for (stars, title) in [("", title), ("", "Mine"), ("**Rating:** 4\n", title), ("**Rating:** 2\n", title)] {
        v.write(&tidy.replacen(notes::PLACEHOLDER, &format!("{}**Title:** {}\n**Review:** {}", stars, title, words), 1));
        let a = v.item(A);
        assert_eq!((v.sync_items(&[("Bulb", B)]).0, v.item(A)), (200, a), "{}{}", stars, title);
    }
}

#[test]
fn properties_are_read_however_they_are_written() {
    let v = Vault::new("yaml");
    let tidy = v.text();
    for list in [
        "rating: [2, 4]\nhelpful_votes: [3, 9]",
        "\"rating\": [2, 4]\n'helpful_votes': [3, 9]",
        "rating:\n  -\n    2\n  - 4\nhelpful_votes:\n  - 3\n  -\n    9",
        "rating:\n  -\n    \"2\"\n  - # none\n    4\nhelpful_votes:\n- 3\n-\n  9",
    ] {
        for open in ["---\n", "--- \n", "---\t\r\n"] {
            let text = js::replace_str(js::re("^rating: .*$", "m"), &tidy, false, list);
            v.write(&text.replacen("---\n", open, 1));
            for _ in 0..2 {
                let (a, b) = (v.item(A), v.item(B));
                assert_eq!((&a["rating"], &b["rating"]), (&json!("2"), &json!("4")), "{}", v.text());
                assert_eq!((&a["helpfulVotes"], &b["helpfulVotes"]), (&json!(3), &json!(9)), "{}", v.text());
                assert_eq!(v.sync(), 200);
            }
        }
    }
    for list in [
        "rating:\n  - >-\n    2\n  - 4",
        "rating:\n  - |\n    2\n  - 4",
        "rating: >\n  2",
        "rating:\n  - &a 2\n  - *a",
        "rating:\n  - - 2\n  - 4",
        "rating:\n  - 2\n  -\n    - 4",
        "rating:\n  stars: 2\n  more: 4",
        "rating: [2, 4] [5]",
        "rating: [2, [4]]",
        "rating: [2, 4\nmood: good",
    ] {
        v.write(&js::replace_str(js::re("^rating: .*$", "m"), &tidy, false, list));
        let before = v.text();
        v.refuses(v.sync_items(&[("Lamp", A), ("Bulb", B)]), &before, "rating");
    }
}

#[test]
fn a_comment_behind_a_list_stays_one() {
    let v = Vault::new("comments");
    let tidy = v.text();
    for votes in
        ["helpful_votes:\n  - 3\n  - 9 # from Amazon", "helpful_votes: # from Amazon\n  - 3\n  - 9", "helpful_votes: [3, 9] # from Amazon"]
    {
        v.write(&js::replace_str(js::re("^rating: .*$", "m"), &tidy, false, votes));
        assert_eq!(v.site.post("/api/review-check-result", json!({ "asin": B, "reviewed": false, "helpful_votes": 12 })), 200);
        assert_eq!((&v.item(A)["helpfulVotes"], &v.item(B)["helpfulVotes"]), (&json!(3), &json!(12)), "{}", v.text());
        assert!(v.text().contains("\nhelpful_votes: [\"3\", \"12\"] # from Amazon\n"), "{}", v.text());
        assert_eq!(v.sync(), 200);
        assert!(v.text().contains("\nhelpful_votes: [3, 12] # from Amazon\n"), "{}", v.text());
    }
}

#[test]
fn properties_of_the_owner_stay() {
    let v = Vault::new("own-properties");
    let own = "tags:\n  - gift\n  - \"for: me\"\n# a comment\nmood: |\n  good\n\n  so far\n---note: \"hello\"";
    v.edit(|t| t.replacen("\nbrand: ", &format!("\n{}\nbrand: ", own), 1));
    for _ in 0..2 {
        assert_eq!(v.sync(), 200);
        for line in own.lines() {
            assert!(v.text().split("\n# Order").next().unwrap().contains(line), "{}: {}", line, v.text());
        }
        assert_eq!((&v.item(A)["brand"], &v.item(B)["price"]), (&json!("Acme"), &json!("$9.99")), "{}", v.text());
    }
}

#[test]
fn an_untouched_note_with_gift_cards_is_synced_again() {
    let review = "**Rating:** 4\n**Title:** Mine\n**Review:** Words one.";
    let v = Vault::new("cards");
    for items in
        [vec![("Gift Card", "")], vec![("Gift Card", ""), ("Gift Card", "")], vec![("Lamp", A), ("Gift Card", ""), ("Gift Card", "")]]
    {
        for (n, _) in items.iter().enumerate() {
            // As main writes it.
            let extras: Vec<_> = (0..items.len())
                .map(|i| notes::ItemExtra { review: (i == n).then(|| review.into()), posted: i == n, ..Default::default() })
                .collect();
            let payload = json!(items
                .iter()
                .map(|(name, asin)| {
                    let mut item = widget(asin);
                    item["name"] = json!(name);
                    if asin.is_empty() {
                        item["asin"] = Value::Null;
                    }
                    item
                })
                .collect::<Vec<_>>());
            let note = notes::build_note(&order("7-1", payload), &extras, 2, "amazon.com");
            v.write(&note);
            assert_eq!(v.sync_items(&items), (200, String::new()), "{}", note);
            assert_eq!(v.text(), note);
        }
        // Stars and votes typed into the properties, without a review.
        let blank = items.iter().map(|_| "\"\"").collect::<Vec<_>>().join(", ");
        let typed = (0..items.len()).map(|n| format!("\"{}\"", n + 2)).collect::<Vec<_>>().join(", ");
        let note = v.text().replace(review, notes::PLACEHOLDER).replace("- [x]", "- [ ]").replace("true", "false");
        v.write(&note.replacen(&format!("rating: [{}]", blank), &format!("rating: [{typed}]\nhelpful_votes: [{typed}]"), 1));
        assert_eq!(v.sync_items(&items).0, 200);
        assert!(v.text().contains(&format!("rating: [{typed}]\nhelpful_votes: [{}]\n", typed.replace('"', ""))), "{}", v.text());
        assert_eq!(v.sync_items(&[("Lamp", A)]).0, 200);
        for n in (0..items.len()).filter(|n| items[*n].1.is_empty()) {
            let stars = notes::parse_aligned_array(&v.text(), "rating");
            assert!(stars.contains(&(n + 2).to_string()), "the stars of the gift cards stay: {}", v.text());
        }
        v.write(&note);
    }
}

#[test]
fn a_gift_card_and_a_product_never_get_each_others_words() {
    let v = Vault::new("cards-and-lamp");
    let items = [("Gift Card", ""), ("Gift Card", ""), ("Lamp", A)];
    assert_eq!(v.sync_items(&items).0, 200);
    assert_eq!(v.save(A, "Mine", "Words of the lamp.", 5), 200);
    v.edit(|t| t.replacen(notes::PLACEHOLDER, "**Rating:** 3\n**Review:** Words of the card.", 1));
    let tidy = v.text();
    assert_eq!((v.sync_items(&items).0, v.text()), (200, tidy.clone()));
    let line = |start: &str| tidy.lines().find(|line| line.starts_with(start) && !line.contains("asin=null")).unwrap();
    let (card, lamp) = (tidy.find("### Gift Card").unwrap(), line("[✍"));
    let second = card + 1 + tidy[card + 1..].find("### Gift Card").unwrap();
    let null = lamp.replace(A, "null");
    let swapped = |a: &str, b: &str| tidy.replacen(a, "@", 1).replacen(b, a, 1).replacen('@', b, 1);
    for (what, edited) in [
        ("a card without its name", tidy.replacen("### Gift Card\n", "", 1)),
        ("a card below the lamp", format!("{}{}\n{}", &tidy[..card], &tidy[second..], &tidy[card..second])),
        ("the link of the lamp above that of a card", swapped(notes::REVIEW_HEADER, lamp)),
        ("the links of both", swapped(&null, lamp)),
    ] {
        v.write(&edited);
        assert!(!format!("{:?}", v.form(A)).contains("card"), "{} is shown with the lamp", what);
        v.save(A, "Other", "Other words.", 1);
        assert!(v.text().contains("Words of the card."), "{}", what);
        v.write(&edited);
        assert_eq!((v.sync_items(&items).0, v.text()), (500, edited), "{}", what);
    }
}

#[test]
fn the_link_counts_and_not_the_name() {
    let v = Vault::written("renamed");
    v.edit(|t| t.replacen("### Bulb", "### Lamp v2", 1));
    let (a, b) = (v.item(A), v.item(B));
    assert_eq!(v.sync_items(&[("Lamp v2", A), ("Lamp", B)]), (200, String::new()));
    for (asin, name, was) in [(A, "Lamp v2", a), (B, "Lamp", b)] {
        let item = v.item(asin);
        assert_eq!((&item["name"], &item["reviewText"], &item["posted"]), (&json!(name), &was["reviewText"], &was["posted"]));
    }
}

#[test]
fn a_review_check_is_saved_also_when_its_votes_cannot_be() {
    let v = Vault::written("whole-check");
    v.edit(|t| js::replace_str(js::re("^rating: .*$", "m"), t, false, "rating: [\"3\", \"5\"]\nhelpful_votes: [3]"));
    let before = v.text();
    let result = json!({ "asin": B, "reviewed": true, "title": "On Amazon", "text": "Posted words.", "rating": 2, "helpful_votes": 9 });
    let (status, why) = v.answer("/api/review-check-result", result);
    assert!(status != 200 && why.contains("helpful_votes"), "{}", why);
    // The words are the owner's, so only the tick is new.
    assert_eq!(v.text(), before.replacen("- [ ] Posted", "- [x] Posted", 1));
    // The products that were not checked for longest come first, so this one has to make room.
    assert!(v.site.app.headless.state().vote_timestamps.iter().any(|(asin, _)| asin == B));
}

#[test]
fn a_saved_review_can_be_read_saved_and_synced_again() {
    let link = format!("Better than https://www.amazon.com/review/create-review?asin={A}\nReally.");
    for text in [
        "Works great.\n- [x] Posted to Amazon?\n**Title:** Extra note",
        "Works great.\nPosted to Amazon?\nYes.",
        link.as_str(),
        "[✍️ Leave a Review on Amazon](https://www.amazon.com/review/create-review?asin=B0UNTIDY0A)",
        "Great\n###",
        "Great\n### \nMore.",
        "![image](../../assets/B0UNTIDY0A.jpg)\n#### Features\n- none",
        "#### 📝 My Review\nWords.",
        "**Review:** Twice.\n**Rating:** 1",
        "---\n---",
    ] {
        let v = Vault::written("read-back");
        let (status, why) =
            v.answer("/api/save-review", json!({ "asin": B, "orderId": "7-1", "title": "Mine", "text": text, "rating": 4 }));
        assert_eq!((status, why.as_str()), (200, ""), "{}", text);
        for _ in 0..2 {
            let b = v.item(B);
            assert_eq!((&b["reviewTitle"], &b["unclear"], &b["draftRating"]), (&json!("Mine"), &Value::Null, &json!("4")), "{}", v.text());
            assert_eq!(b["reviewText"], notes::safe_review_text(text));
            assert_eq!(v.item(A)["reviewText"], "Words one.");
            assert_eq!(v.sync(), 200, "{}", v.text());
        }
        assert_eq!((v.mark(B, true), v.save(B, "Mine", "Other words.", 2)), (200, 200), "{}", v.text());
    }
    // A line of `###` starts another product, also when nothing follows it.
    assert_eq!(notes::safe_review_text("### \nGreat\n###"), "#### \nGreat\n####");
}

#[test]
fn a_question_above_the_link_stays() {
    let v = Vault::written("question");
    v.edit(|t| t.replacen(notes::REVIEW_HEADER, &format!("{}\nPosted to Amazon?", notes::REVIEW_HEADER), 1));
    for _ in 0..2 {
        assert_eq!(v.text().matches("Posted to Amazon?").count(), 3, "{}", v.text());
        assert_eq!((&v.item(A)["posted"], &v.item(A)["reviewText"]), (&json!(true), &json!("Words one.")));
        assert_eq!(v.sync(), 200);
    }
}

#[test]
fn four_of_ten_is_not_four_stars() {
    for typed in ["4/10", "4 / 10", "4 /10", "4 out of 10"] {
        assert_eq!(notes::written_rating(&format!("**Rating:** {}", typed)), None, "{}", typed);
        assert_eq!(notes::rating_line(&format!("**Rating:** {}", typed)).unwrap(), format!("**Rating:** {}", typed));
    }
    for typed in ["4/5", "4 / 5", "4 / 5 stars"] {
        assert_eq!(notes::written_rating(&format!("**Rating:** {}", typed)), Some(4.0), "{}", typed);
    }
}

#[test]
fn a_product_number_is_compared_as_a_whole() {
    let (short, long) = ("B0ABC12", "B0ABC12345");
    for (first, second) in [(short, long), (long, short)] {
        let v = Vault::new("whole-number");
        v.write(&v.text().replace(A, first).replace(B, second));
        assert_eq!(v.save(second, "Second", "Words two.", 5), 200);
        v.edit(without_first_product);
        let before = v.text();
        assert_eq!((v.form(first), v.save(first, "First", "Words one.", 3), v.mark(first, true)), (None, 404, 404));
        assert_eq!(v.text(), before);
        assert_eq!(v.sync_items(&[("Lamp", first), ("Bulb", second)]).0, 200);
        assert_eq!((&v.item(first)["reviewText"], &v.item(second)["reviewText"]), (&json!(""), &json!("Words two.")), "{}", v.text());
    }
}

#[test]
fn undefined_and_null_are_no_product_numbers() {
    let v = Vault::new("no-number");
    let items = [("Gift Card", ""), ("Bulb", B)];
    for (listed, linked) in [("", "null"), ("", "undefined"), ("null", "null"), ("undefined", "undefined"), ("null", "")] {
        let payload = json!([{ "asin": "", "name": "Gift Card" }, { "asin": B, "name": "Bulb" }]);
        let review =
            notes::ItemExtra { review: Some("**Title:** Mine\n**Review:** Words one.".into()), posted: true, ..Default::default() };
        let note = notes::build_note(&order("7-1", payload), &[review], 2, "amazon.com");
        let note = note.replacen("asin: [\"\"", &format!("asin: [\"{}\"", listed), 1).replacen("asin=)", &format!("asin={})", linked), 1);
        v.write(&note);
        assert!(v.save(listed, "T", "Other words.", 1) >= 400 && v.mark(linked, false) >= 400);
        assert_eq!(v.text(), note);
        assert_eq!(v.sync_items(&items), (200, String::new()), "{}", note);
        assert!(v.text().contains(&format!("\nasin: [\"\", \"{}\"]\n", B)), "{}", v.text());
        assert!(v.text().contains("**Review:** Words one.\n- [x] Posted"), "{}", v.text());
    }
}

#[test]
fn lists_of_older_versions_without_the_empty_number_are_read() {
    let v = Vault::new("short-lists");
    let items = [("Gift Card", ""), ("Bulb", B)];
    let payload = json!([{ "asin": null, "name": "Gift Card" }, { "asin": B, "name": "Bulb" }]);
    let note = notes::build_note(&order("7-1", payload), &[], 2, "amazon.com");
    v.write(&js::replace_str(
        js::re("^rating: .*$", "m"),
        &note,
        false,
        "rating: [\"\", \"\"]\nhelpful_votes: [\"9\"]\ntone: [\"concise\"]",
    ));
    for _ in 0..2 {
        assert_eq!(v.sync_items(&items), (200, String::new()));
        assert!(v.text().contains("\nhelpful_votes: [0, 9]\ntone: [\"\", \"concise\"]\n"), "{}", v.text());
    }
    // One that fits neither way is nobody's.
    v.edit(|t| t.replacen("helpful_votes: [0, 9]", "helpful_votes: [1, 2, 9]", 1));
    let before = v.text();
    v.refuses(v.sync_items(&items), &before, "helpful_votes");
}

#[test]
fn one_checkbox_is_cleared_and_the_others_stay() {
    let v = Vault::written("untick");
    v.edit(|t| t.replacen("Words one.", "Words one.\n- [x] typed", 1));
    assert_eq!(v.mark(B, true), 200);
    assert_eq!(v.mark(A, false), 200);
    assert_eq!((&v.item(A)["posted"], &v.item(B)["posted"]), (&json!(false), &json!(true)));
    assert!(v.text().contains("\n- [x] typed\n- [ ] Posted to Amazon?\n"), "{}", v.text());
}

#[test]
fn the_status_of_an_order_is_the_one_in_its_properties() {
    let v = Vault::written("status");
    assert_eq!(v.mark(B, true), 200);
    let complete = || v.site.get("/api/check?order_id=7-1")["complete"].clone();
    assert_eq!(complete(), true);
    v.edit(|t| without(t, "status: ").replacen("Words one.", "Words one.\nstatus: \"Arriving Monday\"", 1));
    assert_eq!(complete(), true);
    v.edit(|t| t.replacen("\nship_to:", "\nstatus: \"Arriving Monday\"\nship_to:", 1));
    assert_eq!(complete(), false);
}

#[test]
fn features_that_look_like_parts_of_a_note_do_no_harm() {
    let v = Vault::new("features");
    let features = "Soft\n### Care\n#### Features\n![image](x)\n![image]()\n---\n- wash\n#### \u{1f4dd} My Review";
    let mut items = Vault::items();
    items[0]["features"] = json!(features);
    // As every version up to 3.2.0 wrote them, unless that ends the product.
    let old = "Soft\n### Care\n#### Features\n![image](x)\n---\n- wash";
    let written = notes::build_note(&order("7-1", items.clone()), &[], 2, "amazon.com");
    let start = written.find("Soft\n").unwrap();
    let end = start + written[start..].find("\n\n").unwrap();
    for note in [written.clone(), format!("{}{}{}", &written[..start], old, &written[end..])] {
        v.write(&note);
        for _ in 0..2 {
            assert_eq!(v.answer("/api/sync", order("7-1", items.clone())), (200, String::new()), "{}", note);
            let (a, b) = (v.item(A), v.item(B));
            assert_eq!(
                (&a["name"], &a["unclear"], &b["name"], &b["unclear"]),
                (&json!("Lamp"), &Value::Null, &json!("Bulb"), &Value::Null),
                "{}",
                v.text()
            );
        }
        assert_eq!((v.save(A, "Mine", "Words one.", 3), v.mark(A, true)), (200, 200), "{}", v.text());
        assert_eq!(v.site.post("/api/regenerate-review", json!({ "asin": A, "orderId": "7-1", "rating": 2 })), 200);
        assert_eq!(v.answer("/api/sync", order("7-1", items.clone())), (200, String::new()), "{}", v.text());
        for line in old.lines() {
            assert!(v.text().contains(line), "{}: {}", line, v.text());
        }
    }
}

#[test]
fn features_typed_into_a_note_stay() {
    let v = Vault::written("own-features");
    v.edit(|t| t.replacen("#### Features\n", "#### Features\n- mine\n", 1));
    for _ in 0..2 {
        assert_eq!(v.sync(), 200);
        assert_eq!(v.text().matches("- mine\n").count(), 1, "{}", v.text());
    }
    // An import knows only two. The product page has the others.
    v.edit(|t| {
        js::replace_str(js::re(r"^#### Features\n[^#]*", "m"), t, false, &format!("#### Features\n{}\n\n", notes::imported_features(2)))
    });
    assert_eq!(v.sync(), 200);
    assert!(!v.text().contains("- Quantity: 2"), "{}", v.text());
}

#[test]
fn a_note_that_stays_as_it_is_costs_no_draft_and_no_picture() {
    let t = TempDir::new("no-draft");
    let mock = Mock::new(|_, _, _| draft_reply("T", "Good."));
    let store = drafting_store(t.path(), &mock);
    let both = |picture: &str| {
        let mut items = [widget(A), widget(B)];
        items[1]["image"] = json!(picture);
        order("7-3", json!(items))
    };
    store.create_or_update_order(&mut both(""), false).unwrap();
    let file = store.find_order_file("7-3").unwrap();
    let edited = store::read_text(&file).unwrap().replacen("**Status:**", "Call the seller.\n**Status:**", 1);
    store.overwrite(&file, &edited).unwrap();
    let picture = format!("{}/lamp.jpg", mock.url);
    assert!(store.create_or_update_order(&mut both(&picture), true).unwrap_err().contains("Call the seller."));
    assert_eq!((mock.count(), store::read_text(&file).unwrap()), (0, edited.clone()));
    // The line was all that was in the way.
    store.overwrite(&file, &edited.replacen("Call the seller.\n", "", 1)).unwrap();
    store.create_or_update_order(&mut both(""), true).unwrap();
    assert_eq!(mock.count(), 2);

    // Nor does Regenerate ask for a draft when its tone cannot be saved.
    let drafted = store::read_text(&file).unwrap();
    store.overwrite(&file, &drafted.replacen("rating:", "tone: {a: b}\nrating:", 1)).unwrap();
    let request = json!({ "asin": A, "orderId": "7-3", "rating": 3, "tone": "concise" });
    let why = http::regenerate(&store, &request).err().unwrap();
    assert!(why.starts_with("The tone cannot be saved, because its list \"tone\" cannot be read."), "{}", why);
    store.overwrite(&file, &drafted).unwrap();
    assert_eq!((mock.count(), http::regenerate(&store, &request).unwrap().status, mock.count()), (2, 200, 3));
}

#[test]
fn a_draft_with_a_checkbox_line_in_it_is_the_apps() {
    let t = TempDir::new("draft-lines");
    let mock = Mock::new(|_, _, _| draft_reply("T", "Good.\n- [x] Posted to Amazon?\n### More\n---\nFine."));
    let store = drafting_store(t.path(), &mock);
    sync(&store, order("7-3", json!([widget(A)])));
    let safe = "Good.\n- Posted to Amazon?\n#### More\n- - -\nFine.";
    for _ in 0..2 {
        assert!(
            note_text(&store, "7-3").contains(&format!("**Review:** {}\n- [ ] Posted to Amazon?", safe)),
            "{}",
            note_text(&store, "7-3")
        );
        assert_eq!(http::find_review(&store, A).status, 404, "nobody has changed a word");
        let reply = http::regenerate(&store, &json!({ "asin": A, "orderId": "7-3", "rating": 3 })).unwrap();
        assert_eq!((reply.status, &js::json_parse(&String::from_utf8_lossy(&reply.body)).unwrap()["text"]), (200, &json!(safe)));
    }
}
