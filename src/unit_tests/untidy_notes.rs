//! Notes that somebody edited by hand: what the app reads in them, and what it leaves alone when
//! it cannot tell which product a review belongs to.

use super::*;

const A: &str = "B0UNTIDY0A";
const B: &str = "B0UNTIDY0B";

/// One order in a folder of its own, with the web server the dashboard and the extension use.
struct Vault {
    site: Site,
    _dir: TempDir,
}

impl Vault {
    fn new(tag: &str) -> Vault {
        let dir = TempDir::new(tag);
        let vault = Vault { site: Site::new(dir.path(), json!({})), _dir: dir };
        assert_eq!(vault.sync(), 200);
        vault
    }
    /// Two products with a review each, the first one posted.
    fn written(tag: &str) -> Vault {
        let vault = Vault::new(tag);
        for (asin, title, text, rating) in [(A, "First", "Words one.", 3), (B, "Second", "Words two.", 5)] {
            assert_eq!(vault.save(asin, title, text, rating), 200);
        }
        assert_eq!(vault.mark(A, true), 200);
        vault
    }
    fn store(&self) -> &Store {
        &self.site.app.store
    }
    fn items() -> Value {
        // Names without the product number, so that only the link has it.
        let (mut a, mut b) = (widget(A), widget(B));
        (a["name"], b["name"]) = (json!("Lamp"), json!("Bulb"));
        json!([a, b])
    }
    fn sync(&self) -> u16 {
        self.site.post("/api/sync", order("7-1", Vault::items()))
    }
    fn save(&self, asin: &str, title: &str, text: &str, rating: i64) -> u16 {
        self.site.post("/api/save-review", json!({ "asin": asin, "orderId": "7-1", "title": title, "text": text, "rating": rating }))
    }
    fn mark(&self, asin: &str, posted: bool) -> u16 {
        self.site.post("/api/mark-posted", json!({ "asin": asin, "orderId": "7-1", "posted": posted }))
    }
    fn text(&self) -> String {
        note_text(self.store(), "7-1")
    }
    fn write(&self, text: &str) {
        self.store().write_markdown_atomic(&self.store().find_order_file("7-1").unwrap(), text).unwrap();
    }
    /// Change the note as an editor would. The change must be one.
    fn edit(&self, change: impl Fn(&str) -> String) {
        let before = self.text();
        let after = change(&before);
        assert_ne!(before, after);
        self.write(&after);
    }
    /// What the dashboard shows of a product.
    fn item(&self, asin: &str) -> Value {
        let orders = self.site.get("/api/orders");
        let items = orders["orders"][0]["items"].as_array().unwrap().clone();
        items.into_iter().find(|i| i["asin"] == asin).unwrap_or(Value::Null)
    }
    /// What the review form on Amazon gets for a product.
    fn form(&self, asin: &str) -> Option<Value> {
        let reply = http::find_review(self.store(), asin);
        (reply.status == 200).then(|| js::json_parse(&String::from_utf8_lossy(&reply.body)).unwrap())
    }
}

/// Without the lines that match.
fn without(text: &str, line: &str) -> String {
    js::replace_str(js::re(&format!("^{}.*\n", line), "gm"), text, true, "")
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
    let before = v.text();
    assert_ne!(only_b(), 200);
    assert_eq!(v.text(), before);
    // Without a word or a tick of the owner's there is nothing to keep.
    assert_eq!(v.mark(A, false), 200);
    v.edit(|t| t.replace("**Rating:** 3\n**Title:** First\n**Review:** Words one.", notes::PLACEHOLDER));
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
        store.write_markdown_atomic(&file, &drafted.replace(draft, own)).unwrap();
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
    store.write_markdown_atomic(&file, &own).unwrap();
    assert_eq!(offered(&store, A)["text"], "Good:\n--- Fit ---\nToo wide for me.");
}

#[test]
fn a_review_posted_during_a_regenerate_stays() {
    let t = TempDir::new("posted");
    let bare = store_with(t.path(), json!({}));
    sync(&bare, order("7-3", json!([widget(A)])));
    let file = bare.find_order_file("7-3").unwrap();
    let own = notes::update_review_block(&store::read_text(&file).unwrap(), A, "Mine", "My own words.", Some(3.0)).unwrap();
    bare.write_markdown_atomic(&file, &own).unwrap();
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
    store.write_markdown_atomic(&file, &own).unwrap();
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

/// A line of a note, and what it is.
type Line = (String, String);

/// Two products with a review each. Every word of the owner says whose it is.
fn lines_of_a_note(words: &str) -> Vec<Line> {
    let mut note: Vec<Line> = Vec::new();
    let mut add = |what: &str, text: &str| note.extend(text.split('\n').map(|line| (what.to_string(), line.to_string())));
    add("", "---\ntype: order\norder_id: \"7-9\"\ndate: \"August 1, 2026\"\ntotal: \"$9.99\"\nstatus: \"Delivered\"\nship_to: \"Tester\"");
    add("", "brand: [\"Acme\", \"Acme\"]\nprice: [\"$9.99\", \"$9.99\"]");
    add("asin", &format!("asin: [\"{A}\", \"{B}\"]"));
    add("", &format!("url: [\"https://www.amazon.com/dp/{A}\", \"https://www.amazon.com/dp/{B}\"]\nreviewed: [true, false]"));
    add("rating", "rating: [\"2\", \"4\"]");
    add("votes", "helpful_votes: [3, 9]");
    add("", "---\n# Order 7-9\n\n**Order Date:** August 1, 2026\n**Total:** $9.99\n**Status:** Delivered\n**Ship To:** Tester\n\n---\n");
    add("items", "## 📦 Items\n");
    for (product, asin, name, stars) in [("a", A, "Lamp", "★★"), ("b", B, "Bulb", "4 out of 5")] {
        let mut add = |what: &str, text: &str| add(&format!("{} {}", product, what), text);
        add("name", &format!("### {}\n", name));
        add("picture", "![image]()\n");
        add("features", "#### Features");
        add("feature", "- feature\n");
        add("header", notes::REVIEW_HEADER);
        add("above", &format!("above-{product}\n"));
        add("link", &format!("[✍️ Leave a Review on Amazon](https://www.amazon.com/review/create-review?asin={})", asin));
        add("words", &format!("\n**Rating:** {}\n**Title:** title-{product}\n**Review:** {}", stars, words.replace('@', product)));
        add("box", &format!("- [{}] Posted to Amazon? remark-{product}", if product == "a" { "x" } else { " " }));
        add("below", &format!("\nbelow-{product}\n"));
        add("rule", "---\n");
    }
    note
}

/// Every way to damage a note that one line of it, one product or one stretch can suffer.
fn damages() -> Vec<String> {
    let mut all: Vec<String> =
        ["asin", "rating", "votes", "items", "properties", "first asin", "first rating", "swap"].map(String::from).into();
    for product in ["a", "b"] {
        for part in ["name", "picture", "features", "header", "link", "box", "brackets", "rule", "whole", "copy", "above"] {
            all.push(format!("{} {}", product, part));
        }
    }
    all.extend(["a box > b name", "a box > b features", "a link > b picture", "a rule > b header"].map(String::from));
    all
}

fn damaged(note: &[Line], damage: &str) -> Vec<Line> {
    let of = |product: &str| note.iter().filter(|(what, _)| what.starts_with(product)).cloned().collect::<Vec<_>>();
    let change = |what: &str, from: &str, to: &str| {
        note.iter().map(|(w, line)| (w.clone(), if w == what { line.replace(from, to) } else { line.clone() })).collect::<Vec<_>>()
    };
    let without = |gone: &dyn Fn(&str) -> bool| note.iter().filter(|(what, _)| !gone(what)).cloned().collect::<Vec<_>>();
    match damage.split_once(' ') {
        _ if damage == "first asin" => change("asin", &format!("\"{A}\", "), ""),
        _ if damage == "first rating" => change("rating", "\"2\", ", ""),
        _ if damage == "properties" => {
            let end = note.iter().rposition(|(_, line)| line.starts_with("# Order")).unwrap_or(0);
            note[end..].to_vec()
        }
        _ if damage.contains(" > ") => {
            let (from, to) = damage.split_once(" > ").unwrap();
            let at = |what: &str| note.iter().position(|(w, _)| w == what);
            match at(from).zip(at(to)).filter(|(from, to)| from < to) {
                Some((from, to)) => [&note[..from], &note[to + 1..]].concat(),
                None => note.to_vec(),
            }
        }
        _ if damage == "swap" => {
            let rest = without(&|what| what.starts_with("a ") || what.starts_with("b "));
            [rest, of("b "), of("a ")].concat()
        }
        Some((product, "whole")) => without(&|what| what.starts_with(&format!("{} ", product))),
        Some((product, "copy")) => [note.to_vec(), of(&format!("{} ", product))].concat(),
        Some((product, "brackets")) => {
            let ticked = if product == "a" { "- [x] " } else { "- [ ] " };
            note.iter()
                .map(|(what, line)| match (what.strip_prefix(product), line.strip_prefix(ticked)) {
                    // With its remark it would be a sentence, not a checkbox.
                    (Some(" box"), Some(_)) => (what.clone(), "Posted to Amazon?".to_string()),
                    _ => (what.clone(), line.clone()),
                })
                .collect()
        }
        _ => without(&|what| what == damage),
    }
}

/// The owner's words in a text or an answer, each once.
fn owned(text: &str) -> std::collections::BTreeSet<String> {
    let text = text.replace("\\r", "").replace("\\n", " ");
    js::find_all(js::re(r"[a-z]+-[ab]\b", "g"), &text).iter().map(|m| m.text(&text).to_string()).collect()
}

/// The two products as the dashboard shows them.
fn shown(text: &str) -> [Value; 2] {
    let items = notes::parse_note(text, "", 0.0, &|_| None).map(|p| p.order["items"].clone()).unwrap_or(json!([]));
    [A, B].map(|asin| items.as_array().unwrap().iter().find(|i| i["asin"] == asin).cloned().unwrap_or(Value::Null))
}

/// Read, save, mark and sync one damaged note. Gives the reason when the sync refused.
fn try_note(store: &Store, file: &Path, text: &str, words: &str) -> Option<String> {
    let before = shown(text);
    let mine = |product: usize, words: &std::collections::BTreeSet<String>| {
        let other = ["-b", "-a"][product];
        assert!(!words.iter().any(|w| w.ends_with(other)), "{:?} went to product {}", words, product);
    };
    for (product, item) in before.iter().enumerate() {
        mine(product, &owned(&item.to_string()));
    }

    // The form gets the whole review of its own product, or nothing.
    store.write_markdown_atomic(file, text).unwrap();
    for (product, asin) in [A, B].into_iter().enumerate() {
        let reply = http::find_review(store, asin);
        if reply.status == 200 {
            let form = owned(&String::from_utf8_lossy(&reply.body));
            mine(product, &form);
            assert!(form.is_superset(&owned(&words.replace('@', ["a", "b"][product]))), "the form gets only {:?}", form);
        }
    }

    // Marking and saving change their own product only.
    for (product, asin) in [A, B].into_iter().enumerate() {
        for posted in [true, false] {
            let (marked, changed) = notes::set_checkbox(text, asin, posted);
            let after = shown(&marked);
            assert_eq!(owned(&marked), owned(text), "marking {}", product);
            assert_eq!(after[1 - product], before[1 - product], "marking {}", product);
            if changed && before[product].is_object() {
                assert_eq!(after[product]["posted"], posted, "marking {}", product);
                assert_eq!(after[product]["reviewText"], before[product]["reviewText"], "marking {}", product);
            }
        }
        if let Some(saved) = notes::update_review_block(text, asin, "Saved", "Other words.", None) {
            let after = shown(&saved);
            assert_eq!(after[1 - product], before[1 - product], "saving {}", product);
            if before[product].is_object() {
                assert_eq!(after[product]["reviewText"], "Other words.", "saving {}", product);
                assert_eq!(after[product]["posted"], before[product]["posted"], "saving {}", product);
            }
            let gone: Vec<_> = owned(text).difference(&owned(&saved)).cloned().collect();
            assert!(gone.iter().all(|w| w.ends_with(["-a", "-b"][product])), "saving {} lost {:?}", product, gone);
        }
    }

    // A sync keeps every word, star, vote and tick with its product, or changes nothing.
    if let Err(why) = store.process_payload(&mut order("7-9", Vault::items())) {
        assert_eq!(store::read_text(file).unwrap(), text);
        return Some(why);
    }
    let new = store::read_text(file).unwrap();
    let lost: Vec<_> = owned(text).difference(&owned(&new)).cloned().collect();
    assert!(lost.is_empty(), "a sync lost {:?}\n=>\n{}", lost, new);
    let after = shown(&new);
    for (product, item) in after.iter().enumerate() {
        mine(product, &owned(&item.to_string()));
        let was = &before[product];
        if was.is_object() {
            for value in ["rating", "helpfulVotes", "posted", "draftRating", "reviewTitle"] {
                assert_eq!(item[value], was[value], "{} of product {}\n=>\n{}", value, product, new);
            }
            let kept = owned(was["reviewText"].as_str().unwrap());
            assert!(owned(item["reviewText"].as_str().unwrap()).is_superset(&kept), "product {}\n=>\n{}", product, new);
        }
    }
    let ticks = |text: &str| text.matches("- [x] Posted to Amazon?").count();
    assert!(ticks(&new) >= ticks(text).min(1), "a tick is gone\n=>\n{}", new);
    sync(store, order("7-9", Vault::items()));
    assert_eq!(store::read_text(file).unwrap(), new, "the next sync changes nothing");
    None
}

#[test]
fn nothing_is_lost_or_changes_hands_in_a_damaged_note() {
    let texts = [
        "one-@ two-@",
        "one-@\n---\ntwo-@",
        "one-@\n\n### Pros-@\n\n- [ ] two-@\n- [x] three-@\nPosted to Amazon? No, four-@.\n\n#### Features\nfive-@",
        "one-@\n![image](photo-@.jpg)\n\n---\n\n### two-@\nthree-@\n#### Features\nfour-@",
    ];
    let damages = damages();
    // Every damage alone and a share of the pairs. All pairs take a minute: AOS_SHOW=<folder>
    // tries them and writes there what was refused.
    let show = std::env::var_os("AOS_SHOW");
    let every = if show.is_some() { 1 } else { 9 };
    let try_all = &|n: usize, words: &str| {
        let t = TempDir::new(&format!("damaged{}", n));
        let store = store_with(t.path(), json!({}));
        sync(&store, order("7-9", Vault::items()));
        let file = store.find_order_file("7-9").unwrap();
        let whole = lines_of_a_note(words);
        let (mut tried, mut refused, mut failed) = (0, Vec::new(), Vec::new());
        for first in 0..damages.len() {
            for second in first..damages.len() {
                if first != second && !(first * 5 + second + n).is_multiple_of(every) {
                    continue;
                }
                let once = damaged(&whole, &damages[first]);
                let lines = if second == first { once } else { damaged(&once, &damages[second]) };
                let mut text = lines.iter().map(|(_, line)| line.as_str()).collect::<Vec<_>>().join("\n") + "\n";
                if (first + second) % 2 == 1 {
                    text = text.replace('\n', "\r\n");
                }
                let what = format!("text {}, without \"{}\" and \"{}\"", n, damages[first], damages[second]);
                tried += 1;
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| try_note(&store, &file, &text, words))) {
                    Ok(None) => {}
                    Ok(Some(why)) => refused.push(format!("{}: {}", what, why)),
                    Err(e) => failed.push(format!("{}: {}\n{}", what, e.downcast_ref::<String>().map_or("?", |s| s), text)),
                }
            }
        }
        (tried, refused, failed)
    };
    let (mut tried, mut refused, mut failed) = (0, Vec::new(), Vec::new());
    std::thread::scope(|s| {
        let all: Vec<_> = texts.iter().enumerate().map(|(n, words)| s.spawn(move || try_all(n, words))).collect();
        for part in all {
            let (t, r, f) = part.join().unwrap();
            tried += t;
            refused.extend(r);
            failed.extend(f);
        }
    });
    if let Some(dir) = show {
        std::fs::write(Path::new(&dir).join("refused.txt"), refused.join("\n")).unwrap();
        std::fs::write(Path::new(&dir).join("failed.txt"), failed.join("\n=====\n")).unwrap();
    }
    assert!(failed.is_empty(), "{} of {} notes, the first {}", failed.len(), tried, failed[0]);
    assert!(refused.len() * 2 < tried, "{} of {} notes were not synced:\n{}", refused.len(), tried, refused.join("\n"));
}
