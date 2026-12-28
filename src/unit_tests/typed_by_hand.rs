//! People write the same thing in more ways than the app does: stars below their words, another
//! sign in a checkbox, a picture as their editor puts it in. Whoever reads a note, writes it or
//! checks it before a write has to take all of these for the same.

use super::untidy_notes::{Vault, A, B};
use super::*;

const LAMP: (&str, &str) = ("Lamp", A);
const BULB: (&str, &str) = ("Bulb", B);

/// An empty review of the first product becomes this.
fn with_review(tag: &str, review: &str) -> Vault {
    let v = Vault::new(tag);
    v.edit(|t| t.replacen(notes::PLACEHOLDER, review, 1));
    v
}

fn found_on_amazon(asin: &str, stars: Value) -> Value {
    json!({ "asin": asin, "reviewed": true, "title": "On Amazon", "text": "Another text.", "rating": stars })
}

/// Sync twice. The second time nothing changes.
fn syncs(v: &Vault, items: &[(&str, &str)]) {
    assert_eq!(v.sync_items(items), (200, String::new()), "{}", v.text());
    let once = v.text();
    assert_eq!((v.sync_items(items).0, v.text()), (200, once));
}

#[test]
fn stars_below_the_words_are_the_stars() {
    for (review, words) in [
        ("**Review:** My own words.\n**Rating:** 2", "My own words."),
        ("**Rating:** \n**Title:** Mine\n**Review:** My own words.\n\n**Rating:** 2", "My own words."),
        ("**Rating:** \n**Review:** My own words.\n**Rating:** 2\nAnd more.", "My own words.\nAnd more."),
        ("My own words.\n**Rating:** 2/5\n**Review:** And more.", "And more."),
    ] {
        let shown = |v: &Vault| (v.item(A)["draftRating"].clone(), v.item(A)["reviewText"].clone());
        let two = |words: &str| (json!("2"), json!(words));
        let v = with_review("stars-below", review);
        assert_eq!(shown(&v), two(words), "{}", review);
        syncs(&v, &[LAMP, BULB]);
        assert_eq!(shown(&v), two(words), "{}", v.text());
        // The review check leaves them alone, and there is only one rating.
        assert_eq!(v.answer("/api/review-check-result", found_on_amazon(A, json!(5))), (200, String::new()));
        assert_eq!((shown(&v), v.text().matches("**Rating:** 2").count()), (two(words), 1), "{}", v.text());
        // Other words without stars keep them, and other stars replace them.
        let request = |text: &str| json!({ "asin": A, "orderId": "7-1", "title": "New", "text": text });
        assert_eq!(v.answer("/api/save-review", request("New words.")).0, 200);
        assert_eq!(shown(&v), two("New words."), "{}", v.text());
        assert_eq!((v.save(A, "New", "New words.", 4), shown(&v)), (200, (json!("4"), json!("New words."))));
        assert!(!v.text().contains("**Rating:** 2"), "{}", v.text());
    }
    // With stars above them, a line below is one of the words. Without any, it would become the stars.
    let v = Vault::new("stars-typed");
    let typed = "My words.\n**Rating:** 2";
    let before = v.text();
    v.refuses(v.answer("/api/save-review", json!({ "asin": A, "orderId": "7-1", "title": "T", "text": typed })), &before, "**Rating:** 2");
    assert_eq!(v.save(A, "T", typed, 4), 200);
    syncs(&v, &[LAMP, BULB]);
    assert_eq!((&v.item(A)["draftRating"], &v.item(A)["reviewText"]), (&json!("4"), &json!(typed)), "{}", v.text());
}

#[test]
fn a_title_below_the_words_is_not_one_of_them() {
    let v = with_review("title-below", "**Rating:** 3\n**Review:** My own words.\n**Title:** Mine");
    assert_eq!((&v.item(A)["reviewTitle"], &v.item(A)["reviewText"]), (&json!("Mine"), &json!("My own words.")));
    syncs(&v, &[LAMP, BULB]);
    assert_eq!(v.save(A, "Mine", "My own words.", 3), 200);
    assert_eq!(v.text().matches("**Title:** Mine").count(), 1, "{}", v.text());
}

#[test]
fn words_behind_the_prompt_stay() {
    let prompt = notes::PLACEHOLDER.lines().next().unwrap();
    let labels = "**Rating:** \n**Review:** ";
    for (review, words) in [
        (format!("{} Great cable\n{}", prompt, labels), "Great cable"),
        (format!("{}Great cable\n{}", prompt, labels), "Great cable"),
        (format!("{} \u{1f600}\n{}", prompt, labels), "\u{1f600}"),
        (format!("{} Great cable", prompt), "Great cable"),
        (format!("{} Great cable\n**Rating:** 4\n**Title:** Mine\n**Review:** My own words.", prompt), "My own words."),
        (format!("{}\n**Rating:** 4\n**Review:** My own words.\n{} Great cable", prompt, prompt), "My own words.\nGreat cable"),
        (format!("{}**Rating:** 4\n**Review:** My own words.", prompt), "My own words."),
    ] {
        let v = with_review("prompt", &review);
        syncs(&v, &[LAMP, BULB]);
        let section = v.text().split("### Bulb").next().unwrap().to_string();
        assert_eq!(v.item(A)["reviewText"], words, "{}", section);
        assert!(!section.contains("Write your review") && section.contains("Great cable") == review.contains("Great cable"), "{}", section);
        // No other way to write to the note drops them either.
        let v = with_review("prompt-check", &review);
        assert_eq!(v.answer("/api/review-check-result", found_on_amazon(A, Value::Null)), (200, String::new()));
        assert!(words.lines().all(|line| v.text().contains(line)), "{}", v.text());
    }
}

#[test]
fn the_same_words_elsewhere_are_somebodys_own() {
    // Amazon has these words for one product. The owner typed them for another one, and in another order.
    let v = Vault::new("same-words");
    let result = json!({ "asin": B, "reviewed": true, "title": "Good", "text": "Works as expected." });
    assert_eq!(v.answer("/api/review-check-result", result.clone()), (200, String::new()));
    let mine = json!({ "asin": A, "orderId": "7-1", "title": "Good", "text": "Works as expected." });
    assert_eq!(v.answer("/api/save-review", mine), (200, String::new()));
    assert_eq!(v.answer("/api/review-check-result", found_on_amazon(A, Value::Null)), (200, String::new()));
    assert_eq!((&v.item(A)["reviewText"], &v.item(A)["posted"]), (&json!("Works as expected."), &json!(true)), "{}", v.text());
    assert_eq!(v.site.post("/api/sync", order("7-2", json!([widget(B)]))), 200);
    let mine = json!({ "asin": B, "orderId": "7-2", "title": "Good", "text": "Works as expected." });
    assert_eq!(v.answer("/api/save-review", mine), (200, String::new()));
    let mut item = widget(B);
    for (name, value) in [("is_reviewed", json!(true)), ("review_title", json!("On Amazon")), ("review_text", json!("Another text."))] {
        item[name] = value;
    }
    assert_eq!(v.site.post("/api/sync", order("7-2", json!([item]))), 200);
    assert!(note_text(v.store(), "7-2").contains("Works as expected."), "{}", note_text(v.store(), "7-2"));
    // Where they did come from Amazon, a newer text takes their place, also when the note has moved.
    let (file, away) = (v.store().find_order_file("7-1").unwrap(), v.store().notes_path.join("Orders/Order-7-1.md"));
    std::fs::rename(&file, &away).unwrap();
    // Of two notes with the product, the one that was written last is taken.
    std::fs::remove_file(v.store().find_order_file("7-2").unwrap()).unwrap();
    assert_eq!(v.answer("/api/review-check-result", found_on_amazon(B, Value::Null)), (200, String::new()));
    assert_eq!(v.item(B)["reviewText"], "Another text.", "{}", v.text());
}

#[test]
fn an_edited_title_makes_a_review_the_owners() {
    for by_check in [false, true] {
        let v = Vault::new("title-only");
        assert_eq!(v.answer("/api/review-check-result", found_on_amazon(A, Value::Null)), (200, String::new()));
        v.edit(|t| t.replacen("**Title:** On Amazon", "**Title:** Mine", 1));
        let newer = json!({ "asin": A, "reviewed": true, "title": "Newer", "text": "Newer text." });
        if by_check {
            assert_eq!(v.answer("/api/review-check-result", newer), (200, String::new()));
        } else {
            let mut items = Vault::items();
            for (name, value) in [("is_reviewed", json!(true)), ("review_title", json!("Newer")), ("review_text", json!("Newer text."))] {
                items[0][name] = value;
            }
            assert_eq!(v.answer("/api/sync", order("7-1", items)), (200, String::new()));
        }
        assert_eq!((&v.item(A)["reviewTitle"], &v.item(A)["reviewText"]), (&json!("Mine"), &json!("Another text.")), "{}", v.text());
    }
}

#[test]
fn without_the_record_a_review_from_amazon_is_the_owners() {
    // Also when nothing says that there ever was one.
    for gemini in [false, true] {
        let v = Vault::new("record-gone");
        assert_eq!(v.answer("/api/review-check-result", found_on_amazon(A, Value::Null)), (200, String::new()));
        std::fs::remove_file(v.store().notes_path.join(".generated-drafts.json")).unwrap();
        if gemini {
            std::fs::write(v.store().notes_path.join(".gemini-usage.json"), "{\"day\":\"2026-01-01\",\"used\":1}\n").unwrap();
        }
        let newer = json!({ "asin": A, "reviewed": true, "title": "Newer", "text": "Newer text." });
        assert_eq!(v.answer("/api/review-check-result", newer), (200, String::new()));
        assert_eq!(v.item(A)["reviewText"], "Another text.", "{}", v.text());
    }
}

#[test]
fn a_long_name_of_3_2_0_never_stops_a_sync() {
    let long = "### Lamp\n  with clamp";
    for (name, below) in [
        ("Lamp with clamp", ""),
        ("LED lamp", "\n  with clamp"),
        // Nobody can tell a line that somebody typed there from the rest of a name.
        ("Lamp", "\n  with clamp"),
    ] {
        // Nobody touched the note, and it is the first sync of this version.
        let v = Vault::new("long-name");
        v.edit(|t| t.replacen("### Lamp", long, 1));
        syncs(&v, &[(name, A), BULB]);
        assert!(v.text().contains(&format!("\n### {}{}\n\n![image](", name, below)), "{}", v.text());
    }
    // The order can lose the product as well, also one that has nothing but its name.
    for features in ["- feature\n", "null\n", "\n"] {
        let v = Vault::new("long-name-gone");
        v.edit(|t| t.replacen("### Lamp", long, 1).replacen("- feature\n", features, 1));
        syncs(&v, &[BULB]);
        assert!(v.text().contains(&format!("\n{}\n\n![image](", long)), "{}", v.text());
    }
    // What somebody typed there stays as it is, whatever happens to the name.
    let v = Vault::new("below-name");
    v.edit(|t| t.replacen("### Lamp\n", "### Lamp\nFor the desk.\n\n- a gift\n", 1));
    for name in ["Lamp", "LED lamp"] {
        syncs(&v, &[(name, A), BULB]);
        assert!(v.text().contains(&format!("\n### {}\nFor the desk.\n\n- a gift\n\n![image](", name)), "{}", v.text());
        assert_eq!(v.item(A)["name"], name);
    }
}

#[test]
fn another_sign_in_a_checkbox_stays() {
    for sign in ["-", "/", ">", "?"] {
        let v = Vault::new("sign");
        let line = format!("- [{}] Posted to Amazon?", sign);
        v.edit(|t| t.replacen("- [ ] Posted to Amazon?", &line, 1));
        syncs(&v, &[LAMP, BULB]);
        assert_eq!((v.save(A, "Mine", "My words.", 3), v.text().matches(&line).count()), (200, 1), "{}", v.text());
        // It says something else than posted. That goes in its place.
        assert_eq!(v.item(A)["posted"], json!(false));
        assert_eq!((v.mark(A, true), v.text().contains(&line)), (200, false));
        assert_eq!(v.item(A)["posted"], json!(true), "{}", v.text());
    }
}

#[test]
fn a_picture_named_after_the_product_is_the_products() {
    for line in [
        "![image|200](../../assets/{}.png)",
        "![Cable](../../assets/{}.png)",
        "![](../../assets/{}.png \"Cable\")",
        "![image](<../../assets/{}.png>)",
        "![image]({}.png)",
        "![[{}.png]]",
        "![[Orders/assets/{}.png|200]]",
        "![image](../../pictures/{}.png)",
    ] {
        // Whether the order still has the product or not.
        for items in [&[LAMP, BULB][..], &[BULB]] {
            let v = with_review("picture", "**Title:** Mine\n**Review:** My words.");
            v.edit(|t| t.replacen("![image]()", &line.replace("{}", A), 1));
            assert_eq!(v.item(A)["reviewText"], "My words.");
            syncs(&v, items);
            assert_eq!((&v.item(A)["reviewText"], v.item(A).get("unclear")), (&json!("My words."), None), "{}", v.text());
            assert_eq!(v.text().matches(&format!("{}.png", A)).count(), (items.len() == 1) as usize, "{}", v.text());
            // One that somebody keeps in another folder is still found there.
            assert!(items.len() == 2 || !line.contains("pictures") || v.text().contains(&line.replace("{}", A)), "{}", v.text());
        }
    }
    // One of another product is not.
    let v = with_review("other-picture", "**Title:** Mine\n**Review:** My words.");
    v.edit(|t| t.replacen("![image]()", &format!("![[{}.png]]", B), 1));
    let before = v.text();
    v.refuses(v.sync_items(&[LAMP, BULB]), &before, "not clear which product");
}

#[test]
fn a_file_of_ones_own_in_the_place_of_the_picture_stays() {
    for line in [
        "![[{}.md]]",
        "![[{}.my-own-photo.jpg]]",
        "![My damage report]({}.cracked.jpg)",
        "![image](../../assets/{}.cracked.jpg)",
        "![receipt]({}.pdf)",
        "![[.png]]",
        "![]( .jpg)",
    ] {
        for asin in [A, ""] {
            let v = Vault::new("own-file");
            let items = [("Lamp", asin), BULB];
            assert_eq!(v.sync_items(&items).0, 200);
            let line = line.replace("{}", A);
            v.edit(|t| t.replacen("![image]()", &line, 1));
            let before = v.text();
            v.refuses(v.sync_items(&items), &before, &line.replace("../", ""));
            // Also when the order no longer has the product.
            v.sync_items(&[BULB]);
            assert!(v.text().contains(&line), "{}", v.text());
        }
    }
    // What the app has written itself goes with the product: the types that the first versions took from
    // the address, and the picture of a gift card, which has no number to be named after.
    for (asin, line) in
        [(A, "![image](../../assets/{}.jfif)"), ("", "![image](../../assets/.png)"), ("", "![image](../../assets/null.jpg)")]
    {
        let v = Vault::new("app-file");
        let items = [("Lamp", asin), BULB];
        assert_eq!(v.sync_items(&items).0, 200);
        v.edit(|t| t.replacen("![image]()", &line.replace("{}", A), 1));
        syncs(&v, &items);
        assert!(v.text().contains("### Lamp\n\n![image]()\n"), "{}", v.text());
    }
}

/// Only at the start of its line, or behind another label, it is more than a word.
#[test]
fn a_label_within_a_sentence_is_one_of_its_words() {
    let sentence = "I give it a **Rating:** 2 because it broke.";
    for (review, title, words, stars) in [
        (format!("**Rating:** 4\n**Title:** Mine\n**Review:** {}", sentence), "Mine", sentence, "4"),
        (format!("**Rating:** \n**Title:** Mine\n**Review:** {}", sentence), "Mine", sentence, ""),
        (
            format!("**Rating:** \n**Title:** Mine\n**Review:** First.\n{}\nLast.", sentence),
            "Mine",
            &format!("First.\n{}\nLast.", sentence),
            "",
        ),
        (format!("{}\n**Rating:** \n**Review:** ", sentence), "", sentence, ""),
        ("**Rating:** \n**Review:** The **Title:** of it is wrong.".into(), "", "The **Title:** of it is wrong.", ""),
        ("My **Title:** says it.\n**Rating:** 3\n**Review:** ".into(), "", "My **Title:** says it.", "3"),
        ("My **Review:** of it.\n**Rating:** 3".into(), "", "My **Review:** of it.", "3"),
        // Behind another label, or its value, it is one.
        ("**Rating:** 4 **Title:** Mine **Review:** My words.".into(), "Mine", "My words.", "4"),
        ("**Title:** Mine **Review:** My words.\n**Rating:** 4".into(), "Mine", "My words.", "4"),
        ("- **Rating:** 4\n- **Title:** Mine\n- **Review:** My words.".into(), "Mine", "My words.", "4"),
        ("**Rating:** \n**Title:** Mine\n**Review:** **Rating:** 2\nMy words.".into(), "Mine", "My words.", "2"),
    ] {
        let v = with_review("sentence", &review);
        let shown = |v: &Vault| {
            let a = v.item(A);
            ["reviewTitle", "reviewText", "draftRating"].map(|name| a[name].as_str().unwrap().to_string())
        };
        // Words above an empty label go behind it.
        syncs(&v, &[LAMP, BULB]);
        assert_eq!(shown(&v), [title, words, stars], "{}", v.text());
        // What the dashboard shows can be saved as it is.
        let save = json!({ "asin": A, "orderId": "7-1", "title": title, "text": words });
        assert_eq!(v.answer("/api/save-review", save), (200, String::new()), "{}", v.text());
        assert_eq!(shown(&v), [title, words, stars], "{}", v.text());
        assert_eq!(v.text().matches("because it broke.").count(), words.matches("because it broke.").count(), "{}", v.text());
    }
    // It does not make the app add a line for the stars either.
    let v = with_review("sentence-alone", &format!("**Title:** Mine\n**Review:** {}", sentence));
    let save = json!({ "asin": A, "orderId": "7-1", "title": "Mine", "text": "Other words." });
    assert_eq!(v.answer("/api/save-review", save), (200, String::new()));
    assert!(v.text().contains(")\n\n**Title:** Mine\n**Review:** Other words.\n"), "{}", v.text());
}

#[test]
fn an_empty_label_is_not_a_review() {
    for (review, title, words) in [
        ("**Review:** \n**Title:** ", "", ""),
        ("**Title:** Mine\n**Review:** \n**Rating:** ", "Mine", ""),
        ("**Title:** Mine\n**Review:** My words.\n**Rating:** ", "Mine", "My words."),
        ("**Title:** Mine\n**Review:** \n**Rating:** \n\nMy words.", "Mine", "My words."),
    ] {
        let v = with_review("empty-label", review);
        for _ in 0..2 {
            assert_eq!((&v.item(A)["reviewTitle"], &v.item(A)["reviewText"]), (&json!(title), &json!(words)), "{}", v.text());
            let offered = v.form(A).map(|form| form["text"].clone());
            assert!(offered.is_none() || offered == Some(json!(words)) && !words.is_empty(), "{:?}", offered);
            assert_eq!(v.sync(), 200);
        }
    }
}

#[test]
fn a_rating_that_the_app_cannot_read_stays_as_it_was_typed() {
    for typed in ["8/10", "9/10", "10/10", "0", "6", "7 stars", "4"] {
        let line = format!("**Rating:** {}\n", typed);
        // An empty review, and one that came from Amazon before the stars were typed.
        for from_amazon in [false, true] {
            let v = Vault::new("odd-rating");
            if from_amazon {
                assert_eq!(v.answer("/api/review-check-result", found_on_amazon(A, Value::Null)), (200, String::new()));
                assert_eq!(v.mark(A, false), 200);
                v.edit(|t| t.replacen("**Title:** On Amazon", &format!("{}**Title:** On Amazon", line), 1));
            } else {
                v.edit(|t| t.replacen("**Rating:** \n", &line, 1));
            }
            let mut items = Vault::items();
            for (name, value) in [("is_reviewed", json!(true)), ("review_title", json!("Newer")), ("review_text", json!("Newer text."))] {
                items[0][name] = value;
            }
            for _ in 0..2 {
                assert_eq!(v.answer("/api/sync", order("7-1", items.clone())), (200, String::new()), "{}", v.text());
                assert_eq!((&v.item(A)["reviewText"], &v.item(A)["posted"]), (&json!("Newer text."), &json!(true)));
                assert_eq!(v.text().matches(&line).count(), 1, "{}", v.text());
            }
        }
    }
}

/// Such a line would be gone from the words, so the app names it.
#[test]
fn a_text_with_an_empty_label_is_not_saved() {
    let v = Vault::written("label-saved");
    for label in ["**Rating:**", "**Title:**", "**Review:**"] {
        let before = v.text();
        let save = json!({ "asin": A, "orderId": "7-1", "title": "Mine", "text": format!("First.\n{}\nLast.", label) });
        v.refuses(v.answer("/api/save-review", save), &before, &format!("a part of the note: \"{}\"", label));
    }
}

/// The draft goes below the line, and the app asks for it once.
#[test]
fn a_draft_leaves_a_rating_that_the_app_cannot_read() {
    let mock = Mock::new(|_, _, _| draft_reply("Drafted", "The words of the draft."));
    let t = TempDir::new("odd-draft");
    sync(&store_with(t.path(), json!({})), order("7-1", Vault::items()));
    let mut store = store_with(t.path(), json!({ "geminiApiKey": "fake-key" }));
    store.gemini_endpoint = endpoint(&mock.url);
    let file = store.find_order_file("7-1").unwrap();
    store.overwrite(&file, &note_text(&store, "7-1").replacen("**Rating:** \n", "**Rating:** 8/10\n", 1)).unwrap();
    for _ in 0..2 {
        sync(&store, order("7-1", Vault::items()));
        assert!(note_text(&store, "7-1").contains("**Rating:** 8/10\n**Title:** Drafted\n"), "{}", note_text(&store, "7-1"));
    }
    assert_eq!(mock.calls.lock().unwrap().len(), 2, "one for each product");
}

#[test]
fn features_that_read_like_a_link_or_a_checkbox_do_no_harm() {
    let features = [
        "- [ ] Posted to Amazon?".to_string(),
        "Posted to Amazon?".into(),
        "  * [x] Posted to Amazon? yes".into(),
        format!("https://www.amazon.com/review/create-review?asin={}", B),
        format!("- [write one](https://www.amazon.com/review/create-review?asin={})", A),
        "[\u{270d}\u{fe0f} Leave a Review on Amazon](https://www.amazon.com)".into(),
        "- Leave a Review on Amazon".into(),
        "Leave a Review on Amazon".into(),
    ];
    for text in features.iter().cloned().chain([features.join("\n")]) {
        let v = Vault::new("feature-lines");
        let mut items = Vault::items();
        items[0]["features"] = json!(format!("- soft\n{}\n- warm", text));
        // As the app writes it, and that is how 3.2.0 did.
        std::fs::remove_file(v.store().find_order_file("7-1").unwrap()).unwrap();
        for _ in 0..3 {
            assert_eq!(v.answer("/api/sync", order("7-1", items.clone())), (200, String::new()), "{}", text);
            assert!(v.text().contains(&format!("#### Features\n- soft\n{}\n- warm\n\n", text)), "{}", v.text());
            let (a, b) = (v.item(A), v.item(B));
            assert_eq!((a.get("unclear"), b.get("unclear"), &b["name"]), (None, None, &json!("Bulb")), "{}", v.text());
            assert_eq!((v.save(A, "Mine", "Words one.", 3), v.save(B, "Mine", "Words two.", 3)), (200, 200), "{}", v.text());
            assert_eq!((v.mark(A, true), v.mark(B, true)), (200, 200), "{}", v.text());
        }
        assert_eq!((&v.item(A)["reviewText"], &v.item(B)["reviewText"]), (&json!("Words one."), &json!("Words two.")));
        // Without the heading of the review nobody can tell what they are. No other words are shown.
        v.edit(|t| t.replacen(notes::REVIEW_HEADER, "", 1));
        for (asin, words) in [(A, "Words one."), (B, "Words two.")] {
            assert!(v.item(asin)["reviewText"] == words || v.item(asin)["unclear"] == json!(true), "{}", v.text());
        }
    }
}

#[test]
fn a_comment_behind_a_property_is_not_part_of_it() {
    let v = Vault::new("comment");
    v.edit(|t| {
        js::replace_str(js::re(r"^date: .*$", "m"), t, false, "date: \"August 6, 2026\" # summer sale")
            .replacen("status: \"Delivered\"", "status: Returned # sent back", 1)
            .replacen("ship_to: \"Tester\"", "ship_to: Tester: home", 1)
    });
    let shown = &v.site.get("/api/orders")["orders"][0];
    let of = |name: &str| shown[name].as_str().unwrap().to_string();
    assert_eq!((of("date"), of("status"), of("shipTo")), ("August 6, 2026".into(), "Returned".into(), "Tester: home".into()));
}

#[test]
fn a_draft_that_nobody_edited_is_no_sample_of_ones_own_voice() {
    let t = TempDir::new("voice");
    let (theirs, own) = ("The app wrote this sentence once. ".repeat(6), "I wrote this sentence all by myself. ".repeat(6));
    let key = notes::draft_key(&theirs).unwrap();
    std::fs::write(t.path().join(".generated-drafts.json"), format!("[\"{}\"]\n", key)).unwrap();
    let samples = |edited: bool| {
        let store = store_with(t.path(), json!({ "styleExemplars": true }));
        sync(&store, order("7-1", json!([widget(A), widget(B)])));
        let file = store.find_order_file("7-1").unwrap();
        let mut note = store::read_text(&file).unwrap();
        for (asin, text) in [(A, &theirs), (B, &own)] {
            let text = if edited { text.replacen("sentence", "line", 1) } else { text.clone() };
            note = notes::update_review_block(&note, asin, "Title", &text, None).unwrap();
            note = notes::set_checkbox(&note, asin, true).0;
        }
        store.overwrite(&file, &note).unwrap();
        store.style_exemplars_for().into_iter().map(|(_, text)| text).collect::<Vec<_>>()
    };
    assert_eq!(samples(false), [own.trim()]);
    assert_eq!(samples(true).len(), 2);
}

#[test]
fn a_line_outside_the_products_gets_advice_that_fits() {
    for (what, line) in [("heading", "# My order 7-1"), ("end", "Call the seller.")] {
        let v = Vault::written(what);
        v.edit(|t| if what == "end" { format!("{}{}\n", t, line) } else { t.replacen("# Order 7-1", line, 1) });
        let (status, why) = v.sync_items(&[LAMP, BULB]);
        assert!(status != 200 && why.contains(line), "{}", why);
        assert!(why.contains("Move it below the link of a product, or delete it") && !why.contains("heading"), "{}", why);
        // What it says works.
        v.edit(|t| t.replacen(line, if what == "end" { "" } else { "# Order 7-1" }, 1));
        syncs(&v, &[LAMP, BULB]);
    }
}

/// The new words of a review can be ones that also stand beside it, and the old ones too.
#[test]
fn a_line_that_stands_beside_the_same_words_is_not_taken_for_them() {
    let v = with_review("beside", "**Title:** Mine\n**Review:** Good cable.");
    v.edit(|t| t.replacen("- [ ] Posted to Amazon?\n", "- [ ] Posted to Amazon?\nGood cable.\n", 1));
    assert_eq!((v.save(A, "Mine", "Other words.", 3), &v.item(A)["reviewText"]), (200, &json!("Other words.")), "{}", v.text());
    assert_eq!(v.text().matches("Good cable.").count(), 1, "{}", v.text());
    assert_eq!((v.save(A, "Mine", "Good cable.", 3), v.text().matches("Good cable.").count()), (200, 2), "{}", v.text());
}

/// Links lead to notes that no list of the notes has, so nothing is written there.
#[test]
fn a_month_that_is_a_link_is_named() {
    for link in ["Orders/2026/08-August", "Orders/2026"] {
        let v = Vault::new("link");
        let (folder, elsewhere) = (v.store().notes_path.join(link), v.store().notes_path.join("elsewhere"));
        std::fs::rename(&folder, &elsewhere).unwrap();
        link_folder(&elsewhere, &folder);
        let files =
            || std::fs::read_dir(if link.ends_with("2026") { elsewhere.join("08-August") } else { elsewhere.clone() }).unwrap().count();
        assert_eq!((v.store().walk_orders().len(), files()), (0, 1));
        for id in ["7-1", "7-2"] {
            let (status, why) = v.answer("/api/sync", order(id, Vault::items()));
            assert!(status != 200 && why.contains(link), "{}", why);
        }
        assert_eq!((v.store().walk_orders().len(), files()), (0, 1));
        // An order of another month is synced.
        let mut other = order("7-3", Vault::items());
        other["date"] = json!("August 1, 2025");
        assert_eq!(v.answer("/api/sync", other), (200, String::new()));
        assert_eq!(v.store().walk_orders().len(), 1);
        remove_link(&folder);
    }
}

#[cfg(windows)]
pub(super) fn link_folder(to: &Path, at: &Path) {
    let path = |path: &Path| path.to_string_lossy().replace('/', "\\");
    let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J", &path(at), &path(to)]).output().unwrap();
    assert!(made.status.success(), "{:?}", made);
}
#[cfg(windows)]
pub(super) fn remove_link(at: &Path) {
    std::fs::remove_dir(at).unwrap();
}
#[cfg(not(windows))]
pub(super) fn link_folder(to: &Path, at: &Path) {
    std::os::unix::fs::symlink(to, at).unwrap();
}
#[cfg(not(windows))]
pub(super) fn remove_link(at: &Path) {
    std::fs::remove_file(at).unwrap();
}

/// The note goes to the folder of its month and back, when it cannot be written there.
#[cfg(windows)]
#[test]
fn a_note_that_cannot_be_written_stays_in_its_folder() {
    use std::os::windows::fs::OpenOptionsExt;
    let v = Vault::written("move-back");
    let (month, old) = (v.store().find_order_file("7-1").unwrap(), v.store().notes_path.join("Orders/Order-7-1.md"));
    std::fs::rename(&month, &old).unwrap();
    let before = v.text();
    // It may be moved, and not written to.
    let holder = std::fs::File::options().read(true).share_mode(5).open(&old).unwrap();
    let (status, _) = v.sync_items(&[LAMP, BULB]);
    assert_eq!((status, old.exists(), month.exists()), (500, true, false));
    assert_eq!((v.text(), v.store().walk_orders().len()), (before, 1));
    drop(holder);
    syncs(&v, &[LAMP, BULB]);
    assert_eq!((old.exists(), month.exists()), (false, true));
}

/// A note can move to a folder that has just been listed. Then no folder seems to have it.
#[test]
fn a_note_that_is_out_of_sight_for_a_moment_is_not_written_twice() {
    let t = TempDir::new("out-of-sight");
    let store = store_with(t.path(), json!({}));
    sync(&store, order("7-4", json!([widget(A)])));
    let file = store.find_order_file("7-4").unwrap();
    let own = notes::update_review_block(&store::read_text(&file).unwrap(), A, "Mine", "My own words.", None).unwrap();
    store.overwrite(&file, &own).unwrap();
    // It is away while the sync gets the picture, and back when the sync looks for it again.
    let (from, away) = (file.clone(), t.path().join("away.md"));
    let back = away.clone();
    let mock = Mock::new(move |n, _, _| {
        if n == 0 {
            std::fs::rename(&from, &back).unwrap();
        } else if !from.exists() {
            std::fs::rename(&back, &from).unwrap();
        }
        json_reply(404, json!({}))
    });
    let mut item = widget(A);
    item["image"] = json!(format!("{}/picture.jpg", mock.url));
    sync(&store, order("7-4", json!([item])));
    assert_eq!((store.walk_orders(), away.exists()), (vec![file], false));
    assert!(note_text(&store, "7-4").contains("My own words."));
}
