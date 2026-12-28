//! What somebody typed into a note is either kept or named in a refusal, whichever way the app
//! writes to that note. And a note that nobody edited is never refused.

use super::untidy_notes::{Vault, A, B};
use super::*;

const LAMP: (&str, &str) = ("Lamp", A);
const BULB: (&str, &str) = ("Bulb", B);
const CARD: (&str, &str) = ("Gift Card", "");

/// An order as the extension sends it.
fn items(all: &[(&str, &str)]) -> Vec<Value> {
    let item = |(name, asin): &(&str, &str)| {
        let mut item = widget(asin);
        item["name"] = json!(name);
        item
    };
    all.iter().map(item).collect()
}

/// The first of these with the review that Amazon shows.
fn posted(all: &[(&str, &str)], title: &str, text: &str) -> Value {
    let mut all = items(all);
    for (name, value) in [("is_reviewed", json!(true)), ("review_title", json!(title)), ("review_text", json!(text))] {
        all[0][name] = value;
    }
    json!(all)
}

fn sync_answer(v: &Vault, items: Value) -> (u16, String) {
    v.answer("/api/sync", order("7-1", items))
}

/// All lines of `before` that are not among these are still there, as often as before.
fn keeps(before: &str, after: &str, but: &[&str]) {
    let mut left: Vec<&str> = after.lines().collect();
    for line in before.lines().filter(|line| !line.trim().is_empty() && !but.iter().any(|but| line.starts_with(but))) {
        let at = left.iter().position(|other| *other == line);
        left.remove(at.unwrap_or_else(|| panic!("{:?} is gone from\n{}\nto\n{}", line, before, after)));
    }
}

#[test]
fn without_a_record_a_review_is_the_owners() {
    let v = Vault::written("no-record");
    assert_eq!(v.mark(A, false), 200);
    v.edit(|t| t.replace("- feature\n", "\n"));
    // Gemini has been in use, and the record of its drafts is gone.
    std::fs::write(v.store().notes_path.join(".gemini-usage.json"), "{\"day\":\"2026-01-01\",\"used\":1}\n").unwrap();
    v.store().record_earlier_drafts();
    v.sync_items(&[BULB]);
    assert!(v.text().contains("Words one."), "{}", v.text());
    // Nor may a review from Amazon take its place.
    let (status, _) = sync_answer(&v, posted(&[LAMP, BULB], "On Amazon", "Another text."));
    assert!(v.text().contains("Words one."), "{} {}", status, v.text());
}

#[test]
fn a_posted_review_does_not_replace_words_of_ones_own() {
    let v = Vault::written("import-own");
    assert_eq!(v.mark(A, false), 200);
    let before = v.text();
    assert_eq!(sync_answer(&v, posted(&[LAMP, BULB], "On Amazon", "Another text.")), (200, String::new()));
    keeps(&before, &v.text(), &["- [ ] Posted", "reviewed: "]);
    assert_eq!((&v.item(A)["posted"], &v.item(A)["reviewText"]), (&json!(true), &json!("Words one.")));
    // The same for the review check, also with other stars than one's own.
    assert_eq!(v.mark(A, false), 200);
    let result = json!({ "asin": A, "reviewed": true, "title": "On Amazon", "text": "Another text.", "rating": 5, "helpful_votes": 7 });
    assert_eq!(v.answer("/api/review-check-result", result.clone()), (200, String::new()));
    keeps(&before, &v.text(), &["- [ ] Posted", "reviewed: "]);
    assert_eq!((&v.item(A)["posted"], &v.item(A)["helpfulVotes"]), (&json!(true), &json!(7)));
    // An empty one, a template and a review from Amazon that nobody has changed since make room.
    for (stars, words) in [
        ("", notes::PLACEHOLDER.to_string()),
        ("**Rating:** 5\n", notes::review_lines(notes::FALLBACK_REVIEWS[4].0, notes::FALLBACK_REVIEWS[4].1)),
    ] {
        let v = Vault::new("import-empty");
        v.write(&v.text().replacen(notes::PLACEHOLDER, &format!("{}{}", stars, words), 1));
        for text in ["Another text.", "Changed on Amazon."] {
            let mut result = result.clone();
            result["text"] = json!(text);
            assert_eq!(v.answer("/api/review-check-result", result), (200, String::new()));
            assert_eq!((&v.item(A)["reviewText"], &v.item(A)["draftRating"]), (&json!(text), &json!("5")), "{}", v.text());
        }
        assert_eq!(v.mark(A, false), 200);
        for text in ["Changed again.", "Changed once more."] {
            assert_eq!(sync_answer(&v, posted(&[LAMP, BULB], "On Amazon", text)).0, 200);
            assert_eq!(v.item(A)["reviewText"], text);
        }
        v.edit(|t| t.replacen("once more.", "by me.", 1));
        assert_eq!(v.mark(A, false), 200);
        assert_eq!(sync_answer(&v, posted(&[LAMP, BULB], "On Amazon", "Again.")).0, 200);
        assert_eq!(v.item(A)["reviewText"], "Changed by me.");
    }
}

/// Two gift cards, with these reviews.
fn cards(tag: &str, first: &str, second: &str) -> Vault {
    let v = Vault::new(tag);
    assert_eq!(v.sync_items(&[CARD, CARD]).0, 200);
    v.edit(|t| {
        t.replacen(notes::PLACEHOLDER, "@", 1).replacen(notes::PLACEHOLDER, second, 1).replacen('@', first, 1).replace("- feature\n", "\n")
    });
    v
}

#[test]
fn two_gift_cards_are_two() {
    let review = |text: &str| format!("**Title:** Mine\n**Review:** {}", text);
    // A review for the first says nothing about the other, which the order no longer has.
    let v = cards("card-gone", &review("For Ann."), &review("For Jo."));
    sync_answer(&v, posted(&[CARD], "On Amazon", "Another text."));
    assert!(v.text().contains("For Ann.") && v.text().contains("For Jo."), "{}", v.text());
    // Twice the same words are not once.
    let v = cards("cards-alike", &review("Thanks."), &review("Thanks."));
    v.sync_items(&[CARD]);
    assert_eq!(v.text().matches("Thanks.").count(), 2, "{}", v.text());
    // What Amazon has for the first can be typed for the second.
    let v = cards("cards-typed", notes::PLACEHOLDER, notes::PLACEHOLDER);
    assert_eq!(sync_answer(&v, posted(&[CARD, CARD], "Mine", "Thanks.")).0, 200);
    v.edit(|t| t.replacen(notes::PLACEHOLDER, &review("Thanks."), 1));
    let mut second = posted(&[CARD, CARD], "On Amazon", "Another text.");
    second.as_array_mut().unwrap().swap(0, 1);
    assert_eq!(sync_answer(&v, second).0, 200);
    assert_eq!(v.text().matches("Thanks.").count(), 2, "{}", v.text());
}

#[test]
fn a_product_that_is_in_a_note_twice_keeps_both_reviews() {
    let twice = |words: [&str; 2]| {
        let extras = words.map(|words| notes::ItemExtra { review: Some(words.into()), ..Default::default() });
        let mut order = order("7-1", json!(items(&[LAMP, LAMP])));
        order["items"][0]["features"] = json!("");
        order["items"][1]["features"] = json!("");
        notes::build_note(&order, &extras, 2, "amazon.com")
    };
    let own = notes::review_lines("Mine", "Words of my own.");
    // Each review belongs to its place, although the number is the same.
    let [one, two] = [["Good.", "Bad."], ["Bad.", "Good."]].map(twice);
    assert!(crate::owned::check(&one, &two, &[]).is_err());
    let v = Vault::new("twice");
    // As the versions before 3.0 wrote it.
    v.write(&twice([&own, &own]));
    for _ in 0..2 {
        v.sync_items(&[LAMP]);
        assert_eq!(v.text().matches("Words of my own.").count(), 2, "{}", v.text());
    }
    // What is written into the first section does not touch the second.
    let mock = Mock::new(|_, _, _| draft_reply("T", "From Gemini."));
    let store = drafting_store(&v.store().notes_path, &mock);
    v.write(&twice([notes::PLACEHOLDER, &own]));
    store.create_or_update_order(&mut order("7-1", json!(items(&[LAMP]))), true).unwrap();
    assert!(v.text().contains("Words of my own."), "{}", v.text());
    v.write(&twice([notes::PLACEHOLDER, &own]));
    sync_answer(&v, posted(&[LAMP], "On Amazon", "Another text."));
    assert!(v.text().contains("Words of my own."), "{}", v.text());
}

#[test]
fn a_line_typed_into_a_draft_stays() {
    let (title, text) = notes::fallback_review(5.0);
    let template = notes::review_lines(&title, &text);
    let t = TempDir::new("typed-draft");
    let mock = Mock::new(|n, _, _| draft_reply(&format!("Title {}", n), "From Gemini."));
    let store = drafting_store(t.path(), &mock);
    let payload = |asins: &[&str]| order("7-3", json!(asins.iter().map(|asin| widget(asin)).collect::<Vec<_>>()));
    sync(&store, payload(&[A, B]));
    let file = store.find_order_file("7-3").unwrap();
    let drafted = store::read_text(&file).unwrap().replace("- feature\n", "\n");
    let first = drafted.lines().find(|line| line.starts_with("**Title:**")).unwrap().to_string();
    let typed = "Ask Jo about the cord.";
    for own in [format!("{}\n{}", typed, first), format!("{}\n{}", first, typed)] {
        // A product that the order no longer has.
        store.overwrite(&file, &drafted.replacen(&first, &own, 1)).unwrap();
        let _ = store.create_or_update_order(&mut payload(&[B]), true);
        assert!(store::read_text(&file).unwrap().contains(typed), "{}", own);
        // A template that makes room for a draft.
        let template = template.replacen(&format!("**Title:** {}", title), &own.replace(&first, &format!("**Title:** {}", title)), 1);
        store.overwrite(&file, &drafted.replacen(&format!("{}\n**Review:** From Gemini.", first), &template, 1)).unwrap();
        let _ = store.create_or_update_order(&mut payload(&[A, B]), true);
        assert!(store::read_text(&file).unwrap().contains(typed), "{}", template);
        // Nor does Regenerate take it away, and the dashboard shows the new words.
        store.overwrite(&file, &drafted.replacen(&first, &own, 1)).unwrap();
        assert_eq!(http::regenerate(&store, &json!({ "asin": A, "orderId": "7-3", "rating": 3 })).unwrap().status, 200);
        let text = store::read_text(&file).unwrap();
        assert!(text.contains(typed) && text.matches("**Title:**").count() == 2 && !text.contains(&first), "{}", text);
    }
}

#[test]
fn what_the_app_did_not_write_stays_or_is_named() {
    let mine = "![image](https://example.com/my-lamp.jpg)";
    for (list, picture) in [(vec![LAMP, BULB], "![image]()"), (vec![LAMP, BULB, CARD], "![image]()")] {
        let v = Vault::new("own-picture");
        assert_eq!(v.sync_items(&list).0, 200);
        v.edit(|t| t.replacen(picture, mine, 1));
        let before = v.text();
        v.refuses(v.sync_items(&list), &before, mine);
    }
    // Every comment in the properties.
    let v = Vault::written("comment");
    v.edit(|t| t.replacen("\n---\n# Order", "\n# mine\n# Order a spare\n---\n# Order", 1));
    for _ in 0..2 {
        assert_eq!(v.sync(), 200, "{}", v.text());
        assert!(v.text().contains("\n# mine\n# Order a spare\n---\n# Order 7-1\n"), "{}", v.text());
    }
    // A feature of a product that was cancelled.
    let v = Vault::new("cancelled");
    v.edit(|t| t.replacen("- feature", "- feature\n- too bright for the desk", 1));
    v.sync_items(&[BULB]);
    assert!(v.text().contains("- too bright for the desk"), "{}", v.text());
}

#[test]
fn a_product_that_the_order_no_longer_has_stays_as_it_is() {
    let v = Vault::written("cancelled-whole");
    v.edit(|t| {
        t.replacen("rating: [\"\", \"\"]", "rating: [2, 4]\nhelpful_votes: [3, 9]\ntone: [\"casual\", \"\"]", 1)
            .replacen("- [x] Posted to Amazon?", "- [x] Posted to Amazon? on Monday\n\nBelow the box.", 1)
            .replacen("brand: [\"Acme\"", "brand: [\"Lumen\"", 1)
    });
    assert_eq!(v.sync(), 200);
    let (before, item) = (v.text(), v.item(A));
    for list in [vec![BULB], vec![("Cord", "B0UNTIDY0C"), BULB], vec![BULB], vec![]] {
        assert_eq!(v.sync_items(&list), (200, String::new()));
        keeps(&before, &v.text(), &["brand: ", "price: ", "asin: ", "url: ", "reviewed: ", "rating: ", "helpful_votes: ", "tone: "]);
        assert_eq!(v.item(A), item, "{}", v.text());
        assert_eq!((v.save(A, "First", "Words one.", 3), v.mark(A, true)), (200, 200));
    }
    // It goes with the last of what is in it.
    assert_eq!(v.sync_items(&[LAMP, BULB]).0, 200);
    let v = Vault::new("cancelled-empty");
    v.edit(|t| t.replacen("- feature", &notes::imported_features(1), 1));
    assert_eq!(v.sync_items(&[BULB]).0, 200);
    assert_eq!(v.item(A), Value::Null, "{}", v.text());
    // Neither are the features of an item that came without any.
    let v = Vault::new("cancelled-undefined");
    v.edit(|t| t.replacen("- feature", "undefined", 1));
    assert_eq!(v.sync_items(&[BULB]).0, 200);
    assert_eq!(v.item(A), Value::Null, "{}", v.text());
}

#[test]
fn any_sign_can_stand_beside_a_rating() {
    for (rest, stars) in
        [("🙂 **Rating:** 3", "3"), ("TBD **Rating:** 5", "5"), ("é4", ""), ("🙂", ""), ("4 🙂 **Review:** ✍️", "4"), ("★★★ 🙂", "3")]
    {
        for before in ["", "🙂 ", "  "] {
            let v = Vault::new("signs");
            v.edit(|t| t.replacen("**Rating:** \n", &format!("{}**Rating:** {}\n", before, rest), 1));
            for _ in 0..2 {
                assert_eq!(v.sync(), 200, "{}", v.text());
                assert_eq!(v.item(A)["draftRating"], stars, "{}", v.text());
                for word in rest.split(' ').chain([before.trim()]).filter(|word| !word.starts_with("**")) {
                    assert!(v.text().contains(word), "{:?} of {:?} is gone: {}", word, rest, v.text());
                }
            }
            for write in [v.save(A, "Mine", "Words 🙂.", 2), v.mark(A, true), v.sync()] {
                assert!(write == 200 || write == 500, "{} {:?}", write, rest);
            }
        }
    }
}

#[test]
fn a_title_is_read_back_as_it_was_typed() {
    for title in
        ["Great **Review:** detail", "**Review:** first", "**Title:** twice", "Four **Rating:** 4", "**Rating:** 2", "🙂 **Review:**", ""]
    {
        for stars in [Some(3), None] {
            let v = Vault::written("title");
            let mut request = json!({ "asin": B, "orderId": "7-1", "title": title, "text": "My words." });
            if let Some(stars) = stars {
                request["rating"] = json!(stars);
            }
            assert_eq!(v.answer("/api/save-review", request), (200, String::new()), "{}", title);
            for _ in 0..2 {
                let b = v.item(B);
                let expected = (json!(title), json!("My words."), json!(stars.unwrap_or(5).to_string()));
                assert_eq!(
                    (&b["reviewTitle"], &b["reviewText"], &b["draftRating"]),
                    (&expected.0, &expected.1, &expected.2),
                    "{}",
                    v.text()
                );
                assert_eq!(v.sync(), 200, "{}", v.text());
            }
        }
    }
}

#[test]
fn a_rating_is_found_wherever_it_stands() {
    let v = Vault::written("indented");
    v.edit(|t| t.replacen("**Rating:** 5\n", "\n  **Rating:** 5\n", 1));
    for note in [v.text(), v.text().replace('\n', "\r\n")] {
        v.write(&note);
        let save = json!({ "asin": B, "orderId": "7-1", "title": "Second", "text": "Line one.\nLine two." });
        assert_eq!(v.answer("/api/save-review", save), (200, String::new()));
        let text = v.text();
        assert_eq!((&v.item(B)["draftRating"], &v.item(A)["reviewText"]), (&json!("5"), &json!("Words one.")), "{}", text);
        assert!(
            text.contains("\r\n") == note.contains("\r\n")
                && !text.replace("\r\n", "").contains(if note.contains('\r') { '\n' } else { '\r' }),
            "{:?}",
            text
        );
        assert_eq!(v.sync(), 200);
        assert!(!v.text().contains('\r'), "{:?}", v.text());
    }
}

#[test]
fn a_property_that_cannot_be_read_is_named() {
    for (name, value) in [
        ("status", "Delivered: left at front door  # keep this"),
        ("status", "Delivered: left at front door\n# keep this"),
        ("ship_to", ">-\n  Jo Miller,\n  second floor"),
    ] {
        let v = Vault::written("unreadable");
        v.edit(|t| js::replace_str(js::re(&format!("^{}: .*$", name), "m"), t, false, &format!("{}: {}", name, value)));
        let before = v.text();
        let (status, why) = v.sync_items(&[LAMP, BULB]);
        v.refuses((status, why.clone()), &before, name);
        assert!(why.contains("property") && !why.contains("product"), "{}", why);
        // Nothing else needs it.
        assert_eq!((v.save(B, "Mine", "Other words.", 1), v.mark(B, true)), (200, 200));
        keeps(&before, &v.text(), &["- [ ] Posted", "**Rating:** 5", "**Title:** Second", "**Review:** Words two."]);
    }
}

/// What the app says instead of writing a review that it could not read again.
#[test]
fn a_refusal_reaches_whoever_asked_and_the_note_stays() {
    let v = Vault::written("refusals");
    let link = v.text().lines().find(|line| line.starts_with(notes::REVIEW_LINK)).unwrap().to_string();
    let words = format!("Good:\n- LED\n{}\nMore.", link);
    let before = v.text();
    // Saving.
    let save =
        |text: &str| v.answer("/api/save-review", json!({ "asin": B, "orderId": "7-1", "title": "Mine", "text": text, "rating": 4 }));
    let answer = save(&words);
    assert!(answer.0 != 200 && !answer.1.contains("LED"), "{}", answer.1);
    v.refuses(answer, &before, &link);
    // The review check.
    assert_eq!(v.mark(B, false), 200);
    v.write(&before.replace(&notes::review_lines("Second", "Words two."), "**Review:** ").replace("**Rating:** 5\n", ""));
    let empty = v.text();
    let result = json!({ "asin": B, "reviewed": true, "title": "On Amazon", "text": words, "rating": 2 });
    v.refuses(v.answer("/api/review-check-result", result), &empty, &link);
    // A sync that brings such a review.
    let answer = sync_answer(&v, posted(&[BULB, LAMP], "On Amazon", &words));
    v.refuses(answer, &empty, &link);
    // Every way to write, when an editor saved the note in another encoding: written as the app
    // reads it, some letters would be gone.
    let file = v.store().find_order_file("7-1").unwrap();
    let bytes = [
        before.replacen("Words one.", "Words ", 1).split("Words ").next().unwrap().as_bytes(),
        b"Words caf\xe9.",
        before.split("Words one.").nth(1).unwrap().as_bytes(),
    ]
    .concat();
    std::fs::write(&file, &bytes).unwrap();
    let mut changed = order("7-1", json!(items(&[LAMP, BULB])));
    changed["status"] = json!("Returned");
    for (path, request) in [
        ("/api/save-review", json!({ "asin": B, "orderId": "7-1", "title": "Mine", "text": "Other words." })),
        ("/api/mark-posted", json!({ "asin": B, "orderId": "7-1", "posted": true })),
        ("/api/regenerate-review", json!({ "asin": B, "orderId": "7-1", "rating": 4 })),
        ("/api/review-check-result", json!({ "asin": B, "reviewed": false, "helpful_votes": 9 })),
        ("/api/sync", changed),
    ] {
        let (status, why) = v.answer(path, request);
        assert!(status != 200 && why.contains("UTF-8"), "{}: {} {}", path, status, why);
        assert!(std::fs::read(&file).unwrap() == bytes, "{}", path);
    }
}

#[test]
fn a_line_among_the_labels_stays_when_a_review_is_saved() {
    for rating in [Some(2), None] {
        let v = Vault::written("among");
        v.edit(|t| {
            t.replacen("**Rating:** 5\n**Title:** Second\n", "Ask Jo.\n**Rating:** 5 as of today\nAnd Ann.\n**Title:** Second\nBoth.\n", 1)
        });
        let mut request = json!({ "asin": B, "orderId": "7-1", "title": "Mine", "text": "Other words." });
        if let Some(rating) = rating {
            request["rating"] = json!(rating);
        }
        for _ in 0..2 {
            assert_eq!(v.answer("/api/save-review", request.clone()), (200, String::new()));
            for line in ["Ask Jo.", "as of today", "And Ann.", "Both."] {
                assert_eq!(v.text().matches(line).count(), 1, "{}: {}", line, v.text());
            }
            let b = v.item(B);
            assert_eq!(
                (&b["reviewText"], &b["draftRating"]),
                (&json!("Other words."), &json!(rating.unwrap_or(5).to_string())),
                "{}",
                v.text()
            );
            assert_eq!(v.sync(), 200);
        }
    }
}

#[test]
fn a_draft_that_cannot_be_read_again_is_left_out() {
    let t = TempDir::new("odd-draft");
    let link = format!("[✍️ Leave a Review on Amazon](https://www.amazon.com/review/create-review?asin={})", A);
    let mock = Mock::new(move |_, _, _| draft_reply("T", &format!("Good.\n{}", link)));
    let store = drafting_store(t.path(), &mock);
    for _ in 0..2 {
        store.create_or_update_order(&mut order("7-3", json!([widget(A)])), true).unwrap();
        assert_eq!(store::read_text(&store.find_order_file("7-3").unwrap()).unwrap().matches("create-review").count(), 1);
    }
}

#[test]
fn a_note_that_nobody_edited_is_never_refused() {
    let name = "Desk lamp\n            with a clamp";
    let changes: [&dyn Fn(&mut Value); 12] = [
        &|_| {},
        &|o| o["status"] = json!("Arriving\n            Tuesday"),
        &|o| o["status"] = json!("Arriving\n\n            \n   between\r\n Tuesday and Friday"),
        &|o| o["status"] = json!("Delivered December 5"),
        &|o| (o["total"], o["ship_to"]) = (json!("$9.99\n (with tax)"), json!("Jo Miller\n\nsecond floor")),
        &|o| (o["total"], o["ship_to"], o["status"]) = (Value::Null, json!(""), json!("Unknown")),
        &|o| o["items"][0]["name"] = json!(name),
        &|o| (o["items"][0]["name"], o["items"][2]["name"]) = (json!(name), json!("Gift Card\n  for\n\n  Ann")),
        &|o| o["items"][0]["features"] = json!("- soft\n- warm\n\n  light"),
        &|o| o["items"][1]["image"] = json!("data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP"),
        &|o| o["items"] = json!([o["items"][1], o["items"][0]]),
        &|o| o["items"] = json!([o["items"][3]]),
    ];
    let whole = || {
        let mut all = items(&[LAMP, BULB, CARD, CARD]);
        all.iter_mut().for_each(|item| item["image"] = json!(""));
        order("7-1", json!(all))
    };
    let review = notes::ItemExtra { review: Some(notes::review_lines("Mine", "Words one.")), posted: true, ..Default::default() };
    for (first, change) in changes.iter().enumerate() {
        for (then, next) in (0..changes.len())
            .map(|n| (first + n) % changes.len())
            .filter(|n| [1, 5].contains(&((n + 12 - first) % 12)))
            .map(|n| (n, changes[n]))
        {
            let v = Vault::new("untouched");
            let (mut one, mut two) = (whole(), whole());
            change(&mut one);
            next(&mut two);
            // As the app writes it now, and as it did up to 3.2.0, with the line breaks.
            let raw = |t: String| {
                let mut t = t;
                for value in [&one["status"], &one["total"], &one["ship_to"], &one["items"][0]["name"], &one["items"][2]["name"]] {
                    if let Some(value) = value.as_str().filter(|value| value.contains('\n')) {
                        let flat = value.split_whitespace().collect::<Vec<_>>().join(" ");
                        t = t
                            .replace(&format!("** {}\n", flat), &format!("** {}\n", value))
                            .replace(&format!("### {}\n", flat), &format!("### {}\n", value));
                    }
                }
                t
            };
            let written = notes::build_note(&one, &vec![review.clone(); one["items"].as_array().unwrap().len()], 2, "amazon.com");
            let pictured = written.replace("![image]()", "![image](https://m.media-amazon.com/images/I/none.jpg)");
            for note in [written.clone(), raw(written), pictured] {
                v.write(&note);
                for payload in [&one, &two, &one] {
                    let answer = v.answer("/api/sync", payload.clone());
                    assert_eq!(answer, (200, String::new()), "{} then {}\n{}", first, then, note);
                }
                assert_eq!(
                    v.text().matches("Words one.").count(),
                    note.matches("Words one.").count().max(two["items"].as_array().unwrap().len().min(1)),
                    "{} then {}\n{}\n{}",
                    first,
                    then,
                    note,
                    v.text()
                );
                assert!(!v.text().split("## 📦 Items").next().unwrap().lines().any(|line| line.starts_with(' ')), "{}", v.text());
            }
        }
    }
}

#[test]
fn a_picture_that_cannot_be_loaded_is_the_orders_own() {
    let v = Vault::written("no-picture");
    let address = "http://127.0.0.1:1/lamp.jpg";
    let mut lamp = items(&[LAMP, BULB]);
    lamp[0]["image"] = json!(address);
    for _ in 0..3 {
        assert_eq!(sync_answer(&v, json!(lamp)), (200, String::new()), "{}", v.text());
        assert_eq!(v.text().matches(&format!("![image]({})", address)).count(), 1, "{}", v.text());
    }
    // Another one is not.
    v.edit(|t| t.replacen(address, "http://127.0.0.1:1/mine.jpg", 1));
    let before = v.text();
    let (status, why) = sync_answer(&v, json!(lamp));
    assert!(status == 500 && why.contains("/mine.jpg"), "{} {}", status, why);
    assert_eq!(v.text(), before);
}

#[test]
fn a_review_saved_without_stars_leaves_the_place_for_them() {
    let v = Vault::new("no-stars");
    let request = json!({ "asin": A, "orderId": "7-1", "title": "Mine", "text": "My words." });
    assert_eq!(v.answer("/api/save-review", request), (200, String::new()));
    for _ in 0..2 {
        assert!(v.text().contains("**Rating:** \n**Title:** Mine\n**Review:** My words."), "{}", v.text());
        assert_eq!(v.sync(), 200);
    }
    // Stars in a title are words.
    let request = json!({ "asin": B, "orderId": "7-1", "title": "Four **Rating:** 4", "text": "My words." });
    assert_eq!((v.answer("/api/save-review", request).0, v.sync()), (200, 200));
    assert_eq!((&v.item(B)["draftRating"], &v.item(B)["reviewTitle"]), (&json!(""), &json!("Four **Rating:** 4")));
    let result = json!({ "asin": A, "reviewed": true, "title": "On Amazon", "text": "Another text.", "rating": 4 });
    assert_eq!(v.answer("/api/review-check-result", result), (200, String::new()));
    assert!(v.text().contains("\n\n**Rating:** 4\n**Title:** Mine\n**Review:** My words.\n- [x]"), "{}", v.text());
}

#[test]
fn a_file_is_replaced_only_by_what_was_made_from_it() {
    let dir = TempDir::new("swap");
    let (note, other) = (dir.path().join("a.md"), dir.path().join("b.md"));
    let read = |path: &Path| std::fs::read_to_string(path).unwrap();
    assert!(swap::replace(&note, None, "one").is_ok());
    // Somebody else made it, changed it or removed it.
    for (path, old) in [(&note, None), (&note, Some("two")), (&other, Some("one"))] {
        assert!(matches!(swap::replace(path, old, "three"), Err(swap::Failed::Changed)), "{:?}", old);
    }
    assert!(swap::replace(&note, Some("one"), "two").is_ok());
    std::fs::write(&other, "of another program").unwrap();
    assert!(swap::rename_new(&note, &other).is_err());
    // The one that somebody else changed is left alone, in every way.
    assert!(matches!(swap::replace(&other, Some("one"), "three"), Err(swap::Failed::Changed)));
    assert_eq!((read(&note), read(&other)), ("two".into(), "of another program".into()));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2, "nothing else is left in the folder");
    std::fs::remove_file(&other).unwrap();
    swap::rename_new(&note, &other).unwrap();
    assert!(!note.exists() && read(&other) == "two");
}

#[test]
fn votes_that_have_no_place_do_not_stop_the_others() {
    let v = Vault::new("votes-stuck");
    v.edit(|t| js::replace_str(js::re("^rating: .*$", "m"), t, false, "rating: [\"\", \"\"]\nhelpful_votes: [3]"));
    let result = json!({ "asin": B, "reviewed": true, "title": "On Amazon", "text": "Posted words.", "rating": 2, "helpful_votes": 9 });
    let (status, why) = v.answer("/api/review-check-result", result);
    assert!(status != 200 && why.contains("helpful_votes"), "{}", why);
    // The next product in the queue gets its turn, and the review is not lost.
    assert!(v.site.app.headless.state().vote_timestamps.iter().any(|(asin, _)| asin == B));
    let b = v.item(B);
    assert_eq!((&b["reviewText"], &b["posted"], &b["draftRating"]), (&json!("Posted words."), &json!(true), &json!("2")), "{}", v.text());
    assert!(v.text().contains("\nhelpful_votes: [3]\n"));
}

#[test]
fn votes_are_a_number_however_they_are_typed() {
    for (typed, votes) in [("3.0", 3), ("03", 3), ("\"1,234\"", 1234)] {
        let v = Vault::new("votes-typed");
        v.edit(|t| js::replace_str(js::re("^rating: .*$", "m"), t, false, &format!("rating: [\"\", \"\"]\nhelpful_votes: [{}, 0]", typed)));
        for _ in 0..2 {
            assert_eq!(v.sync_items(&[LAMP, BULB]), (200, String::new()));
            assert_eq!(v.item(A)["helpfulVotes"], votes, "{}", v.text());
        }
    }
    let v = Vault::new("votes-words");
    v.edit(|t| js::replace_str(js::re("^rating: .*$", "m"), t, false, "rating: [\"\", \"\"]\nhelpful_votes: [\"about 3\", 0]"));
    let before = v.text();
    v.refuses(v.sync_items(&[LAMP, BULB]), &before, "about 3");
}

/// Another program keeps adding lines while the app writes over the file. Between the last look and
/// the write there is no moment in which a line can get lost.
#[cfg(windows)]
#[test]
fn every_line_added_while_a_file_is_replaced_stays() {
    use std::io::Write;
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;
    let dir = TempDir::new("added");
    let (note, done) = (dir.path().join("a.md"), AtomicBool::new(false));
    std::fs::write(&note, "").unwrap();
    let added = std::thread::scope(|s| {
        let writer = s.spawn(|| {
            let mut added = 0;
            while !done.load(Ordering::Relaxed) {
                let open = std::fs::File::options().append(true).open(&note);
                added += open.and_then(|mut file| file.write_all(b"added\n")).is_ok() as usize;
                std::thread::sleep(Duration::from_micros(500));
            }
            added
        });
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            let old = std::fs::read_to_string(&note).unwrap_or_default();
            let _ = swap::replace(&note, Some(&old), &format!("{}ours\n", old));
        }
        done.store(true, Ordering::Relaxed);
        writer.join().unwrap()
    });
    let text = std::fs::read_to_string(&note).unwrap();
    assert_eq!(text.matches("added").count(), added);
}

/// An editor saves while the note is being replaced. Windows does not let the app replace a file
/// that another program has open like this.
#[cfg(windows)]
#[test]
fn a_line_saved_while_the_note_is_replaced_stays() {
    use std::io::{Seek, Write};
    use std::os::windows::fs::OpenOptionsExt;
    type Way = fn(&Vault) -> u16;
    let ways: [(&str, Way); 4] = [
        ("sync", |v| v.sync()),
        ("save", |v| v.save(B, "Second", "Words three.", 5)),
        ("mark", |v| v.mark(B, true)),
        ("check", |v| v.site.post("/api/review-check-result", json!({ "asin": B, "reviewed": false, "helpful_votes": 9 }))),
    ];
    for (tag, write) in ways {
        for wait in [60, 400] {
            let v = Vault::written(tag);
            v.edit(|t| {
                t.replacen("**Status:** Delivered", "**Status:** Arriving", 1).replacen("status: \"Delivered\"", "status: \"Arriving\"", 1)
            });
            let file = v.store().find_order_file("7-1").unwrap();
            // Share reading and writing, not deleting, as many editors do.
            let mut editor = std::fs::File::options().read(true).write(true).share_mode(3).open(&file).unwrap();
            let text = v.text().replacen("Words one.", "Words one.\nTyped at the last moment.", 1);
            let typing = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(wait));
                editor.rewind().unwrap();
                editor.write_all(text.as_bytes()).unwrap();
            });
            let status = write(&v);
            typing.join().unwrap();
            assert!(v.text().contains("Typed at the last moment."), "{} after {} ms: {} {}", tag, wait, status, v.text());
            let left = std::fs::read_dir(file.parent().unwrap()).unwrap().count();
            assert_eq!(left, 1, "nothing else is left in the folder");
        }
    }
}

/// Editors and sync programs save by giving their own file the name of the note. Others move it or
/// delete it. All of that happens again and again here, at any moment of the app's own writes.
#[test]
fn what_other_programs_do_to_a_file_while_it_is_written_holds() {
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;
    let dir = TempDir::new("others");
    let path = |name: &str| dir.path().join(name);
    let (note, theirs, away, done) = (path("a.md"), path("theirs"), path("away"), AtomicBool::new(false));
    let lines = |text: &str| text.lines().filter(|line| line.starts_with("line")).count();
    let saves = AtomicUsize::new(0);
    // A virus scanner can have one of these files open for a moment.
    let surely = |step: &dyn Fn() -> std::io::Result<()>| {
        let start = Instant::now();
        while let Err(e) = step() {
            assert!(start.elapsed() < Duration::from_secs(20), "{}", e);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    std::fs::write(&note, "").unwrap();
    let (written, saved) = std::thread::scope(|s| {
        let others = s.spawn(|| {
            let mut saved = 0;
            while !done.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_micros(300));
                // With each save one line more than was there, and none less.
                let Ok(text) = std::fs::read_to_string(&note) else { continue };
                assert_eq!(lines(&text), saved, "{}", text);
                let text = text.replace("ours\n", "").trim_end().to_string();
                surely(&|| std::fs::write(&theirs, format!("{}\nline {}\n", text, saved)));
                saved += std::fs::rename(&theirs, &note).is_ok() as usize;
                saves.store(saved, Ordering::Relaxed);
                // Away for a moment, and only there.
                if std::fs::rename(&note, &away).is_ok() {
                    assert!(!note.exists(), "a second one");
                    std::thread::sleep(Duration::from_micros(300));
                    assert!(!note.exists(), "a second one");
                    surely(&|| std::fs::rename(&away, &note));
                }
            }
            saved
        });
        let (start, mut written) = (Instant::now(), 0);
        // A busy disk can make each write slow, so it is their number that counts.
        let enough = |written: usize| written >= 50 && saves.load(Ordering::Relaxed) >= 50 && start.elapsed() > Duration::from_secs(2);
        while !enough(written) && !others.is_finished() && start.elapsed() < Duration::from_secs(120) {
            let Ok(old) = std::fs::read_to_string(&note) else { continue };
            written += swap::replace(&note, Some(&old), &format!("{}ours\n", old)).is_ok() as usize;
        }
        done.store(true, Ordering::Relaxed);
        (written, others.join().unwrap())
    });
    assert_eq!(lines(&std::fs::read_to_string(&note).unwrap()), saved);
    assert!(written >= 50 && saved >= 50, "{} and {}", written, saved);
    // A deleted file does not come back.
    std::fs::remove_file(&note).unwrap();
    assert!(matches!(swap::replace(&note, Some("one"), "two"), Err(swap::Failed::Changed)));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().filter(|e| e.as_ref().unwrap().file_name() != "theirs").count(), 0);
}

#[test]
fn a_note_that_cannot_be_finished_leaves_a_whole_copy() {
    let dir = TempDir::new("half");
    let note = dir.path().join("Order-7-1.md");
    std::fs::write(&note, "old words").unwrap();
    // Neither the new text nor the old one can be written.
    for name in ["Order-7-1 (copy).txt", "Order-7-1 (copy 2).txt"] {
        let failed = swap::write_over(
            &note,
            "old words",
            "old words and new ones",
            swap::Disk { open: |path| std::fs::File::open(path), ..swap::DISK },
        );
        let Err(swap::Failed::Half(why)) = failed else { panic!("{:?}", failed) };
        assert!(why.contains(name), "{}", why);
        assert_eq!(std::fs::read_to_string(dir.path().join(name)).unwrap(), "old words and new ones");
    }
    // The next write leaves those alone, and none of its own.
    assert!(swap::replace(&note, Some("old words"), "new").is_ok());
    assert_eq!((std::fs::read_to_string(&note).unwrap(), std::fs::read_dir(dir.path()).unwrap().count()), ("new".into(), 3));
}

/// What others try between the last look and the write.
#[cfg(windows)]
#[test]
fn nobody_else_changes_a_file_that_is_being_written() {
    use std::fs;
    let dir = TempDir::new("alone");
    let note = dir.path().join("a.md");
    fs::write(&note, "one").unwrap();
    let written = swap::write_over(
        &note,
        "one",
        "two",
        swap::Disk {
            open: |note| {
                let file = swap::open(note)?;
                let theirs = note.with_file_name("theirs");
                fs::write(&theirs, "theirs").unwrap();
                assert!(fs::write(note, "theirs").is_err() && fs::File::options().append(true).open(note).is_err());
                assert!(fs::rename(&theirs, note).is_err() && fs::rename(note, note.with_file_name("away")).is_err());
                assert!(fs::remove_file(note).is_err());
                assert_eq!(fs::read_to_string(note).unwrap(), "one");
                Ok(file)
            },
            ..swap::DISK
        },
    );
    assert!(written.is_ok(), "{:?}", written);
    assert_eq!((fs::read_to_string(&note).unwrap(), fs::read_dir(dir.path()).unwrap().count()), ("two".into(), 2));
}

/// Such as an indexer or a virus scanner.
#[cfg(windows)]
#[test]
fn a_file_that_is_in_use_for_a_moment_is_written_afterwards() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = TempDir::new("in-use");
    let (old, new) = (dir.path().join("a.md"), dir.path().join("b.md"));
    std::fs::write(&old, "one").unwrap();
    for share in [0, 1, 4, 5] {
        let holder = std::fs::File::options().read(true).share_mode(share).open(&old).unwrap();
        std::thread::scope(|s| {
            s.spawn(move || {
                std::thread::sleep(Duration::from_millis(250));
                drop(holder);
            });
            assert!(swap::replace(&old, Some("one"), "one").is_ok(), "{}", share);
        });
    }
    // One that stays marked as read-only is refused, and stays as it is.
    let set = |readonly: bool| {
        let mut permissions = std::fs::metadata(&old).unwrap().permissions();
        permissions.set_readonly(readonly);
        std::fs::set_permissions(&old, permissions).unwrap();
    };
    set(true);
    assert!(matches!(swap::replace(&old, Some("one"), "two"), Err(swap::Failed::Io(_))));
    set(false);
    assert_eq!((std::fs::read_to_string(&old).unwrap(), std::fs::read_dir(dir.path()).unwrap().count()), ("one".into(), 1));
    assert!(!new.exists());
}

#[test]
fn the_app_never_reads_a_file_that_is_half_written() {
    use std::sync::atomic::AtomicBool;
    let dir = TempDir::new("whole");
    let (note, done) = (dir.path().join("a.md"), AtomicBool::new(false));
    let texts = ["a".repeat(5000), "b".repeat(9000)];
    std::fs::write(&note, &texts[0]).unwrap();
    std::thread::scope(|s| {
        let reader = s.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                let text = store::read_text(&note).unwrap();
                assert!(texts.contains(&text), "{} signs", text.len());
            }
        });
        let written = (0..400).try_for_each(|n| swap::replace(&note, Some(&texts[n % 2]), &texts[(n + 1) % 2]));
        done.store(true, Ordering::Relaxed);
        reader.join().unwrap();
        written.unwrap();
    });
}

/// A program that shows a file through memory keeps it from getting shorter.
#[cfg(windows)]
#[test]
fn a_write_that_stops_in_the_middle_brings_the_old_text_back() {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    extern "system" {
        fn CreateFileMappingW(
            file: *mut std::ffi::c_void,
            a: *const u8,
            how: u32,
            high: u32,
            low: u32,
            name: *const u16,
        ) -> *mut std::ffi::c_void;
        fn MapViewOfFile(map: *mut std::ffi::c_void, how: u32, high: u32, low: u32, bytes: usize) -> *mut std::ffi::c_void;
        fn UnmapViewOfFile(view: *const std::ffi::c_void) -> i32;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    }
    let dir = TempDir::new("mapped");
    let note = dir.path().join("a.md");
    let old = "My own words.\n".repeat(400);
    std::fs::write(&note, &old).unwrap();
    let file = std::fs::File::options().read(true).share_mode(7).open(&note).unwrap();
    // SAFETY: the handles are live until they are closed below, and nothing reads the view.
    let (map, view) = unsafe {
        let map = CreateFileMappingW(file.as_raw_handle(), std::ptr::null(), 2, 0, 0, std::ptr::null());
        (map, MapViewOfFile(map, 4, 0, 0, 0))
    };
    assert!(!view.is_null());
    let written = swap::replace(&note, Some(&old), "short");
    assert!(matches!(written, Err(swap::Failed::Io(_))), "{:?}", written);
    assert_eq!((std::fs::read_to_string(&note).unwrap(), std::fs::read_dir(dir.path()).unwrap().count()), (old, 1));
    // SAFETY: both come from the calls above and are not used again.
    unsafe { (UnmapViewOfFile(view), CloseHandle(map)) };
}
