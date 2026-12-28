//! Tests of the server's internals: the note format, the store, Gemini, the
//! headless runner. They were in-process tests of server.js
//! (tests/server.test.js) and keep their numbers; the HTTP behaviour is
//! tested against the built program by tests/server.test.js.

use crate::backfill;
use crate::config::{self, Config};
use crate::gemini::{self, Draft, Endpoint, GeminiConfig, ReviewItem};
use crate::headless::{self, Headless, RunResult};
use crate::http;
use crate::js;
use crate::jsdate;
use crate::logbuf;
use crate::notes;
use crate::sections::Layout;
use crate::store::{self, Store};
use crate::swap;
use serde_json::{json, Value};

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

mod edited_notes;
mod kept_words;
mod typed_by_hand;
mod untidy_notes;
mod writing_notes;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Tests that touch process-wide state (logs, quota marks, browser cache,
/// PATH) take this lock.
static GLOBAL: Mutex<()> = Mutex::new(());

fn global() -> MutexGuard<'static, ()> {
    GLOBAL.lock().unwrap_or_else(|e| e.into_inner())
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!("aos-rs-{}-{}-{}", tag, std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

enum Reply {
    Bytes(u16, Vec<(&'static str, String)>, Vec<u8>),
    Chunked(u16, &'static str, Vec<u8>),
    Hang(Duration),
}

fn json_reply(status: u16, body: Value) -> Reply {
    Reply::Bytes(status, vec![("Content-Type", "application/json".into())], js::stringify(&body).into_bytes())
}

fn draft_reply(title: &str, text: &str) -> Reply {
    json_reply(
        200,
        json!({ "candidates": [{ "content": { "parts": [{ "text": js::stringify(&json!({ "title": title, "text": text })) }] } }] }),
    )
}

/// A local HTTP server: `handler(n, url, body)` answers the n-th request.
struct Mock {
    url: String,
    calls: Arc<Mutex<Vec<(String, String)>>>,
    /// The x-goog-api-key header of each request.
    keys: Arc<Mutex<Vec<String>>>,
    server: Arc<tiny_http::Server>,
}

impl Mock {
    fn new(handler: impl Fn(usize, &str, &str) -> Reply + Send + Sync + 'static) -> Mock {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let url = format!("http://127.0.0.1:{}", server.server_addr().to_ip().unwrap().port());
        let calls = Arc::new(Mutex::new(Vec::new()));
        let keys = Arc::new(Mutex::new(Vec::new()));
        let (s, c, k, h) = (Arc::clone(&server), Arc::clone(&calls), Arc::clone(&keys), Arc::new(handler));
        std::thread::spawn(move || {
            for mut req in s.incoming_requests() {
                let mut body = String::new();
                let _ = req.as_reader().read_to_string(&mut body);
                let key = req.headers().iter().find(|h| h.field.equiv("x-goog-api-key"));
                k.lock().unwrap().push(key.map(|h| h.value.to_string()).unwrap_or_default());
                let n = {
                    let mut c = c.lock().unwrap();
                    c.push((req.url().to_string(), body.clone()));
                    c.len() - 1
                };
                let reply = h(n, req.url(), &body);
                std::thread::spawn(move || match reply {
                    Reply::Bytes(status, headers, data) => {
                        let mut r = tiny_http::Response::from_data(data).with_status_code(status);
                        for (k, v) in headers {
                            r.add_header(tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap());
                        }
                        let _ = req.respond(r);
                    }
                    Reply::Chunked(status, ctype, data) => {
                        let h = tiny_http::Header::from_bytes(&b"Content-Type"[..], ctype.as_bytes()).unwrap();
                        let r = tiny_http::Response::new(tiny_http::StatusCode(status), vec![h], std::io::Cursor::new(data), None, None);
                        let _ = req.respond(r);
                    }
                    Reply::Hang(d) => {
                        std::thread::sleep(d);
                        drop(req);
                    }
                });
            }
        });
        Mock { url, calls, keys, server }
    }
    fn count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.server.unblock();
    }
}

/// Patient, because many tests count requests: on a busy computer a short timeout adds a retry.
fn endpoint(base: &str) -> Endpoint {
    Endpoint { base_url: base.to_string(), timeout_ms: 10_000, wait_scale: 0.0 }
}

fn gcfg(dir: &Path, base: &str, limit: i64) -> GeminiConfig {
    GeminiConfig {
        api_key: "fake-key".into(),
        notes_path: dir.to_path_buf(),
        daily_limit: limit,
        notifications_enabled: false,
        model: config::DEFAULT_GEMINI_MODEL.into(),
        temperature: config::DEFAULT_GEMINI_TEMPERATURE,
        style_exemplars: false,
        endpoint: endpoint(base),
    }
}

fn item(name: &str, asin: Option<&str>) -> ReviewItem {
    ReviewItem { name: Some(json!(name)), asin: asin.map(|a| json!(a)), ..Default::default() }
}

fn gen(cfg: &GeminiConfig, it: &ReviewItem, rating: f64) -> Draft {
    gemini::generate_review(cfg, it, Some(rating), &[], "balanced", None, &Vec::new)
}

fn store_with(dir: &Path, extra: Value) -> Store {
    let mut c = json!({ "notesPath": dir.to_string_lossy(), "geminiApiKey": "", "notificationsEnabled": false });
    for (k, v) in extra.as_object().unwrap() {
        c[k] = v.clone();
    }
    let cfg: Config = config::from_value(PathBuf::new(), &c);
    Store::new(&cfg)
}

fn sync(store: &Store, mut payload: Value) {
    store.process_payload(&mut payload).unwrap();
}

/// A stand-in browser: sleeps (or exits with `exit`), on every OS.
fn fake_browser(dir: &Path, name: &str, exit: Option<i32>) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(format!("{}.sh", name));
        let body = match exit {
            Some(c) => format!("#!/bin/sh\nexit {}\n", c),
            None => "#!/bin/sh\nsleep 60\n".to_string(),
        };
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.to_string_lossy().into_owned()
    }
    #[cfg(windows)]
    {
        let p = dir.join(format!("{}.cmd", name));
        let body = match exit {
            Some(c) => format!("@exit /b {}\r\n", c),
            None => "@ping -n 61 127.0.0.1 >nul\r\n".to_string(),
        };
        std::fs::write(&p, body).unwrap();
        p.to_string_lossy().into_owned()
    }
}

/// Start a run on a thread; wait until it awaits its completion ping.
fn start_run(h: &Arc<Headless>) -> std::thread::JoinHandle<RunResult> {
    let h2 = Arc::clone(h);
    let t = std::thread::spawn(move || h2.run_headless_sync(None));
    for _ in 0..200 {
        if h.running() && h.is_pending() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(h.running() && h.is_pending(), "run should be in progress");
    t
}

fn done(r: RunResult) -> Value {
    match r {
        RunResult::Done(v) | RunResult::NoBrowser(v) => v,
        RunResult::Already => panic!("already running"),
    }
}

fn log_cursor() -> f64 {
    logbuf::read_logs(None)["next"].as_f64().unwrap()
}

fn logs_since(c: f64) -> Vec<String> {
    logbuf::read_logs(Some(c))["lines"].as_array().unwrap().iter().map(|l| l["text"].as_str().unwrap().to_string()).collect()
}

fn order(id: &str, items: Value) -> Value {
    json!({ "order_id": id, "date": "August 1, 2026", "total": "$9.99", "status": "Delivered", "ship_to": "Tester", "items": items })
}

fn widget(asin: &str) -> Value {
    json!({ "asin": asin, "name": format!("Widget {}", asin), "brand": "Acme", "current_price": "$9.99",
        "link": format!("https://www.amazon.com/dp/{}", asin), "features": "- feature", "image": "" })
}

fn note_text(store: &Store, id: &str) -> String {
    store::read_text(&store.find_order_file(id).unwrap()).unwrap()
}

// ---------------------------------------------------------------------------
// The note format
// ---------------------------------------------------------------------------

#[test]
fn t01_parse_array_field_forms() {
    assert_eq!(notes::parse_array_field(r#"brand: ["Acme, Inc.", "Foo, Bar & Co"]"#, "brand"), vec!["Acme, Inc.", "Foo, Bar & Co"]);
    assert_eq!(notes::parse_array_field("asin:\n  - \"AAA\"\n  - BBB\n", "asin"), vec!["AAA", "BBB"]);
    assert_eq!(notes::parse_array_field("asin: \"ONLYONE\"\n", "asin"), vec!["ONLYONE"]);
}

#[test]
fn t02_build_note_derives_assets_path() {
    let note = notes::build_note(
        &json!({ "order_id": "999-8888888-7777777", "date": "August 1, 2026", "total": "$9.99", "status": "Delivered", "ship_to": "Tester",
            "items": [{ "asin": "B0-ABC123", "name": "Widget", "brand": "Acme", "current_price": "$9.99",
                "link": "https://www.amazon.com/dp/B0-ABC123", "features": "- feature",
                "image": "https://m.media-amazon.com/images/I/abc.jpg?_AC_SL1500_" }] }),
        &[],
        2,
        "amazon.com",
    );
    assert!(note.contains("![image](../../assets/B0-ABC123.jpg)"), "{}", note);
    assert!(note.contains("asin: [\"B0-ABC123\"]"));
}

#[test]
fn cached_images_follow_the_note_directory_only() {
    let payload = order("111-1234567-1234567", json!([{"asin":"B0TEST0001","name":"Lamp"}]));
    let picture = |url: &str| notes::ItemExtra { image: Some(Value::String(url.into())), ..Default::default() };
    for (depth, prefix) in [(0, ""), (1, "../"), (2, "../../")] {
        let note = notes::build_note(&payload, &[picture("assets/B0TEST0001.png")], depth, "amazon.com");
        assert!(note.contains(&format!("![image]({prefix}assets/B0TEST0001.png)")));
        let remote = notes::build_note(&payload, &[picture("https://example.org/assets/lamp.png")], depth, "amazon.com");
        assert!(remote.contains("![image](https://example.org/assets/lamp.png)"));
    }
}

#[test]
fn t10_a_rating_is_read_only_where_one_is_written() {
    assert_eq!(notes::written_rating("**Rating:** 3\n**Title:** T"), Some(3.0));
    for unrated in ["**Title:** T\n**Review:** 5 stars", notes::PLACEHOLDER, "**Rating:** \n5", "**Rating:** 0", "**Rating:** 45", ""] {
        assert_eq!(notes::written_rating(unrated), None, "{:?}", unrated);
    }
}

#[test]
fn a_draft_is_known_by_its_words() {
    let key = |s: &str| notes::draft_key(s).unwrap();
    let draft = "It\u{2019}s quiet, and the 2 m cable reaches.\n\nNo fan noise.";
    assert_eq!(key(draft), key("It's quiet \u{2014} and the 2 m cable reaches.\r\nNo FAN noise!"));
    assert_ne!(key(draft), key("It\u{2019}s quiet, and the 3 m cable reaches.\n\nNo fan noise."));
    // The whole text counts, also after a line that looks like the end of a review.
    assert_ne!(key("Body\n---\nrest"), key("Body"));
    assert_ne!(key("Body\n- [x] my own words"), key("Body"));
    assert_ne!(key("Très bien"), key("Tres bien"));
    assert_eq!(notes::draft_key(" -- ... "), None);
}

#[test]
fn t11_t50_parse_price_us_and_eu() {
    let p = notes::parse_price_str;
    assert_eq!(p("$0.00"), Some(0.0));
    assert_eq!(p("$12.99"), Some(12.99));
    assert_eq!(p(""), None);
    assert_eq!(p("abc"), None);
    assert_eq!(p("EUR 24.00"), Some(24.0));
    assert_eq!(p("1.234,56"), Some(1234.56));
    assert_eq!(p("12,99"), Some(12.99));
    assert_eq!(p("$1,234.56"), Some(1234.56));
    assert_eq!(p("1,234"), Some(1234.0));
    assert_eq!(notes::parse_price_number(Some(&json!(12))), None, "only strings parse");
}

#[test]
fn t12_parse_csv() {
    let rows = backfill::parse_csv("Name,Note,Qty\n\"x, y\",\"line1\nline2\",\"he said \"\"hi\"\"\"\nplain,2,3\n");
    assert_eq!(rows.len(), 2);
    let get = |r: &Vec<(String, String)>, k: &str| r.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
    assert_eq!(get(&rows[0], "name").as_deref(), Some("x, y"));
    assert_eq!(get(&rows[0], "note").as_deref(), Some("line1\nline2"));
    assert_eq!(get(&rows[0], "qty").as_deref(), Some("he said \"hi\""));
    assert_eq!(get(&rows[1], "note").as_deref(), Some("2"));
    let ci = backfill::parse_csv("Order ID,Product Name\nX1,Thing\n");
    assert_eq!(get(&ci[0], "order id").as_deref(), Some("X1"));
    assert_eq!(get(&ci[0], "asin"), None);
    assert!(backfill::parse_csv("").is_empty());
}

#[test]
fn an_import_reads_untidy_files() {
    let t = TempDir::new("untidy");
    let store = store_with(t.path(), json!({}));
    let head = "\u{feff}Order ID, product NAME ,ASIN,,Quantity,Unit Price,Currency,Order Date,Shipping Address,Order Status\r";
    let rows = [
        "10-1,\"Lamp, \"\"warm\"\" light\",B0UNTIDY01,ignored,2,\"1.234,50\",eur,2024-02-29T10:00:00Z,\"Alex Doe, Main St\",Closed",
        "10-1,Bulb,B0UNTIDY02,,many,,,,,",
        "",
        "10-2,Fuse,B0UNTIDY03,,1,$3.00,USD,02/30/2024,,",
        "../10-3,Plug,B0UNTIDY04,,1,$3.00,USD,02/03/2024,,",
        "10-4,No number,,,1,$3.00,USD,02/03/2024,,",
        "10-5,Socket",
    ];
    // Lines that end the way old Mac programs write them.
    let file = backfill::CsvFile { name: "orders.csv".into(), content: format!("{}{}", head, rows.join("\r")) };
    let done = backfill::import_files(&store, &[file]);
    let told = |key: &str| done[key].as_i64().unwrap();
    assert_eq!((told("imported_orders"), told("imported_items"), told("skipped_existing"), told("skipped_rows")), (2, 3, 0, 3));
    assert_eq!(done["errors"], json!(["orders.csv: invalid order id \"../10-3\""]));

    let february = t.path().join("Orders/2024/02-February/Order-10-1.md");
    let p = notes::parse_note(&std::fs::read_to_string(february).unwrap(), "", 0.0, &|_| None).unwrap().order;
    assert_eq!((&p["date"], &p["shipTo"], &p["status"]), (&json!("Ordered on February 29, 2024"), &json!("Alex Doe"), &json!("Closed")));
    assert_eq!((&p["items"][0]["name"], &p["items"][0]["price"]), (&json!("Lamp, \"warm\" light"), &json!("EUR 2469.00")));
    assert_eq!((&p["items"][1]["name"], &p["items"][1]["price"]), (&json!("Bulb"), &json!("")));
    // February has no 30th: the note goes to the main folder, without a date.
    let undated = std::fs::read_to_string(t.path().join("Orders/Order-10-2.md")).unwrap();
    assert!(undated.contains("date: \"Ordered on Unknown\"\n"), "{}", undated);
}

#[test]
fn dates_are_read_as_a_browser_reads_them() {
    let day = |s: &str| {
        let p = jsdate::local_parts(notes::parse_order_date(s).filter(|t| !t.is_nan())?);
        Some((p.year as i64, p.month0 as i64 + 1, p.day as i64))
    };
    for (text, want) in [
        ("Ordered on August 1, 2026", (2026, 8, 1)),
        ("Aug 1 2026", (2026, 8, 1)),
        ("1 august 2026", (2026, 8, 1)),
        ("Saturday, August 1, 2026 11:59 PM", (2026, 8, 1)),
        ("Sept 30, 2026 12:00 am", (2026, 9, 30)),
        ("12/31/2025", (2025, 12, 31)),
        ("2025/12/31", (2025, 12, 31)),
        ("12-31-99", (1999, 12, 31)),
        ("1/2/24", (2024, 1, 2)),
        ("February 29, 2024 (leap year)", (2024, 2, 29)),
        ("2026-08-01T00:00:00", (2026, 8, 1)),
        ("2026-08-01T24:00", (2026, 8, 2)),
        ("February 30, 2026", (2026, 3, 2)),
    ] {
        assert_eq!(day(text), Some(want), "{}", text);
    }
    for text in ["", "Unknown", "1 août 2026", "August 32, 2026", "13/13/2026", "2026-13-01", "Aug 1, 2026 25:00", "Aug 1, 2026 13:00 PM"]
    {
        assert_eq!(day(text), None, "{}", text);
    }
    for (text, want) in [
        ("2026-08-01", 1785542400000.0),
        ("2026-08", 1785542400000.0),
        ("2026-08-01T10:20:30.4567+02:00", 1785572430456.0),
        ("2026-08-01T10:20Z", 1785579600000.0),
        ("August 1, 2026 10:20 GMT", 1785579600000.0),
        ("Aug 1, 2026 6:20 am EDT", 1785579600000.0),
        ("Aug 1, 2026 10:20 GMT+0200", 1785572400000.0),
    ] {
        assert_eq!(jsdate::parse(text), Some(want), "{}", text);
    }
}

fn two_item_note(fm_extra: &str) -> String {
    format!(
        "---\ntype: order\norder_id: \"111-ALIGN-TEST\"\ndate: \"Ordered on July 4, 2026\"\ntotal: \"$49.98\"\nstatus: \"Delivered\"\nship_to: \"Alex Doe\"\n{}---\n# Order 111-ALIGN-TEST\n\n## 📦 Items\n\n### First Item\n\n#### 📝 My Review\n- [ ] Posted to Amazon?\n\n### Second Item\n\n#### 📝 My Review\n**Rating:** 4\n**Title:** Real review\n**Review:** Body text.\n- [x] Posted to Amazon?\n",
        fm_extra
    )
}

#[test]
fn t31_t40_aligned_arrays_keep_empty_entries() {
    let note = two_item_note("brand: [\"\", \"Sony\"]\nprice: [\"$24.99\", \"$24.99\"]\nasin: [\"B0FIRST0001\", \"B0SECOND001\"]\nurl: [\"\", \"\"]\nreviewed: [false, true]\nrating: [\"\", \"4\"]\nhelpful_votes: [\"\", \"3\"]\ntone: [\"\", \"concise\"]\n");
    let p = notes::parse_note(&note, "", 0.0, &|_| None).unwrap().order;
    let items = p["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["asin"], "B0FIRST0001");
    assert_eq!(items[0]["helpfulVotes"], 0, "item 1 must not inherit item 2's votes");
    assert_eq!(items[0]["tone"], "");
    assert_eq!(items[0]["rating"], "");
    assert_eq!(items[0]["brand"], "");
    assert_eq!(items[1]["helpfulVotes"], 3);
    assert_eq!(items[1]["tone"], "concise");
    assert_eq!(items[1]["rating"], "4");
    assert_eq!(items[1]["brand"], "Sony");
}

#[test]
fn t56_bracket_inside_a_quoted_value() {
    let w = |asin: &str, brand: &str| json!({ "asin": asin, "name": "W", "brand": brand, "current_price": "$10.00", "link": "", "features": "- f", "image": "" });
    let note = notes::build_note(
        &order("111-2222222-3333333", json!([w("B0BRACKET1", "Foo]Bar"), w("B0BRACKET2", "Acme")])),
        &[],
        2,
        "amazon.com",
    );
    assert!(note.contains("brand: [\"Foo]Bar\", \"Acme\"]"));
    let p = notes::parse_note(&note, "", 0.0, &|_| None).unwrap().order;
    assert_eq!(p["items"][0]["brand"], "Foo]Bar");
    assert_eq!(p["items"][1]["brand"], "Acme");
    assert_eq!(notes::parse_array_field(&note, "brand"), vec!["Foo]Bar", "Acme"]);
    assert_eq!(notes::parse_array_field(&note, "asin"), vec!["B0BRACKET1", "B0BRACKET2"]);
}

#[test]
fn names_keep_their_quotes_and_signs() {
    for brand in ["Levi's", "Bob \"Bo\" & Co", r"Back\slash", "One, Two]", "'Tis", "- Dash", "Crème 📦"] {
        let mut first = widget("B0QUOTE001");
        first["brand"] = json!(brand);
        let note = notes::build_note(&order("9-1", json!([first, widget("B0QUOTE002")])), &[], 2, "amazon.com");
        for note in [note.clone(), note.replace('\n', "\r\n")] {
            let p = notes::parse_note(&note, "", 0.0, &|_| None).unwrap().order;
            assert_eq!(p["items"][0]["brand"], brand);
            assert_eq!(p["items"][1]["brand"], "Acme");
        }
    }
    // Written by hand, without quotes around the entries.
    assert_eq!(notes::parse_aligned_array("brand: [Levi's, Acme, 'It''s']\n", "brand"), ["Levi's", "Acme", "It's"]);
    assert_eq!(notes::parse_aligned_array("brand:\n- Levi's\n-\n- \"\"\n- Acme\nprice: []\n", "brand"), ["Levi's", "", "", "Acme"]);
    assert!(notes::parse_aligned_array("brand:\n- Acme\nprice: []\n", "price").is_empty());
}

#[test]
fn every_line_of_a_review_comes_back() {
    let note = notes::build_note(&order("9-2", json!([widget("B0LINES001"), widget("B0LINES002")])), &[], 2, "amazon.com");
    let texts = ["Good:\n- [ ] cheap\n- [x] light\nBad: nothing.", "--- Fit ---\nTight.\n--- Colour ---\nBlue.", "One.\n\nTwo -- three."];
    for note in [note.clone(), note.replace('\n', "\r\n")] {
        for text in texts {
            for (n, asin) in ["B0LINES001", "B0LINES002"].into_iter().enumerate() {
                let saved = notes::update_review_block(&note, asin, "A title", text, Some(4.0)).unwrap();
                for (saved, posted) in [(saved.clone(), false), (notes::set_checkbox(&saved, asin, true).0, true)] {
                    let items = notes::parse_note(&saved, "", 0.0, &|_| None).unwrap().order["items"].clone();
                    assert_eq!(items[n]["reviewText"], text);
                    assert_eq!(items[n]["draftRating"], "4");
                    assert_eq!(items[n]["posted"], posted);
                    assert_eq!((&items[1 - n]["reviewText"], &items[1 - n]["posted"]), (&json!(""), &json!(false)));
                    let review = notes::review_in_section(Layout::read(&saved).of(asin).unwrap());
                    assert_eq!(review, Some(("A title".into(), text.into())));
                }
            }
        }
        // A line that would read as another product, or as the end of this one, is changed.
        let text = "### Good\nLight.\n---\nCheap.\n#### 📝 My Review\n- [x] Posted to Amazon?\nLast.";
        let saved = notes::update_review_block(&note, "B0LINES001", "A title", text, None).unwrap();
        let items = notes::parse_note(&saved, "", 0.0, &|_| None).unwrap().order["items"].clone();
        assert_eq!(items[0]["reviewText"], "#### Good\nLight.\n- - -\nCheap.\n📝 My Review\n- Posted to Amazon?\nLast.");
        assert_eq!(items[0]["posted"], false);
        assert_eq!(items[1]["name"], "Widget B0LINES002");
        assert!(notes::update_review_block(&saved, "B0LINES002", "Second", "Words.", None).unwrap().contains("**Title:** Second"));
    }
}

#[test]
fn t37_guidance() {
    let g = notes::guidance_for("login-required");
    assert_eq!(g["message"], "Your Amazon session expired.");
    assert!(g["steps"].as_array().unwrap().len() >= 3);
    assert_eq!(notes::guidance_for("no-browser")["message"], "No Chromium-based browser found.");
    assert_eq!(notes::guidance_for("timeout — probably not logged in; run setup")["message"], "The sync browser didn't finish in time.");
    assert_eq!(notes::guidance_for("gemini-limit")["message"], "Daily Gemini request budget reached.");
    assert_eq!(notes::guidance_for("some exotic failure"), json!({ "message": "some exotic failure", "steps": [] }));
}

#[test]
fn v220_review_helpers() {
    assert_eq!(
        notes::without_placeholder("> *Write your review for this item below...*\n**Rating:** \n**Review:** hi"),
        "**Rating:** \n**Review:** hi"
    );
    assert_eq!(notes::own_review("**Rating:** \n**Review:** "), None);
    assert_eq!(notes::own_review("**Title:** Fine\n**Review:** ").as_deref(), Some("**Title:** Fine\n**Review:**"));
    assert_eq!(notes::safe_review_text("a\n  ----  \nb"), "a\n- - -\nb");
    let items = [json!({ "asin": "A" }), json!({ "asin": "A" }), json!({ "asin": "" }), json!({ "asin": "" })];
    assert_eq!(notes::dedupe_items_by_asin(&items, Some(&json!("x"))).len(), 3);
}

#[test]
fn t86_review_shapes_rotate_by_seed() {
    assert!(notes::REVIEW_SHAPES.len() >= 5);
    assert_eq!(notes::seed_from_string("B0AAAAAAA1"), notes::seed_from_string("B0AAAAAAA1"));
    let shapes: std::collections::HashSet<&str> =
        ["B0AAAAAAA1", "B0BBBBBBB2", "B0CCCCCCC3", "B0DDDDDDD4", "B0EEEEEEE5", "B0FFFFFFF6", "B0GGGGGGG7", "B0HHHHHHH8"]
            .iter()
            .map(|a| notes::shape_for_seed(notes::seed_from_string(a)))
            .collect();
    assert!(shapes.len() >= 3);
    let pool = ["a", "b", "c", "d"];
    assert_eq!(notes::pick_rotating(&pool, 3, 1), vec!["b", "c", "d"]);
    assert_eq!(notes::pick_rotating(&pool, 3, 3), vec!["d", "a", "b"]);
    assert_eq!(notes::pick_rotating(&["a"], 3, 7), vec!["a"]);
    assert!(notes::pick_rotating::<&str>(&[], 3, 7).is_empty());
}

// ---------------------------------------------------------------------------
// Config, hosts, browsers, notifications
// ---------------------------------------------------------------------------

#[test]
fn t79_config_and_data_dirs() {
    let vars = |k: &str| -> Option<String> {
        match k {
            "APPDATA" => Some(r"C:\Users\m\AppData\Roaming".into()),
            "LOCALAPPDATA" => Some(r"C:\Users\m\AppData\Local".into()),
            "XDG_CONFIG_HOME" => Some("/x/cfg".into()),
            "XDG_DATA_HOME" => Some("/x/data".into()),
            _ => None,
        }
    };
    let home = Path::new("/home/m");
    assert_eq!(
        config::default_config_path_with(true, &vars, home),
        Path::new(r"C:\Users\m\AppData\Roaming").join("amazon-order-sync").join("config.json")
    );
    assert_eq!(config::default_data_dir_with(true, &vars, home), Path::new(r"C:\Users\m\AppData\Local").join("amazon-order-sync"));
    assert_eq!(config::default_config_path_with(false, &vars, home), Path::new("/x/cfg").join("amazon-order-sync").join("config.json"));
    assert_eq!(config::default_data_dir_with(false, &vars, home), Path::new("/x/data").join("amazon-order-sync"));
    let none = |_: &str| None;
    assert!(config::default_config_path_with(true, &none, home).starts_with(home));
    assert!(config::default_data_dir_with(false, &none, home).starts_with(home));
}

#[test]
fn t25b_hosts() {
    assert!(http::is_allowed_host("localhost:4000", 4000));
    assert!(http::is_allowed_host("127.0.0.1:4000", 4000));
    assert!(!http::is_allowed_host("rebind.example:4000", 4000));
    assert!(!http::is_allowed_host("localhost:4001", 4000));
    assert!(!http::is_allowed_host("", 4000));
    assert!(http::is_allowed_origin(&format!("chrome-extension://{}", http::EXTENSION_ID), 4000));
    assert!(http::is_allowed_origin("http://localhost:4000", 4000));
    assert!(!http::is_allowed_origin("https://www.amazon.com", 4000));
    assert!(http::is_allowed_origin("", 4000));
}

#[test]
fn t19_t80_browser_autodetect() {
    let t = TempDir::new("browsers");
    let fake = fake_browser(t.path(), "fake", None);
    let none = |_: &str| None;
    let empty = std::ffi::OsStr::new("");
    assert_eq!(headless::find_browser_binary_with(&fake, empty, false, &none), Some(PathBuf::from(&fake)));
    assert_eq!(headless::find_browser_binary_with(&t.path().join("no-such-browser").to_string_lossy(), empty, false, &none), None);
    assert_eq!(headless::find_browser_binary_with("", empty, false, &none), None);

    let local = t.path().join("Local");
    let pf = t.path().join("ProgramFiles");
    let on_path = t.path().join("bin");
    std::fs::create_dir_all(local.join("BraveSoftware/Brave-Browser/Application")).unwrap();
    std::fs::create_dir_all(pf.join("Google/Chrome/Application")).unwrap();
    std::fs::create_dir_all(&on_path).unwrap();
    let brave = local.join("BraveSoftware").join("Brave-Browser").join("Application").join("brave.exe");
    let chrome = pf.join("Google").join("Chrome").join("Application").join("chrome.exe");
    let exe = |p: &Path| {
        std::fs::write(p, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    };
    exe(&chrome);
    let (l, p) = (local.to_string_lossy().into_owned(), pf.to_string_lossy().into_owned());
    let env = move |k: &str| -> Option<String> {
        match k {
            "LOCALAPPDATA" => Some(l.clone()),
            "ProgramFiles" => Some(p.clone()),
            _ => None,
        }
    };
    let cands = headless::windows_browser_candidates_with(&env);
    assert_eq!(cands[0], brave, "per-user Brave is probed first");
    assert!(cands.contains(&chrome));
    assert_eq!(headless::find_browser_binary_with("", empty, true, &env), Some(chrome.clone()));
    exe(&brave);
    assert_eq!(headless::find_browser_binary_with("", empty, true, &env), Some(brave.clone()));
    let path_chrome = on_path.join("chrome.exe");
    exe(&path_chrome);
    assert_eq!(headless::find_browser_binary_with("", on_path.as_os_str(), true, &env), Some(path_chrome));
    assert_eq!(headless::find_browser_binary_with("", empty, false, &env), None, "non-Windows never walks the install folders");
}

#[test]
fn t81_notification_buffer() {
    let _g = global();
    let start = logbuf::read_notifications(None)["next"].as_f64().unwrap();
    logbuf::push_notification("T1", "B1");
    logbuf::push_notification("T2", "B2");
    let fresh = logbuf::read_notifications(None);
    assert_eq!(fresh["items"], json!([]));
    assert_eq!(fresh["next"].as_f64().unwrap(), start + 2.0);
    let since = logbuf::read_notifications(Some(start));
    let titles: Vec<&str> = since["items"].as_array().unwrap().iter().map(|n| n["title"].as_str().unwrap()).collect();
    assert_eq!(titles, vec!["T1", "T2"]);
    assert_eq!(logbuf::read_notifications(Some(start + 1.0))["items"].as_array().unwrap().len(), 1);
    assert_eq!(logbuf::read_notifications(Some(start + 2.0))["items"], json!([]));
}

#[test]
fn t22_due_predicate() {
    let now = 1_800_000_000_000.0;
    let day = 86_400_000.0;
    assert!(headless::is_due(true, true, false, false, Some(now - 2.0 * day), day, now));
    assert!(!headless::is_due(true, true, false, false, Some(now - 3_600_000.0), day, now));
    assert!(headless::is_due(true, true, false, false, None, day, now));
    assert!(!headless::is_due(false, true, false, false, None, day, now));
    assert!(!headless::is_due(true, false, false, false, None, day, now));
    assert!(!headless::is_due(true, true, true, false, None, day, now));
    assert!(!headless::is_due(true, true, false, true, None, day, now), "a login block stops it");
}

// ---------------------------------------------------------------------------
// The store
// ---------------------------------------------------------------------------

#[test]
fn v220_rename_with_retry() {
    let t = TempDir::new("rename");
    let from = t.path().join("a.tmp");
    std::fs::write(&from, "x").unwrap();
    store::rename_with_retry(&from, &t.path().join("a.md"), 8).unwrap();
    assert_eq!(std::fs::read_to_string(t.path().join("a.md")).unwrap(), "x");
    let orphan = t.path().join("b.tmp");
    std::fs::write(&orphan, "y").unwrap();
    assert!(store::rename_with_retry(&orphan, &t.path().join("missing-dir").join("b.md"), 8).is_err());
    assert!(!orphan.exists(), "the temp file is removed after a failed rename");
}

#[test]
fn v220_backfill_dedupes_repeated_asins() {
    let t = TempDir::new("dedupe");
    let store = store_with(t.path(), json!({}));
    let mut p = json!({ "order_id": "222-0000000-0000001", "date": "2025-01-02", "items": [{ "asin": "B0DUPDUP01", "name": "Thing" }, { "asin": "B0DUPDUP01", "name": "Thing" }] });
    store.create_or_update_order(&mut p, false).unwrap();
    let md = std::fs::read_to_string(t.path().join("Orders/2025/01-January/Order-222-0000000-0000001.md")).unwrap();
    assert!(md.lines().any(|l| l == "asin: [\"B0DUPDUP01\"]"), "{}", md);
}

#[test]
fn v220_typed_review_survives_resync() {
    let t = TempDir::new("typed");
    let store = store_with(t.path(), json!({}));
    let payload = || {
        json!({ "order_id": "111-2223334-5556667", "date": "Ordered on March 3, 2026", "total": "$10", "status": "Delivered", "ship_to": "Alex Doe",
        "items": [{ "asin": "B0V220AAA1", "name": "Widget", "brand": "Acme", "current_price": "$5", "link": "", "features": "- f", "image": "" }] })
    };
    store.create_or_update_order(&mut payload(), true).unwrap();
    let file = t.path().join("Orders/2026/03-March/Order-111-2223334-5556667.md");
    let md = std::fs::read_to_string(&file)
        .unwrap()
        .replace("**Review:** \n- [ ] Posted to Amazon?", "**Review:** My own words about the widget.\n- [ ] Posted to Amazon?");
    std::fs::write(&file, &md).unwrap();
    assert_eq!(notes::parse_note(&md, "", 0.0, &|_| None).unwrap().order["items"][0]["hasDraft"], true);
    store.create_or_update_order(&mut payload(), true).unwrap();
    let md = std::fs::read_to_string(&file).unwrap();
    assert!(md.contains("My own words about the widget."));
    assert!(!md.contains("Write your review for this item below"), "the placeholder goes once there is text");
    let saved = notes::update_review_block(&md, "B0V220AAA1", "Good", "Pros: sturdy\n---\nCons: loud", None).unwrap();
    assert!(saved.contains("Pros: sturdy\n- - -\nCons: loud"));
    std::fs::write(&file, &saved).unwrap();
    store.create_or_update_order(&mut payload(), true).unwrap();
    assert!(std::fs::read_to_string(&file).unwrap().contains("Cons: loud"));
}

#[test]
fn words_typed_anywhere_in_the_review_survive_a_sync() {
    let t = TempDir::new("anywhere");
    let store = store_with(t.path(), json!({}));
    let hint = "> *Write your review for this item below...*\n";
    sync(&store, order("9-5", json!([widget("B0TYPED001")])));
    let file = store.find_order_file("9-5").unwrap();
    let empty = store::read_text(&file).unwrap();
    for (typed, rating, title, words) in [
        ("**Rating:** \n**Review:** \nMy words.\n\nMore.\n", "", "", "My words.\n\nMore."),
        ("My words.\nMore.\n**Rating:** \n**Review:** \n", "", "", "My words.\nMore."),
        ("My words.\n**Rating:** 4 stars\n**Review:** \n", "4", "", "My words."),
        ("**Rating:** 2\n**Title:** Mine\nMy words.\n**Review:** \n", "2", "Mine", "My words."),
        ("My words.\n", "", "", "My words."),
        ("**Title:** Mine\n**Review:** \n", "", "Mine", ""),
        ("**Title:** Mine\n**Review:** My words.\nMore: **bold**\n", "", "Mine", "My words.\nMore: **bold**"),
        ("**Rating:** 3 ★\n**Review:** \n", "3", "", ""),
    ] {
        for start in [hint, ""] {
            let note = empty.replace(notes::PLACEHOLDER, &format!("{}{}", start, typed.trim_end_matches('\n')));
            assert!(note != empty);
            for note in [note.clone(), note.replace('\n', "\r\n")] {
                store.overwrite(&file, &note).unwrap();
                // The second sync reads what the first one wrote.
                for _ in 0..2 {
                    sync(&store, order("9-5", json!([widget("B0TYPED001")])));
                    let p = notes::parse_note(&store::read_text(&file).unwrap(), "", 0.0, &|_| None).unwrap().order;
                    let item = &p["items"][0];
                    let kept = item["reviewText"].as_str().unwrap().replace('\r', "");
                    assert_eq!((kept.as_str(), item["reviewTitle"].as_str().unwrap()), (words, title), "{:?}", typed);
                    assert_eq!(item["draftRating"], rating, "{:?}", typed);
                }
            }
        }
    }
}

#[test]
fn t69_incremental_scan_cache() {
    let t = TempDir::new("inc");
    let store = store_with(t.path(), json!({}));
    for (id, asin, reviewed) in [
        ("111-1000000-0000001", "B0INCACHE1", true),
        ("111-1000000-0000002", "B0INCACHE2", true),
        ("111-1000000-0000003", "B0INCACHE3", false),
    ] {
        let mut w = widget(asin);
        if reviewed {
            w["is_reviewed"] = json!(true);
            w["review_title"] = json!("Original title");
            w["review_text"] = json!("Original body");
            w["review_rating"] = json!("5");
        }
        let mut p = order(id, json!([w]));
        store.process_payload(&mut p).unwrap();
    }
    assert_eq!(store.scan_notes().len(), 3);
    assert_eq!(store.last_scan_stats(), (3, 3));
    assert_eq!(store.scan_notes().len(), 3);
    assert_eq!(store.last_scan_stats(), (3, 0), "steady state re-parses nothing");
    let edited = t.path().join("Orders/2026/08-August/Order-111-1000000-0000002.md");
    let md = std::fs::read_to_string(&edited).unwrap();
    std::fs::write(&edited, md.replace("Original body", "Edited body, now longer")).unwrap();
    let third = store.scan_notes();
    assert_eq!(store.last_scan_stats(), (3, 1));
    let find = |id: &str| third.iter().find(|o| o["orderId"] == id).unwrap().clone();
    assert_eq!(find("111-1000000-0000002")["items"][0]["reviewText"], "Edited body, now longer");
    assert_eq!(find("111-1000000-0000001")["items"][0]["reviewText"], "Original body");
    std::fs::remove_file(t.path().join("Orders/2026/08-August/Order-111-1000000-0000003.md")).unwrap();
    let fourth = store.scan_notes();
    assert_eq!(fourth.len(), 2);
    assert_eq!(store.last_scan_stats(), (2, 0));
}

#[test]
fn note_lookups_follow_edits_moves_and_deletions() {
    let t = TempDir::new("lookup");
    let store = store_with(t.path(), json!({}));
    for (id, asins) in [("1-1", ["B0LOOKUP01", "B0LOOKUP02"]), ("1-2", ["B0LOOKUP02", "B0LOOKUP03"])] {
        sync(&store, order(id, json!(asins.map(widget))));
    }
    let august = t.path().join("Orders/2026/08-August");
    let (first, second) = (august.join("Order-1-1.md"), august.join("Order-1-2.md"));
    let names = |asin: &str| store.notes_with_asin(asin).iter().map(|f| store::file_name_str(f)).collect::<Vec<_>>();
    assert_eq!(names("B0LOOKUP01"), ["Order-1-1.md"]);
    assert_eq!(names("B0LOOKUP02"), ["Order-1-1.md", "Order-1-2.md"]);
    assert_eq!(names("B0LOOKUP0"), [""; 0], "part of a number is not a match");
    assert_eq!(store.find_order_file("1-1").as_deref(), Some(first.as_path()));
    assert_eq!(store.find_order_file("1-9"), None);

    // An edit outside the app, in either list style, is seen on the next lookup.
    let text = std::fs::read_to_string(&first).unwrap();
    std::fs::write(&first, text.replace("B0LOOKUP01", "B0EDITED0001")).unwrap();
    assert_eq!((names("B0LOOKUP01").len(), names("B0EDITED0001").len()), (0, 1));
    let block = js::replace_str(js::re(r"^asin: .*$", "m"), &text, false, "asin:\n  - B0BLOCK001");
    std::fs::write(&first, &block).unwrap();
    assert_eq!(names("B0BLOCK001"), ["Order-1-1.md"]);
    // So is one the app makes.
    store.overwrite(&first, &text).unwrap();
    assert_eq!(names("B0LOOKUP01"), ["Order-1-1.md"]);

    // Moved, copied in, then deleted.
    let moved = t.path().join("Orders/Order-1-1.md");
    std::fs::rename(&first, &moved).unwrap();
    assert_eq!(store.find_order_file("1-1").as_deref(), Some(moved.as_path()));
    assert_eq!(store.find_latest_note_with_asin("B0LOOKUP01").unwrap().0, moved);
    std::fs::write(t.path().join("Orders/My note.md"), &text).unwrap();
    assert_eq!(names("B0LOOKUP01").len(), 2, "a note under any name counts");
    std::fs::remove_file(&second).unwrap();
    assert_eq!(store.find_order_file("1-2"), None);
    assert_eq!(names("B0LOOKUP03"), [""; 0]);
}

/// Folders are remembered only after they were left alone for 2 seconds.
fn let_folders_settle() {
    std::thread::sleep(Duration::from_millis(2_100));
}

#[test]
fn an_order_lookup_always_agrees_with_a_full_walk() {
    let t = TempDir::new("finder");
    let store = store_with(t.path(), json!({}));
    let orders = t.path().join("Orders");
    let month = |n: usize| orders.join(format!("{}/{:02}-Month", 2020 + n / 12, n % 12 + 1));
    let note = |dir: &Path, id: usize| dir.join(format!("Order-{}.md", id));
    let put = |file: &Path| {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "x").unwrap();
    };
    for id in 0..72 {
        put(&note(&month(id % 24), id));
    }
    put(&orders.join("assets/B0FINDER01.jpg"));
    // The order that a step is about comes first: a lookup that lists a folder forgets it.
    let agree = |step: &str, about: usize| {
        let all = store.walk_orders();
        for id in [about].into_iter().chain(0..18).chain([33, 34, 40, 64]).chain(240..247) {
            let name = format!("Order-{}.md", id);
            let first = all.iter().find(|f| f.file_name().unwrap() == name.as_str());
            assert_eq!(store.find_order_file(&id.to_string()).as_ref(), first, "{}, order {}", step, id);
        }
    };
    let find = |id: usize| store.find_order_file(&id.to_string());
    let remember = || {
        let_folders_settle();
        store.finder.listed.store(0, Ordering::SeqCst);
        assert_eq!(find(999), None);
        let all = store.finder.listed.swap(0, Ordering::SeqCst);
        assert_eq!(find(999), None);
        // On Windows only the top folder and the two years are listed again.
        assert_eq!(store.finder.listed.load(Ordering::SeqCst), if cfg!(windows) { 3 } else { all });
    };

    // A folder that changed a moment ago is listed each time, because the next change could get
    // the same time. A busy computer gets several tries to do this within the 2 seconds.
    remember();
    #[cfg(windows)]
    assert!((0..20).any(|_| {
        put(&month(20).join("passing.txt"));
        std::fs::remove_file(month(20).join("passing.txt")).unwrap();
        let changed = std::time::Instant::now();
        assert_eq!(find(999), None);
        store.finder.listed.store(0, Ordering::SeqCst);
        assert_eq!(find(999), None);
        let listed = store.finder.listed.load(Ordering::SeqCst);
        let in_time = changed.elapsed() < Duration::from_millis(1_500);
        assert!(!in_time || listed == 4, "{} folders listed", listed);
        in_time
    }));

    // Each change goes to a folder that was remembered until now.
    remember();
    std::fs::rename(note(&month(0), 0), note(&month(1), 0)).unwrap();
    agree("a note moved to another month", 0);
    std::fs::remove_file(note(&month(2), 2)).unwrap();
    agree("a note deleted", 2);
    put(&note(&month(4), 3));
    agree("a second copy in a later month", 3);
    put(&note(&month(5), 6));
    agree("a second copy in an earlier month", 6);
    std::fs::rename(note(&month(7), 7), note(&month(7), 240)).unwrap();
    agree("a note given another order's name", 240);
    put(&note(&month(8).join("from the other computer"), 241));
    agree("a new folder inside a month", 241);
    std::fs::rename(month(9), month(8).join("moved")).unwrap();
    agree("a month moved into another", 9);
    std::fs::rename(month(10), orders.join("2020/October")).unwrap();
    agree("a month renamed", 10);
    std::fs::remove_dir_all(month(11)).unwrap();
    agree("a month deleted", 11);
    put(&note(&orders.join("2031/01-Month"), 242));
    agree("a new year", 242);
    std::fs::remove_file(note(&month(12), 12)).unwrap();
    std::fs::create_dir(note(&month(12), 12)).unwrap();
    agree("a folder named like a note", 12);
    put(&note(&note(&month(12), 12), 243));
    agree("a note in that folder", 243);
    put(&month(13).join("ORDER-244.MD"));
    agree("a name in capitals", 244);

    // The same again, with each folder's date put back as copy programs do.
    std::fs::remove_dir_all(orders.join("2031")).unwrap();
    std::fs::remove_dir_all(month(8)).unwrap();
    std::fs::remove_dir_all(note(&month(12), 12)).unwrap();
    remember();
    let quietly = |dir: PathBuf, change: &dyn Fn(&Path)| {
        let date = std::fs::metadata(&dir).unwrap().modified().unwrap();
        change(&dir);
        set_date(&dir, date);
        assert_eq!(std::fs::metadata(&dir).unwrap().modified().unwrap(), date);
    };
    quietly(month(14), &|dir| put(&note(&dir.join("copy"), 245)));
    agree("a new folder, date put back", 245);
    quietly(month(15), &|dir| std::fs::rename(month(16), dir.join("moved")).unwrap());
    agree("a month moved in, date put back", 16);
    quietly(month(17), &|dir| put(&note(dir, 246)));
    agree("a new note, date put back", 246);
}

/// A program can set back even the time that shows a change. That hides a note for a few seconds.
#[cfg(windows)]
#[test]
fn a_folder_is_remembered_for_a_short_time_only() {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FileBasicInfo, GetFileInformationByHandleEx, SetFileInformationByHandle, FILE_BASIC_INFO,
    };
    let t = TempDir::new("setback");
    let store = store_with(t.path(), json!({}));
    let month = t.path().join("Orders/2026/08-August");
    std::fs::create_dir_all(&month).unwrap();
    let_folders_settle();
    assert_eq!(store.find_order_file("6-1"), None);
    // FILE_READ_ATTRIBUTES and FILE_WRITE_ATTRIBUTES, and FILE_FLAG_BACKUP_SEMANTICS.
    let folder = std::fs::File::options().access_mode(0x180).custom_flags(0x0200_0000).open(&month).unwrap();
    let size = size_of::<FILE_BASIC_INFO>() as u32;
    // SAFETY: the struct holds plain numbers, for which zero is a valid value.
    let mut times: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: the handle stays open, and Windows gets a live struct of this type with its size.
    assert_ne!(unsafe { GetFileInformationByHandleEx(folder.as_raw_handle(), FileBasicInfo, (&raw mut times).cast(), size) }, 0);
    let note = month.join("restored/Order-6-1.md");
    std::fs::create_dir_all(note.parent().unwrap()).unwrap();
    let item = || json!([widget("B0SETBACK1")]);
    std::fs::write(&note, notes::build_note(&order("6-1", item()), &[], 3, "amazon.com")).unwrap();
    // SAFETY: as above.
    assert_ne!(unsafe { SetFileInformationByHandle(folder.as_raw_handle(), FileBasicInfo, (&raw const times).cast(), size) }, 0);
    drop(folder);
    assert_eq!(store.find_order_file("6-1"), None, "without this the test shows nothing");
    // Right before a note is written, only the disk counts.
    let csv = "Order ID,Order Date,ASIN,Product Name\n6-1,2026-08-01T10:00:00Z,B0SETBACK1,Lamp\n";
    let done = backfill::import_files(&store, &[backfill::CsvFile { name: "a.csv".into(), content: csv.into() }]);
    assert_eq!((&done["imported_orders"], &done["skipped_existing"], &done["errors"]), (&json!(0), &json!(1), &json!([])));
    assert_eq!(store.create_order(&mut order("6-1", item())), Ok(false));
    assert_eq!(store.walk_orders(), std::slice::from_ref(&note));
    store.finder.age(Duration::from_secs(10));
    assert_eq!(store.find_order_file("6-1").as_ref(), Some(&note));
    // A sync moves the note it finds, and does not write a second one.
    sync(&store, order("6-1", item()));
    assert_eq!(store.walk_orders(), [month.join("Order-6-1.md")]);
}

/// Set a folder's modified date, as a program that copies folders with their dates does.
fn set_date(dir: &Path, date: std::time::SystemTime) {
    let mut open = std::fs::File::options();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_WRITE_ATTRIBUTES, and FILE_FLAG_BACKUP_SEMANTICS, without which Windows opens no folder.
        open.access_mode(0x100).custom_flags(0x0200_0000);
    }
    #[cfg(unix)]
    open.read(true);
    open.open(dir).unwrap().set_modified(date).unwrap();
}

#[test]
fn a_change_during_other_lookups_is_found() {
    let t = TempDir::new("busy");
    let store = Arc::new(store_with(t.path(), json!({})));
    let months: Vec<PathBuf> = (0..40).map(|n| t.path().join(format!("Orders/2026/{}", n))).collect();
    for month in &months {
        std::fs::create_dir_all(month).unwrap();
    }
    let_folders_settle();
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let lookups: Vec<_> = (0..2)
        .map(|_| {
            let (store, done) = (Arc::clone(&store), Arc::clone(&done));
            std::thread::spawn(move || {
                while !done.load(Ordering::SeqCst) {
                    assert_eq!(store.find_order_file("none"), None);
                }
            })
        })
        .collect();
    // Each month changes for the first time while the others may be listing it.
    for (n, month) in months.iter().enumerate() {
        let file = month.join("new").join(format!("Order-{}.md", n));
        std::fs::create_dir(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "x").unwrap();
        assert_eq!(store.find_order_file(&n.to_string()), Some(file));
    }
    done.store(true, Ordering::SeqCst);
    lookups.into_iter().for_each(|l| l.join().unwrap());
}

/// Write a note's copy at `path`, with a review in it.
fn copy_with_review(from: &Path, path: &Path, asin: &str, review: &str) {
    let note = notes::update_review_block(&std::fs::read_to_string(from).unwrap(), asin, "Mine", review, Some(2.0)).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, note).unwrap();
}

#[test]
fn a_sync_never_replaces_another_copy_of_a_note() {
    let t = TempDir::new("copies");
    let store = store_with(t.path(), json!({}));
    let asin = "B0COPIES01";
    let undated = |id: &str| {
        let mut o = order(id, json!([widget(asin)]));
        o["date"] = json!("");
        o
    };
    // Synced without a date, looked up, then another computer files its copy under the month.
    sync(&store, undated("4-1"));
    let old = t.path().join("Orders/Order-4-1.md");
    assert_eq!(store.find_order_file("4-1").as_deref(), Some(old.as_path()));
    let newer = t.path().join("Orders/2026/08-August/Order-4-1.md");
    copy_with_review(&old, &newer, asin, "Written on the other computer.");
    let before = std::fs::read_to_string(&old).unwrap();
    sync(&store, order("4-1", json!([widget(asin)])));
    assert!(std::fs::read_to_string(&newer).unwrap().contains("Written on the other computer."));
    assert_eq!(std::fs::read_to_string(&old).unwrap(), before, "the other copy stays as it was");

    // The same when the folder that comes first holds the old copy.
    let first = t.path().join("Orders/2025/12-December/Order-4-2.md");
    sync(&store, undated("4-2"));
    std::fs::create_dir_all(first.parent().unwrap()).unwrap();
    std::fs::rename(t.path().join("Orders/Order-4-2.md"), &first).unwrap();
    let newer = t.path().join("Orders/2026/08-August/Order-4-2.md");
    copy_with_review(&first, &newer, asin, "Written on the other computer.");
    sync(&store, order("4-2", json!([widget(asin)])));
    assert!(std::fs::read_to_string(&newer).unwrap().contains("Written on the other computer."));
    assert!(first.is_file());
}

#[test]
fn edits_go_to_the_notes_as_they_are_on_disk() {
    let t = TempDir::new("ondisk");
    let store = store_with(t.path(), json!({}));
    let mut undated = order("3-1", json!([widget("B0ONDISK01")]));
    undated["date"] = json!("");
    sync(&store, undated);
    let old = store.find_order_file("3-1").unwrap();
    let newer = t.path().join("Orders/2026/08-August/Order-3-1.md");
    copy_with_review(&old, &newer, "B0ONDISK01", "Restored from a backup.");
    let (file, content) = store.review_note("B0ONDISK01", Some(&json!("3-1"))).unwrap();
    assert_eq!(file, newer, "an edit goes to the copy that the review form reads");
    assert!(content.contains("Restored from a backup."));

    // A note whose size and time stay the same while its words change.
    sync(&store, order("3-2", json!([widget("B0ONDISK02")])));
    sync(&store, order("3-3", json!([widget("B0ONDISK03")])));
    let (second, third) = (store.find_order_file("3-2").unwrap(), store.find_order_file("3-3").unwrap());
    let set_time = |f: &Path, secs: u64| {
        let time = std::time::UNIX_EPOCH + Duration::from_secs(secs);
        std::fs::OpenOptions::new().write(true).open(f).unwrap().set_modified(time).unwrap();
    };
    set_time(&second, 1_700_000_000);
    set_time(&third, 1_700_000_100);
    assert_eq!(store.find_latest_note_with_asin("B0ONDISK02").unwrap().0, second);
    std::fs::write(&third, std::fs::read_to_string(&third).unwrap().replace("B0ONDISK03", "B0ONDISK02")).unwrap();
    set_time(&third, 1_700_000_100);
    assert_eq!(store.find_latest_note_with_asin("B0ONDISK02").unwrap().0, third);
}

#[test]
fn a_note_edited_while_a_draft_is_written_keeps_the_edit() {
    let t = TempDir::new("meanwhile");
    let bare = store_with(t.path(), json!({}));
    let items = json!([widget("B0MEANWH01"), widget("B0MEANWH02")]);
    sync(&bare, order("2-1", items.clone()));
    let file = bare.find_order_file("2-1").unwrap();
    // While Gemini answers, the owner saves a review of the second item.
    let words = Arc::new(Mutex::new("Saved during the sync."));
    let (note, own) = (file.clone(), Arc::clone(&words));
    let mock = Mock::new(move |_, _, _| {
        let text = std::fs::read_to_string(&note).unwrap();
        let own = *own.lock().unwrap();
        std::fs::write(&note, notes::update_review_block(&text, "B0MEANWH02", "Mine", own, Some(2.0)).unwrap()).unwrap();
        draft_reply("T", "B")
    });
    let mut store = store_with(t.path(), json!({ "geminiApiKey": "fake-key" }));
    store.gemini_endpoint = endpoint(&mock.url);
    sync(&store, order("2-1", items));
    assert!(mock.count() > 0);
    assert!(std::fs::read_to_string(&file).unwrap().contains("Saved during the sync."));

    *words.lock().unwrap() = "Saved during a regenerate.";
    http::regenerate(&store, &json!({ "asin": "B0MEANWH01", "orderId": "2-1", "rating": 1 })).unwrap();
    let after = std::fs::read_to_string(&file).unwrap();
    assert!(after.contains("Saved during a regenerate.") && after.contains("**Rating:** 1\n**Title:** T\n**Review:** B"), "{}", after);
}

/// The app's web server on a free port, without the parts that need a browser.
struct Site {
    app: Arc<http::App>,
    server: Arc<tiny_http::Server>,
    url: String,
    /// One for all requests, so that they share a connection.
    agent: ureq::Agent,
}

impl Site {
    fn new(dir: &Path, extra: Value) -> Site {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let port = server.server_addr().to_ip().unwrap().port();
        let app = Arc::new(http::App {
            store: Arc::new(store_with(dir, extra)),
            headless: Headless::new_for_tests(dir.to_path_buf(), false, "", false, dir.join("profile")),
            port,
            bound_port: std::sync::atomic::AtomicU16::new(port),
            on_shutdown: Arc::new(|| {}),
        });
        let (a, s) = (Arc::clone(&app), Arc::clone(&server));
        std::thread::spawn(move || http::serve(a, s));
        Site { app, server, url: format!("http://127.0.0.1:{}", port), agent: store::agent(Duration::from_secs(30)) }
    }
    fn get(&self, path: &str) -> Value {
        js::json_parse(&self.agent.get(&format!("{}{}", self.url, path)).call().unwrap().into_string().unwrap()).unwrap()
    }
    fn post(&self, path: &str, body: Value) -> u16 {
        self.answer(path, body).0
    }
    /// The status, and the reason when it is no success.
    fn answer(&self, path: &str, body: Value) -> (u16, String) {
        let reply = match self.agent.post(&format!("{}{}", self.url, path)).send_string(&js::stringify(&body)) {
            Ok(reply) | Err(ureq::Error::Status(_, reply)) => reply,
            Err(e) => panic!("{}", e),
        };
        let status = reply.status();
        let body = js::json_parse(&reply.into_string().unwrap()).unwrap_or(Value::Null);
        (status, body["error"].as_str().unwrap_or("").to_string())
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        self.server.unblock();
    }
}

#[test]
fn a_saved_note_is_read_again_and_the_others_are_kept() {
    let t = TempDir::new("kept");
    let site = Site::new(t.path(), json!({}));
    let store = &site.app.store;
    for (id, asin) in [("7-1", "B0KEPT0001"), ("7-2", "B0KEPT0002"), ("7-3", "B0KEPT0001")] {
        assert_eq!(site.post("/api/sync", order(id, json!([widget(asin)]))), 200);
    }
    let items = || -> Vec<Value> {
        let mut orders = site.get("/api/orders")["orders"].as_array().unwrap().clone();
        orders.sort_by_key(|o| o["orderId"].as_str().unwrap().to_string());
        orders.iter().map(|o| o["items"][0].clone()).collect()
    };
    items();
    assert_eq!(store.last_scan_stats(), (3, 3));

    // Ticking the box changes neither the note's size nor, here, its time.
    let file = store.find_order_file("7-2").unwrap();
    let before = std::fs::metadata(&file).unwrap();
    assert_eq!(site.post("/api/mark-posted", json!({ "asin": "B0KEPT0002", "orderId": "7-2", "posted": true })), 200);
    std::fs::File::options().write(true).open(&file).unwrap().set_modified(before.modified().unwrap()).unwrap();
    assert_eq!(std::fs::metadata(&file).unwrap().len(), before.len());
    assert_eq!(items()[1]["posted"], true);
    assert_eq!(store.last_scan_stats(), (3, 1), "only the saved note is read again");

    // A picture that arrives later, or goes, shows in every note with that product.
    let picture = t.path().join("Orders/assets/B0KEPT0001.png");
    std::fs::create_dir_all(picture.parent().unwrap()).unwrap();
    std::fs::write(&picture, "x").unwrap();
    let images = |items: Vec<Value>| items.iter().map(|i| i["image"].clone()).collect::<Vec<_>>();
    assert_eq!(images(items()), [json!("assets/B0KEPT0001.png"), Value::Null, json!("assets/B0KEPT0001.png")]);
    std::fs::remove_file(&picture).unwrap();
    assert_eq!(images(items()), [Value::Null, Value::Null, Value::Null]);
    assert_eq!(store.last_scan_stats(), (3, 0));

    // A dismissed warning does not come back from the kept notes.
    for _ in 0..2 {
        site.app.headless.record_missing_sighting("B0KEPT0002", "Widget");
    }
    assert_eq!(items()[1]["reviewMissing"], true);
    assert_eq!(site.post("/api/dismiss-missing", json!({ "asin": "B0KEPT0002" })), 200);
    assert_eq!(items()[1].get("reviewMissing"), None);
}

/// The note as an editor writes it back after a change to its properties: every entry of a list
/// on a line of its own, with quotes only where they are needed.
fn with_lists_on_lines(note: &str) -> String {
    let (head, rest) = note.split_once("\n---\n").unwrap();
    let mut out = String::new();
    for line in head.lines() {
        let Some((field, list)) = line.split_once(": [") else {
            out.push_str(&format!("{}\n", line.replace('"', "")));
            continue;
        };
        out.push_str(&format!("{}:\n", field));
        for entry in list.trim_end_matches(']').split(", ") {
            out.push_str(&format!("  - {}\n", if entry == "\"\"" { entry } else { entry.trim_matches('"') }));
        }
    }
    format!("{}---\n{}", out, rest)
}

#[test]
fn lists_that_an_editor_rewrote_are_read_and_kept() {
    let t = TempDir::new("lists");
    let site = Site::new(t.path(), json!({}));
    let store = &site.app.store;
    let (mut a, mut b) = (widget("B0LISTS001"), widget("B0LISTS002"));
    (a["review_rating"], a["helpful_votes"], a["brand"]) = (json!("5"), json!(3), json!("Levi's"));
    b["review_rating"] = json!("2");
    store.create_or_update_order(&mut order("9-3", json!([a, b])), false).unwrap();
    let file = store.find_order_file("9-3").unwrap();
    let text = store::read_text(&file).unwrap();
    let text = notes::update_review_block(&text, "B0LISTS002", "Mine", "My own words.", Some(2.0)).unwrap();
    let text = notes::set_frontmatter_array_value(&text, "tone", "B0LISTS002", "concise").unwrap();
    store.overwrite(&file, &text).unwrap();
    let whole = || {
        let mut order = site.get("/api/orders")["orders"][0].clone();
        order["modified"] = json!(0);
        order
    };
    let items = || whole()["items"].clone();
    let before = items();
    let whole_before = whole();
    assert_eq!((&before[0]["rating"], &before[0]["helpfulVotes"], &before[1]["tone"]), (&json!("5"), &json!(3), &json!("concise")));

    let rewritten = with_lists_on_lines(&text);
    assert!(rewritten.contains("\nrating:\n  - 5\n  - 2\n") && rewritten.contains("\ntone:\n  - \"\"\n  - concise\n"), "{}", rewritten);
    store.overwrite(&file, &rewritten).unwrap();
    assert_eq!(whole(), whole_before);
    assert_eq!(http::find_review(store, "B0LISTS002").status, 200);

    // A new value for one product replaces the whole list and keeps the other product's value.
    assert_eq!(site.post("/api/review-check-result", json!({ "asin": "B0LISTS002", "reviewed": false, "helpful_votes": 8 })), 200);
    let text = store::read_text(&file).unwrap();
    assert!(text.contains("\nhelpful_votes: [\"3\", \"8\"]\ntone:\n  - \"\"\n"), "{}", text);

    // A sync does not name stars, votes or tones, and keeps those of the note.
    store.create_or_update_order(&mut order("9-3", json!([widget("B0LISTS001"), widget("B0LISTS002")])), false).unwrap();
    let after = items();
    for (n, votes) in [(0, 3), (1, 8)] {
        assert_eq!((&after[n]["rating"], &after[n]["tone"]), (&before[n]["rating"], &before[n]["tone"]));
        assert_eq!(after[n]["helpfulVotes"], votes);
    }
}

#[test]
fn a_sync_keeps_words_in_a_note_that_was_edited() {
    let t = TempDir::new("edited");
    let store = store_with(t.path(), json!({}));
    // Products whose number is only in the link.
    let products = || {
        let (mut a, mut b) = (widget("B0EDITED01"), widget("B0EDITED02"));
        (a["name"], b["name"]) = (json!("Lamp"), json!("Bulb"));
        json!([a, b])
    };
    sync(&store, order("9-4", products()));
    let file = store.find_order_file("9-4").unwrap();
    let text = store::read_text(&file).unwrap();
    let text = notes::update_review_block(&text, "B0EDITED01", "First", "Words one.", Some(3.0)).unwrap();
    let text = notes::update_review_block(&text, "B0EDITED02", "Second", "Words two.\n\nAnd more.", None).unwrap();
    let text = notes::set_checkbox(&text, "B0EDITED01", true).0;
    let gone = |line: &str| js::replace_str(js::re(line, "gm"), &text, true, "");
    let link = gone(r"^\[.*review/create-review.*\n");
    let both = js::replace_str(js::re(r"^- \[.*\n", "gm"), &link, true, "");
    for (what, edited, first_is_posted) in [
        ("nothing", text.clone(), true),
        ("the link to Amazon", link, true),
        ("the box to tick", gone(r"^- \[.*\n"), false),
        ("both", both, false),
        ("the box, not its words", text.replace("- [x] ", "").replace("- [ ] ", ""), false),
        ("the heading above the products", gone(r"^## .*Items\n"), true),
    ] {
        assert!(what == "nothing" || edited != text, "{}", what);
        for edited in [edited.clone(), edited.replace('\n', "\r\n")] {
            // Marking the second product as posted finds it, and changes nothing else.
            let posted = notes::set_checkbox(&edited, "B0EDITED02", true).0;
            let items = |note: &str| notes::parse_note(note, "", 0.0, &|_| None).unwrap().order["items"].clone();
            let mut expected = items(&edited);
            expected[1]["posted"] = json!(true);
            assert_eq!(items(&posted), expected, "without {}", what);
            assert!(!notes::set_checkbox(&posted, "B0EDITED02", true).1, "without {}", what);

            store.overwrite(&file, &edited).unwrap();
            sync(&store, order("9-4", products()));
            let p = notes::parse_note(&store::read_text(&file).unwrap(), "", 0.0, &|_| None).unwrap().order;
            let (a, b) = (&p["items"][0], &p["items"][1]);
            assert_eq!((&a["reviewTitle"], &a["reviewText"]), (&json!("First"), &json!("Words one.")), "without {}", what);
            assert_eq!((&a["draftRating"], &a["posted"]), (&json!("3"), &json!(first_is_posted)), "without {}", what);
            let words = b["reviewText"].as_str().unwrap().replace('\r', "");
            assert_eq!((&b["reviewTitle"], words.as_str()), (&json!("Second"), "Words two.\n\nAnd more."), "without {}", what);
        }
    }
}

#[test]
fn an_import_leaves_known_orders_alone() {
    let t = TempDir::new("import");
    let store = store_with(t.path(), json!({}));
    let mut undated = order("9-1", json!([widget("B0IMPORT01")]));
    undated["date"] = json!("");
    sync(&store, undated);
    let known = note_text(&store, "9-1");
    let csv = "Order ID,Order Date,Product Name,ASIN,Unit Price\n9-1,2023-05-01,Old,B0IMPORT01,1\n9-2,2023-05-02,New,B0IMPORT02,2\n9-2,2023-05-02,Other,B0IMPORT03,3\n";
    let import = || backfill::import_files(&store, &[backfill::CsvFile { name: "a.csv".into(), content: csv.into() }]);
    let first = import();
    assert_eq!(
        (&first["imported_orders"], &first["imported_items"], &first["skipped_existing"]),
        (&json!(1), &json!(2), &json!(1)),
        "{}",
        first
    );
    assert_eq!(note_text(&store, "9-1"), known);
    let new = t.path().join("Orders/2023/05-May/Order-9-2.md");
    assert!(new.is_file());
    copy_with_review(&new, &new, "B0IMPORT02", "Written after the import.");
    assert_eq!(import()["skipped_existing"], 2);
    assert!(note_text(&store, "9-2").contains("Written after the import."));
    assert_eq!(store.walk_orders().len(), 2);
}

#[test]
fn a_regenerated_draft_leaves_words_written_meanwhile() {
    let t = TempDir::new("regen");
    let bare = store_with(t.path(), json!({}));
    sync(&bare, order("2-2", json!([widget("B0REGEN001")])));
    let file = bare.find_order_file("2-2").unwrap();
    let note = file.clone();
    let mock = Mock::new(move |n, _, _| {
        if n == 0 {
            let text = std::fs::read_to_string(&note).unwrap();
            std::fs::write(&note, notes::update_review_block(&text, "B0REGEN001", "Mine", "My own words.", None).unwrap()).unwrap();
        }
        draft_reply("T", "From Gemini.")
    });
    let mut store = store_with(t.path(), json!({ "geminiApiKey": "fake-key" }));
    store.gemini_endpoint = endpoint(&mock.url);
    let regenerate = || http::regenerate(&store, &json!({ "asin": "B0REGEN001", "orderId": "2-2", "rating": 3 })).unwrap();
    let reply = regenerate();
    assert_eq!(reply.status, 409);
    assert!(String::from_utf8_lossy(&reply.body).contains("changed while the draft was being written"));
    assert!(std::fs::read_to_string(&file).unwrap().contains("**Review:** My own words."));
    assert_eq!(regenerate().status, 200, "asked again, it replaces them");
    assert!(std::fs::read_to_string(&file).unwrap().contains("**Review:** From Gemini."));
}

/// A note that another program has open and is changing when the sync comes back to it.
#[cfg(windows)]
#[test]
fn a_note_that_cannot_be_read_again_is_not_overwritten() {
    use std::os::windows::fs::OpenOptionsExt;
    let t = TempDir::new("held");
    let bare = store_with(t.path(), json!({}));
    sync(&bare, order("2-3", json!([widget("B0HELD0001")])));
    let file = bare.find_order_file("2-3").unwrap();
    let held = Arc::new(Mutex::new(None));
    let (note, hold) = (file.clone(), Arc::clone(&held));
    let mock = Mock::new(move |_, _, _| {
        let text = std::fs::read_to_string(&note).unwrap();
        let own = notes::update_review_block(&text, "B0HELD0001", "Mine", "Typed in an editor.", None).unwrap();
        std::fs::write(&note, own).unwrap();
        *hold.lock().unwrap() = Some(std::fs::File::options().read(true).share_mode(0).open(&note).unwrap());
        draft_reply("T", "From Gemini.")
    });
    let mut store = store_with(t.path(), json!({ "geminiApiKey": "fake-key" }));
    store.gemini_endpoint = endpoint(&mock.url);
    let let_go = {
        let held = Arc::clone(&held);
        std::thread::spawn(move || {
            while held.lock().unwrap().is_none() {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(500));
            *held.lock().unwrap() = None;
        })
    };
    assert!(store.process_payload(&mut order("2-3", json!([widget("B0HELD0001")]))).is_err());
    let_go.join().unwrap();
    assert!(std::fs::read_to_string(&file).unwrap().contains("Typed in an editor."));
    sync(&store, order("2-3", json!([widget("B0HELD0001")])));
    assert!(std::fs::read_to_string(&file).unwrap().contains("Typed in an editor."), "the next sync keeps it too");
}

#[test]
fn a_folder_named_like_a_note_does_not_stop_the_sync() {
    let t = TempDir::new("folder");
    let store = store_with(t.path(), json!({}));
    let mut undated = order("2-4", json!([widget("B0FOLDER01")]));
    undated["date"] = json!("");
    sync(&store, undated);
    let folder = t.path().join("Orders/2026/08-August/Order-2-4.md");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("keep.txt"), "x").unwrap();
    sync(&store, order("2-4", json!([widget("B0FOLDER01")])));
    assert!(note_text(&store, "2-4").contains("date: \"August 1, 2026\""), "the note is updated where it is");
    assert!(folder.join("keep.txt").is_file());
}

#[test]
fn changes_made_at_the_same_moment_all_stay() {
    let t = TempDir::new("together");
    let site = Site::new(t.path(), json!({}));
    let asins: Vec<String> = (0..6).map(|n| format!("B0TOGETH{:02}", n)).collect();
    let payload = order("5-1", json!(asins.iter().map(|a| widget(a)).collect::<Vec<_>>()));
    assert_eq!(site.post("/api/sync", payload.clone()), 200);
    for round in 0..8 {
        let words = format!("Round {}", round);
        std::thread::scope(|s| {
            for (n, asin) in asins.iter().enumerate() {
                let (site, words) = (&site, &words);
                s.spawn(move || match n {
                    0 => {
                        assert_eq!(site.post("/api/mark-posted", json!({ "asin": asin, "orderId": "5-1", "posted": round % 2 == 0 })), 200)
                    }
                    1 => assert_eq!(
                        site.post("/api/review-check-result", json!({ "asin": asin, "reviewed": true, "title": "T", "text": words })),
                        200
                    ),
                    _ => assert_eq!(
                        site.post("/api/save-review", json!({ "asin": asin, "orderId": "5-1", "title": "T", "text": words })),
                        200
                    ),
                });
            }
            s.spawn(|| assert_eq!(site.post("/api/sync", payload.clone()), 200));
        });
        let orders = site.get("/api/orders");
        let items = orders["orders"][0]["items"].as_array().unwrap();
        assert_eq!(items[0]["posted"], round % 2 == 0, "round {}", round);
        for item in &items[1..] {
            assert_eq!(item["reviewText"], words.as_str(), "{}, round {}", item["asin"], round);
        }
    }
}

#[test]
fn review_links_open_the_configured_store() {
    let t = TempDir::new("links");
    let site = Site::new(t.path(), json!({ "marketplace": "amazon.de" }));
    assert_eq!(site.post("/api/sync", order("9-5", json!([widget("B0LINKS001")]))), 200);
    assert!(note_text(&site.app.store, "9-5")
        .contains("[✍️ Leave a Review on Amazon](https://www.amazon.de/review/create-review?asin=B0LINKS001)"));
    assert_eq!(site.get("/api/orders")["marketplace"], "amazon.de");
    let site = Site::new(t.path(), json!({}));
    assert_eq!(site.get("/api/orders").get("marketplace"), None);
    // The next sync brings an earlier link up to date and keeps the note otherwise.
    assert_eq!(site.post("/api/sync", order("9-5", json!([widget("B0LINKS001")]))), 200);
    assert!(note_text(&site.app.store, "9-5").contains("(https://www.amazon.com/review/create-review?asin=B0LINKS001)"));
}

#[test]
fn t50_prune_vote_timestamps() {
    let t = TempDir::new("prune");
    let store = store_with(t.path(), json!({}));
    sync(&store, order("prune-order-1", json!([widget("B0PRUNE001")])));
    let h = Headless::new_for_tests(t.path().to_path_buf(), false, "", false, t.path().join("profile"));
    h.bump_vote_timestamps(&["B0PRUNE001".into(), "B0GONE0001".into()]);
    http::prune_vote_timestamps(&store, &h);
    let st = h.state();
    assert_eq!(st.vote_timestamps.iter().map(|(a, _)| a.as_str()).collect::<Vec<_>>(), vec!["B0PRUNE001"]);
    let on_disk = js::json_parse(&std::fs::read_to_string(t.path().join(".headless-sync.json")).unwrap()).unwrap();
    assert_eq!(on_disk["voteTimestamps"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["B0PRUNE001"]);
}

#[test]
fn t49_t58_download_image_guards() {
    let big = vec![1u8; 6 * 1024 * 1024];
    let png = vec![0x89u8, 0x50, 0x4e, 0x47, 1, 2, 3, 4];
    let png2 = png.clone();
    let mock = Mock::new(move |_, url, _| {
        let b = |ct: &str, d: Vec<u8>| Reply::Bytes(200, vec![("Content-Type", ct.to_string())], d);
        if url.starts_with("/html") {
            b("text/html", b"<html>not an image</html>".to_vec())
        } else if url.starts_with("/svg") {
            b("image/svg+xml", b"<svg/>".to_vec())
        } else if url.starts_with("/big") {
            b("image/png", big.clone())
        } else if url.starts_with("/stream") {
            Reply::Chunked(200, "image/jpeg", big.clone())
        } else if url.starts_with("/declared") {
            Reply::Bytes(200, vec![("Content-Type", "image/png".into()), ("X-Declared", "6291456".into())], png2.clone())
        } else {
            b("image/png; charset=binary", png2.clone())
        }
    });
    let t = TempDir::new("img");
    let store = store_with(t.path(), json!({}));
    let dl = |u: &str, asin: &str| store.download_image(Some(&json!(u)), Some(&json!(asin)));
    assert_eq!(dl("", "B0IMG0001X"), Some(json!("")));
    assert_eq!(dl("ftp://example.com/x.png", "B0IMG0001X"), Some(json!("ftp://example.com/x.png")));
    assert_eq!(store.download_image(None, Some(&json!("B0IMG0001X"))), None, "undefined stays undefined");
    assert_eq!(dl(&format!("{}/html/evil.jpg", mock.url), "B0IMGHTML1"), Some(Value::Null));
    assert_eq!(dl(&format!("{}/svg/x.svg", mock.url), "B0IMGSVG01"), Some(Value::Null));
    assert_eq!(dl(&format!("{}/big/big.jpg", mock.url), "B0IMGBIG01"), Some(Value::Null));
    assert_eq!(dl(&format!("{}/stream/s.jpg", mock.url), "B0IMGSTRM1"), Some(Value::Null));
    let assets = t.path().join("Orders").join("assets");
    assert_eq!(std::fs::read_dir(&assets).unwrap().count(), 0, "skipped downloads write nothing");
    assert_eq!(dl(&format!("{}/ok.jpg", mock.url), "B0IMGPNG01"), Some(json!("assets/B0IMGPNG01.png")));
    assert_eq!(std::fs::read(assets.join("B0IMGPNG01.png")).unwrap(), png);
    let before = mock.count();
    assert_eq!(dl(&format!("{}/ok.jpg", mock.url), "B0IMGPNG01"), Some(json!("assets/B0IMGPNG01.png")));
    assert_eq!(mock.count(), before, "a cached image is not fetched again");
}

#[test]
fn t58_declared_length_over_the_cap_is_skipped() {
    // A server that declares 6 MB but sends a small body: refused up front.
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        if let Ok((mut s, _)) = server.accept() {
            use std::io::Write;
            let mut buf = [0u8; 2048];
            let _ = std::io::Read::read(&mut s, &mut buf);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 6291456\r\n\r\n12345678");
        }
    });
    let t = TempDir::new("img58");
    let store = store_with(t.path(), json!({}));
    let r = store.download_image(Some(&json!(format!("http://127.0.0.1:{}/huge.jpg", port))), Some(&json!("B0IMGCL001")));
    assert_eq!(r, Some(Value::Null));
    assert_eq!(std::fs::read_dir(t.path().join("Orders").join("assets")).unwrap().count(), 0);
}

// ---------------------------------------------------------------------------
// Gemini
// ---------------------------------------------------------------------------

fn today() -> String {
    jsdate::local_date_key(jsdate::now_ms())
}

#[test]
fn t35_quota_persists_rolls_over_and_limits() {
    let _g = global();
    let t = TempDir::new("quota");
    let usage = t.path().join(".gemini-usage.json");
    gemini::record_attempt(t.path()).unwrap();
    let u = gemini::record_attempt(t.path()).unwrap();
    assert_eq!((u.used, u.day.clone()), (2, today()));
    assert_eq!(js::json_parse(&std::fs::read_to_string(&usage).unwrap()).unwrap(), json!({ "day": today(), "used": 2 }));
    std::fs::write(&usage, "{\"day\":\"2000-01-01\",\"used\":42}\n").unwrap();
    assert_eq!(gemini::load_usage(t.path()).used, 0, "a stale day resets");

    let never = Mock::new(|_, _, _| panic!("no request may be made at the limit"));
    std::fs::write(&usage, format!("{{\"day\":\"{}\",\"used\":5}}\n", today())).unwrap();
    let d = gen(&gcfg(t.path(), &never.url, 5), &item("Widget", None), 4.0);
    assert_eq!(d.title, json!("Good overall, one small gripe"));
    assert!(d.fallback);
    assert_eq!(gemini::load_usage(t.path()).used, 5, "a skipped call is not counted");

    let ok = Mock::new(|_, _, _| draft_reply("T", "Body"));
    std::fs::write(&usage, format!("{{\"day\":\"{}\",\"used\":80}}\n", today())).unwrap();
    gemini::reset_quota_log_marks();
    let c = log_cursor();
    let cfg = gcfg(t.path(), &ok.url, 100);
    for _ in 0..2 {
        let d = gen(&cfg, &item("Widget", None), 5.0);
        assert_eq!((d.title, d.text), (json!("T"), json!("Body")));
    }
    let warnings = logs_since(c).iter().filter(|l| l.contains(">=80%")).count();
    assert_eq!(warnings, 1, "one 80% warning per run");
    assert_eq!(gemini::load_usage(t.path()).used, 82, "each real attempt is counted");
}

#[test]
fn t46_429_then_200() {
    let t = TempDir::new("g429");
    let mock = Mock::new(|n, _, _| if n == 0 { json_reply(429, json!({})) } else { draft_reply("Retry Title", "Retry Body") });
    let d = gen(&gcfg(t.path(), &mock.url, 10), &item("Widget", None), 5.0);
    assert_eq!((d.title, d.text), (json!("Retry Title"), json!("Retry Body")));
    assert_eq!(mock.count(), 2);
    assert_eq!(gemini::load_usage(t.path()).used, 2, "the 429 and the 200 both count");
}

#[test]
fn the_gemini_key_is_sent_in_a_header_only() {
    let t = TempDir::new("gkey");
    let mock = Mock::new(|n, _, _| if n == 0 { json_reply(503, json!({})) } else { draft_reply("T", "B") });
    let mut cfg = gcfg(t.path(), &mock.url, 10);
    cfg.api_key = " fake-key ".into();
    gen(&cfg, &item("Widget", None), 5.0);
    assert_eq!(*mock.keys.lock().unwrap(), ["fake-key", "fake-key"], "a retry carries it too");
    for (url, body) in mock.calls.lock().unwrap().iter() {
        assert!(url.ends_with(":generateContent"), "{}", url);
        assert!(!body.contains("fake-key"));
    }
}

#[test]
fn t83_503_retries_and_400_fails_fast() {
    let t = TempDir::new("g503");
    let mock = Mock::new(|n, _, _| if n == 0 { json_reply(503, json!("overloaded")) } else { draft_reply("After 503", "Body") });
    let d = gen(&gcfg(t.path(), &mock.url, 10), &item("Widget", None), 5.0);
    assert_eq!(d.title, json!("After 503"));
    assert_eq!(mock.count(), 2);
    let bad = Mock::new(|_, _, _| json_reply(400, json!({ "error": { "message": "API key not valid" } })));
    let d = gen(&gcfg(t.path(), &bad.url, 10), &item("Widget", None), 5.0);
    assert_eq!(d.text, json!(""), "a 400 gives no draft");
    assert_eq!(bad.count(), 1, "a 400 is not retried");
}

#[test]
fn t87_timeout_aborts_and_retries() {
    let t = TempDir::new("gtimeout");
    let mock = Mock::new(|n, _, _| if n == 0 { Reply::Hang(Duration::from_secs(60)) } else { draft_reply("After hang", "B") });
    let mut cfg = gcfg(t.path(), &mock.url, 10);
    cfg.endpoint.timeout_ms = 1_500;
    let d = gen(&cfg, &item("W", Some("B0TIMEOUT1")), 5.0);
    assert_eq!((d.title, d.text), (json!("After hang"), json!("B")));
    assert_eq!(mock.count(), 2, "the timed-out request is retried once");
}

#[test]
fn t86_shape_reaches_the_prompt() {
    let t = TempDir::new("gshape");
    let mock = Mock::new(|_, _, _| draft_reply("T", "B"));
    let cfg = gcfg(t.path(), &mock.url, 100);
    let prompt = |m: &Mock, i: usize| -> String {
        let body = m.calls.lock().unwrap()[i].1.clone();
        js::json_parse(&body).unwrap()["contents"][0]["parts"][0]["text"].as_str().unwrap().to_string()
    };
    gen(&cfg, &item("W", Some("B0AAAAAAA1")), 5.0);
    let expected = notes::shape_for_seed(notes::seed_from_string("B0AAAAAAA1"));
    let p = prompt(&mock, 0);
    assert!(p.contains("# Shape for THIS review") && p.contains(expected));
    let mut seed = 0;
    while notes::shape_for_seed(seed) == expected {
        seed += 1;
    }
    gemini::generate_review(&cfg, &item("W", Some("B0AAAAAAA1")), Some(5.0), &[], "balanced", Some(seed), &Vec::new);
    let p = prompt(&mock, 1);
    assert!(p.contains(notes::shape_for_seed(seed)) && !p.contains(expected), "a seed override changes the shape");
}

#[test]
fn t84_resync_retries_over_placeholder_and_template() {
    let t = TempDir::new("resync");
    let mode = Arc::new(Mutex::new(("fail".to_string(), String::new())));
    let m2 = Arc::clone(&mode);
    let mock = Mock::new(move |_, _, _| {
        let m = m2.lock().unwrap();
        if m.0 == "fail" {
            json_reply(400, json!("bad"))
        } else {
            draft_reply(&m.1, &format!("AI body {}", m.1))
        }
    });
    let mut store = store_with(t.path(), json!({ "geminiApiKey": "fake-key", "geminiDailyLimit": 100 }));
    store.gemini_endpoint = endpoint(&mock.url);
    let id = "555-0000000-0000001";
    let payload = || order(id, json!([widget("B0RESYNC01")]));
    let set = |m: &str, title: &str| *mode.lock().unwrap() = (m.to_string(), title.to_string());

    sync(&store, payload());
    assert!(note_text(&store, id).contains("Write your review for this item below"), "a failure leaves the placeholder");
    set("ok", "First");
    sync(&store, payload());
    assert!(note_text(&store, id).contains("**Title:** First"), "re-sync drafted over the placeholder");
    let before = mock.count();
    set("ok", "Second");
    sync(&store, payload());
    assert_eq!(mock.count(), before, "an existing draft is kept without calling Gemini");
    assert!(note_text(&store, id).contains("**Title:** First"));

    let file = store.find_order_file(id).unwrap();
    let template = "**Rating:** 2\n**Title:** Good overall, one small gripe\n**Review:** Happy with it overall: it handles the main job well and feels well made. There is one small thing I would tweak, but it does not change my recommendation.";
    let content = std::fs::read_to_string(&file).unwrap();
    let content = js::replace_str(js::re(r"\*\*Title:\*\* First\n\*\*Review:\*\* AI body First", ""), &content, false, template);
    assert!(content.contains("Good overall, one small gripe"));
    std::fs::write(&file, content).unwrap();
    assert!(notes::is_template_draft(template));
    assert!(!notes::is_template_draft(&format!("{} Also the box was dented.", template)));
    set("fail", "");
    sync(&store, payload());
    assert!(note_text(&store, id).contains("Good overall, one small gripe"), "the template stays when the retry fails");
    set("ok", "Third");
    sync(&store, payload());
    let fin = note_text(&store, id);
    assert!(fin.contains("**Rating:** 2\n**Title:** Third"), "the owner's rating stays with the new draft");
    assert!(!fin.contains("Good overall, one small gripe"));
}

#[test]
fn t85_model_temperature_and_style_exemplars() {
    let t = TempDir::new("style");
    let mock = Mock::new(|n, _, _| if n == 0 { draft_reply("Draft T", "Draft body") } else { draft_reply("New T", "New body") });
    let mut store = store_with(
        t.path(),
        json!({ "geminiApiKey": "fake-key", "geminiDailyLimit": 100, "geminiModel": "gemini-test-model", "geminiTemperature": 0.4 }),
    );
    store.gemini_endpoint = endpoint(&mock.url);
    let long_body = "This is a posted review body with enough length to qualify as a voice sample. ".repeat(3).trim().to_string();
    let posted = |asin: &str, title: &str, text: &str| {
        let mut w = widget(asin);
        w["is_reviewed"] = json!(true);
        w["review_title"] = json!(title);
        w["review_text"] = json!(text);
        w["review_rating"] = json!("5");
        w
    };
    sync(
        &store,
        order(
            "555-0000000-0000011",
            json!([posted("B0STYLEAA1", "My posted title", &long_body), posted("B0STYLEBB2", "Short", "Too short."), widget("B0STYLECC3")]),
        ),
    );
    assert_eq!(store.style_exemplars_for(), vec![("My posted title".to_string(), long_body.clone())]);

    let before = mock.count();
    let d = store.generate_review(
        &ReviewItem {
            name: Some(json!("Another Widget")),
            brand: Some(json!("Acme")),
            features: Some(json!("- f")),
            asin: Some(json!("B0STYLEDD4")),
        },
        Some(4.0),
        &[],
        "balanced",
        None,
    );
    assert_eq!((d.title, d.text), (json!("New T"), json!("New body")));
    let (url, body) = mock.calls.lock().unwrap()[before].clone();
    assert!(url.contains("/models/gemini-test-model:generateContent"), "{}", url);
    let body = js::json_parse(&body).unwrap();
    assert_eq!(body["generationConfig"]["temperature"], json!(0.4));
    let prompt = body["contents"][0]["parts"][0]["text"].as_str().unwrap().to_string();
    assert!(prompt.contains("BEGIN MY PAST REVIEWS"));
    assert!(prompt.contains("My posted title") && prompt.contains(&long_body));
    assert!(!prompt.contains("Too short."));
    assert!(prompt.contains("# Variety (important)"));
    assert!(prompt.contains("\"One thing that could be better is\""));

    let mut plain = store_with(t.path(), json!({ "geminiApiKey": "fake-key", "styleExemplars": false }));
    plain.gemini_endpoint = endpoint(&mock.url);
    plain.generate_review(&ReviewItem { name: Some(json!("W")), ..Default::default() }, Some(5.0), &[], "balanced", None);
    let (url, body) = mock.calls.lock().unwrap().last().unwrap().clone();
    assert!(!body.contains("BEGIN MY PAST REVIEWS"));
    assert!(url.contains("/models/gemini-3.1-flash-lite:generateContent"));
}

#[test]
fn sync_drafts_leave_the_rating_to_the_owner() {
    let _g = global();
    let t = TempDir::new("unrated");
    let mock = Mock::new(|n, _, _| draft_reply(&format!("Title {}", n), &format!("Body {}", n)));
    let mut store = store_with(t.path(), json!({ "geminiApiKey": "fake-key", "geminiDailyLimit": 2 }));
    store.gemini_endpoint = endpoint(&mock.url);
    let prompt = |n: usize| {
        let body = js::json_parse(&mock.calls.lock().unwrap()[n].1).unwrap();
        body["contents"][0]["parts"][0]["text"].as_str().unwrap().to_string()
    };
    let sync_one = |id: &str, asin: &str| sync(&store, order(id, json!([widget(asin)])));

    sync_one("7-1", "B0UNRATED1");
    let note = note_text(&store, "7-1");
    assert!(note.contains("**Title:** Title 0\n**Review:** Body 0"), "{}", note);
    assert!(!note.contains("**Rating:**"), "{}", note);
    assert!(prompt(0).contains("\nRequested star rating: none yet."));
    assert!(!prompt(0).contains("still earns its rating"));

    // A rating typed into the empty review is the owner's: it is kept, and the draft is told.
    std::fs::create_dir_all(t.path().join("Orders/2026/08-August")).unwrap();
    let bare = store_with(t.path(), json!({}));
    sync(&bare, order("7-2", json!([widget("B0RATED001")])));
    let file = store.find_order_file("7-2").unwrap();
    let typed = std::fs::read_to_string(&file).unwrap().replace("**Rating:** \n", "**Rating:** 2\n");
    std::fs::write(&file, &typed).unwrap();
    sync(&bare, order("7-2", json!([widget("B0RATED001")])));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), typed, "kept without a key too");
    sync_one("7-2", "B0RATED001");
    assert!(note_text(&store, "7-2").contains("**Rating:** 2\n**Title:** Title 1"));
    assert!(prompt(1).contains("\nRequested star rating: 2 stars\n"));

    // At the daily limit there is no rating to pick a template by.
    sync_one("7-3", "B0UNRATED3");
    assert!(note_text(&store, "7-3").contains(notes::PLACEHOLDER));
    assert_eq!(mock.count(), 2);
}

fn offered(store: &Store, asin: &str) -> Value {
    let reply = http::find_review(store, asin);
    let body = js::json_parse(&String::from_utf8_lossy(&reply.body)).unwrap();
    assert_eq!(reply.status == 200, body.get("error").is_none());
    body
}

#[test]
fn an_unedited_draft_never_reaches_the_review_form() {
    let t = TempDir::new("unedited");
    let mock = Mock::new(|_, _, _| draft_reply("Quiet fan", "Quiet at night.\n\nThe cord is short."));
    let mut store = store_with(t.path(), json!({ "geminiApiKey": "fake-key", "geminiDailyLimit": 10 }));
    store.gemini_endpoint = endpoint(&mock.url);
    let untouched = json!({ "error": "This review still counts as unedited, so the form stays empty. Change at least one word in the dashboard, save it, then reload this page." });

    sync(&store, order("8-1", json!([widget("B0FILL0001")])));
    assert_eq!(offered(&store, "B0FILL0001"), untouched);
    assert_eq!(offered(&store, "B0FILL0009")["error"], "Review not found or not generated yet");

    // Saving it as it is, or with a rating and a title, is not an edit of the review.
    let file = store.find_order_file("8-1").unwrap();
    let generated = std::fs::read_to_string(&file).unwrap();
    let save = |text: &str| {
        let note = notes::update_review_block(&generated, "B0FILL0001", "My title", text, Some(3.0)).unwrap();
        store.overwrite(&file, &note).unwrap();
    };
    save("Quiet at night.\n\nThe cord is short.");
    assert_eq!(offered(&store, "B0FILL0001"), untouched);
    save("Quiet at night. The cord is too short for my desk.");
    let own = json!({ "title": "My title", "text": "Quiet at night. The cord is too short for my desk.", "rating": 3 });
    assert_eq!(offered(&store, "B0FILL0001"), own);
    // Editing the file by hand counts too, and leaves the stars alone when there is no rating.
    std::fs::write(&file, generated.replace("Quiet at night.", "Loud at night.")).unwrap();
    assert_eq!(offered(&store, "B0FILL0001")["rating"], "");

    // Nor is a template: they come from the app as well.
    let (title, text) = notes::fallback_review(5.0);
    let note = notes::update_review_block(&generated, "B0FILL0001", &title, &text, Some(5.0)).unwrap();
    store.overwrite(&file, &note).unwrap();
    assert_eq!(offered(&store, "B0FILL0001"), untouched);
}

#[test]
fn drafts_from_an_earlier_version_count_as_unedited_once() {
    let t = TempDir::new("earlier");
    let store = store_with(t.path(), json!({}));
    let record = t.path().join(".generated-drafts.json");
    let write = |id: &str, asin: &str, text: &str, posted: bool| {
        sync(&store, order(id, json!([widget(asin)])));
        let note = notes::update_review_block(&note_text(&store, id), asin, "T", text, Some(4.0)).unwrap();
        store.overwrite(&store.find_order_file(id).unwrap(), &notes::set_checkbox(&note, asin, posted).0).unwrap();
    };
    write("9-1", "B0EARLIER1", "Written by an earlier version.", false);
    write("9-2", "B0EARLIER2", "Already posted.", true);

    store.record_earlier_drafts();
    assert!(!record.exists(), "without a Gemini key every draft is the owner's");
    assert_eq!(offered(&store, "B0EARLIER1")["title"], "T");

    std::fs::write(t.path().join(".gemini-usage.json"), "{\"day\":\"2026-01-01\",\"used\":1}\n").unwrap();
    store.record_earlier_drafts();
    assert!(offered(&store, "B0EARLIER1")["error"].is_string());
    assert_eq!(offered(&store, "B0EARLIER2")["title"], "T");

    write("9-3", "B0EARLIER3", "My own words, after the update.", false);
    store.record_earlier_drafts();
    assert_eq!(offered(&store, "B0EARLIER3")["title"], "T", "only the first start looks back");
}

fn drafting_store(dir: &Path, mock: &Mock) -> Store {
    let mut store = store_with(dir, json!({ "geminiApiKey": "fake-key", "geminiDailyLimit": 50 }));
    store.gemini_endpoint = endpoint(&mock.url);
    store
}

#[test]
fn a_draft_that_cannot_be_recorded_is_not_written() {
    let _g = global();
    let t = TempDir::new("norecord");
    let mock = Mock::new(|n, _, _| draft_reply("T", &format!("Generated {}", n)));
    let store = drafting_store(t.path(), &mock);
    let record = t.path().join(".generated-drafts.json");
    // Nothing can be read from or written to a folder of that name, on any OS.
    std::fs::create_dir_all(&record).unwrap();
    let c = log_cursor();
    sync(&store, order("6-1", json!([widget("B0RECORD01")])));
    assert!(note_text(&store, "6-1").contains(notes::PLACEHOLDER));
    assert_eq!(mock.count(), 0, "no request is spent on it");
    assert!(logs_since(c).iter().any(|l| l.contains("B0RECORD01") && l.contains(".generated-drafts.json")), "and the log says why");

    let before = note_text(&store, "6-1");
    let reply = http::regenerate(&store, &json!({ "asin": "B0RECORD01", "rating": 4 })).unwrap();
    assert_eq!(reply.status, 500);
    assert!(String::from_utf8_lossy(&reply.body).contains(".generated-drafts.json"));
    assert_eq!(note_text(&store, "6-1"), before);

    // Once it can be written again, the next sync writes the draft.
    std::fs::remove_dir(&record).unwrap();
    sync(&store, order("6-1", json!([widget("B0RECORD01")])));
    assert!(note_text(&store, "6-1").contains("Generated 0"));
    assert!(offered(&store, "B0RECORD01")["error"].is_string());

    // Another program that lets it be read but not replaced.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&record).unwrap();
        sync(&store, order("6-2", json!([widget("B0RECORD02")])));
        assert!(note_text(&store, "6-2").contains(notes::PLACEHOLDER));
        assert!(store.draft_record().problem.is_some(), "the dashboard can say why");
        let spent = mock.count();
        sync(&store, order("6-2", json!([widget("B0RECORD02")])));
        assert_eq!(mock.count(), spent, "no more requests until it can be written");
        drop(held);
        sync(&store, order("6-2", json!([widget("B0RECORD02")])));
        assert!(note_text(&store, "6-2").contains("**Review:** Generated"));
        assert!(offered(&store, "B0RECORD02")["error"].is_string());
        assert_eq!(store.draft_record().problem, None);
    }
    let left: Vec<_> = std::fs::read_dir(t.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(!left.iter().any(|n| n.contains(".tmp-")), "{:?}", left);
}

#[test]
fn without_a_readable_record_no_draft_is_offered() {
    let t = TempDir::new("badrecord");
    let mock = Mock::new(|_, _, _| draft_reply("T", "Straight from Gemini."));
    let store = drafting_store(t.path(), &mock);
    let record = t.path().join(".generated-drafts.json");
    sync(&store, order("6-5", json!([widget("B0RECORD05")])));
    let good = std::fs::read(&record).unwrap();
    let refused = |why: &str| {
        let error = offered(&store, "B0RECORD05")["error"].as_str().unwrap_or_default().to_string();
        assert!(error.contains(".generated-drafts.json") && error.contains(why), "{}: {}", why, error);
    };
    for damaged in [&good[..good.len() / 2], b"", b"{}", b"[1]"] {
        std::fs::write(&record, damaged).unwrap();
        refused("damaged");
    }
    std::fs::remove_file(&record).unwrap();
    refused("missing");
    std::fs::create_dir(&record).unwrap();
    refused("");
    std::fs::remove_dir(&record).unwrap();

    // The next start makes a new one from the notes, and an edit is an edit again.
    std::fs::write(&record, &good[..good.len() / 2]).unwrap();
    store.record_earlier_drafts();
    assert!(offered(&store, "B0RECORD05")["error"].as_str().unwrap().contains("unedited"));
    let file = store.find_order_file("6-5").unwrap();
    std::fs::write(&file, std::fs::read_to_string(&file).unwrap().replace("Straight from Gemini.", "Rewritten by me.")).unwrap();
    assert_eq!(offered(&store, "B0RECORD05")["text"], "Rewritten by me.");
}

#[test]
fn a_second_copy_of_the_record_is_read_too() {
    let t = TempDir::new("tworecords");
    let mock = Mock::new(|n, _, _| draft_reply("T", &format!("Straight from Gemini {}.", n)));
    let store = drafting_store(t.path(), &mock);
    sync(&store, order("6-9", json!([widget("B0RECORD09")])));
    let record = t.path().join(".generated-drafts.json");
    assert!(offered(&store, "B0RECORD09")["error"].is_string());
    // The other computer's record wins, and the sync program renames this one.
    let copy = t.path().join(".generated-drafts.sync-conflict-20260801-120000-ABCDEFG.json");
    std::fs::rename(&record, &copy).unwrap();
    std::fs::write(&record, "[\"0123456789abcdef\"]").unwrap();
    assert!(offered(&store, "B0RECORD09")["error"].is_string(), "still known as the app's own words");
    assert!(store.draft_record().readable);
    // A damaged copy does not stand in the way, and the next draft puts both into the record.
    std::fs::write(t.path().join(".generated-drafts (copy).json"), "[\"cut o").unwrap();
    sync(&store, order("6-10", json!([widget("B0RECORD10")])));
    std::fs::remove_file(&copy).unwrap();
    assert!(offered(&store, "B0RECORD09")["error"].is_string());
    assert!(offered(&store, "B0RECORD10")["error"].is_string());
    assert!(std::fs::read_to_string(&record).unwrap().contains("0123456789abcdef"));
}

#[test]
fn a_first_failed_request_does_not_make_own_reviews_unedited() {
    let t = TempDir::new("firstcall");
    let mock = Mock::new(|_, _, _| json_reply(400, json!({})));
    let store = drafting_store(t.path(), &mock);
    sync(&store_with(t.path(), json!({})), order("6-6", json!([widget("B0RECORD06")])));
    copy_with_review(&store.find_order_file("6-6").unwrap(), &store.find_order_file("6-6").unwrap(), "B0RECORD06", "By hand.");
    store.record_earlier_drafts();
    sync(&store, order("6-7", json!([widget("B0RECORD07")])));
    assert_eq!(mock.count(), 1);
    assert_eq!(offered(&store, "B0RECORD06")["text"], "By hand.");
    store.record_earlier_drafts();
    assert_eq!(offered(&store, "B0RECORD06")["text"], "By hand.", "nor does the next start");
}

#[test]
fn the_first_start_reads_every_note_that_the_form_reads() {
    let t = TempDir::new("renamed");
    let store = store_with(t.path(), json!({}));
    sync(&store, order("6-8", json!([widget("B0RECORD08")])));
    let file = store.find_order_file("6-8").unwrap();
    let renamed = t.path().join("Orders/Desk lamp.md");
    copy_with_review(&file, &renamed, "B0RECORD08", "Written by an earlier version.");
    std::fs::remove_file(&file).unwrap();
    std::fs::write(t.path().join(".gemini-usage.json"), "{\"day\":\"2026-01-01\",\"used\":1}\n").unwrap();
    store.record_earlier_drafts();
    assert!(offered(&store, "B0RECORD08")["error"].is_string());
}

#[test]
fn a_replaced_template_takes_its_made_up_rating_with_it() {
    let _g = global();
    let t = TempDir::new("template");
    let mock = Mock::new(|_, _, _| draft_reply("T", "From Gemini."));
    let store = drafting_store(t.path(), &mock);
    let bare = store_with(t.path(), json!({}));
    // 3.1.1 made up 4 or 5 stars; a lower rating on a template was chosen by the owner.
    for (n, stars, asked, kept) in [(0, 5.0, "none yet", false), (1, 4.0, "none yet", false), (2, 2.0, "2 stars", true)] {
        let (id, asin) = (format!("6-9{}", n), format!("B0TEMPLAT{}", n));
        sync(&bare, order(&id, json!([widget(&asin)])));
        let file = store.find_order_file(&id).unwrap();
        let (title, text) = notes::fallback_review(stars);
        let note = notes::update_review_block(&std::fs::read_to_string(&file).unwrap(), &asin, &title, &text, Some(stars)).unwrap();
        std::fs::write(&file, note).unwrap();
        sync(&store, order(&id, json!([widget(&asin)])));
        let prompt = mock.calls.lock().unwrap()[n].1.clone();
        assert!(prompt.contains(&format!("Requested star rating: {}", asked)), "{}", stars);
        let note = std::fs::read_to_string(&file).unwrap();
        assert!(note.contains("From Gemini."));
        assert_eq!(note.contains("**Rating:** "), kept, "{}", note);
    }
}

// ---------------------------------------------------------------------------
// Headless runs
// ---------------------------------------------------------------------------

#[test]
fn t24_t27_notifications_and_history() {
    let _g = global();
    let t = TempDir::new("history");
    let fake = fake_browser(t.path(), "fake", None);
    let h = Headless::new_for_tests(t.path().join("notes"), true, &fake, true, t.path().join("profile"));
    std::fs::create_dir_all(t.path().join("notes")).unwrap();
    let cursor = logbuf::read_notifications(None)["next"].as_f64().unwrap();
    let run = |processed: i64, ok: bool| {
        let th = start_run(&h);
        let payload = if ok { json!({ "ok": true, "processed": processed }) } else { json!({ "ok": false, "error": "boom-failure" }) };
        assert!(h.complete(&payload));
        done(th.join().unwrap())
    };
    assert_eq!(run(2, true)["lastResult"], "ok");
    assert_eq!(run(0, false)["lastResult"], "error");
    run(0, true);
    let notes_seen: Vec<(String, String)> = logbuf::read_notifications(Some(cursor))["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| (n["title"].as_str().unwrap().into(), n["body"].as_str().unwrap().into()))
        .collect();
    assert_eq!(
        notes_seen,
        vec![("Amazon Order Sync".into(), "2 orders synced".into()), ("Amazon Order Sync failed".into(), "boom-failure".into())],
        "a zero-order run stays silent"
    );
    let st = js::json_parse(&std::fs::read_to_string(t.path().join("notes").join(".headless-sync.json")).unwrap()).unwrap();
    let hist = st["history"].as_array().unwrap();
    assert_eq!(hist.len(), 3);
    assert_eq!(hist[2]["ordersSynced"], 2, "newest first");
    assert!(hist.iter().all(|e| e["durationMs"].as_f64().unwrap() >= 0.0));

    // notificationsEnabled false: silent.
    let silent = Headless::new_for_tests(t.path().join("notes2"), true, &fake, false, t.path().join("profile2"));
    std::fs::create_dir_all(t.path().join("notes2")).unwrap();
    let c2 = logbuf::read_notifications(None)["next"].as_f64().unwrap();
    let th = start_run(&silent);
    silent.complete(&json!({ "ok": true, "processed": 5 }));
    th.join().unwrap();
    assert_eq!(logbuf::read_notifications(Some(c2))["items"], json!([]));

    // A state file with 21 entries loads as 20; meta serves 10.
    let capped = t.path().join("capped");
    std::fs::create_dir_all(&capped).unwrap();
    let seeded: Vec<Value> =
        (0..21).map(|i| json!({ "t": 1000 + i, "result": "ok", "error": null, "ordersSynced": 0, "durationMs": 1 })).collect();
    std::fs::write(capped.join(".headless-sync.json"), js::stringify(&json!({ "history": seeded })) + "\n").unwrap();
    let hc = Headless::new_for_tests(capped, false, &fake, false, t.path().join("profile3"));
    hc.load_state();
    assert_eq!(hc.state().history.len(), 20);
    assert_eq!(hc.meta()["history"].as_array().unwrap().len(), 10);
}

#[test]
fn t53_stale_profile_locks_removed() {
    let _g = global();
    let t = TempDir::new("locks");
    let fake = fake_browser(t.path(), "fake", None);
    let profile = t.path().join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    for n in ["SingletonLock", "SingletonSocket", "SingletonCookie"] {
        std::fs::write(profile.join(n), "stale").unwrap();
    }
    std::fs::create_dir_all(t.path().join("notes")).unwrap();
    let h = Headless::new_for_tests(t.path().join("notes"), true, &fake, false, profile.clone());
    let c = log_cursor();
    let th = start_run(&h);
    // The run is marked in progress before its thread clears the locks and spawns the browser
    // (Node did both in one synchronous call); wait for the log line that follows the clearing.
    let removed = || logs_since(c).into_iter().filter(|l| l.contains("Removed stale browser profile lock(s)")).collect::<Vec<String>>();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while removed().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    for n in ["SingletonLock", "SingletonSocket", "SingletonCookie"] {
        assert!(std::fs::symlink_metadata(profile.join(n)).is_err(), "{} removed before the spawn", n);
    }
    let lines = removed();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("SingletonLock") && lines[0].contains("SingletonSocket") && lines[0].contains("SingletonCookie"));
    assert!(h.complete(&json!({ "ok": true, "processed": 0 })));
    assert_eq!(done(th.join().unwrap())["lastResult"], "ok");
}

#[test]
fn t57_dismiss_during_a_confirming_write_stays_dismissed() {
    let t = TempDir::new("race");
    let h = Headless::new_for_tests(t.path().to_path_buf(), true, "", false, t.path().join("profile"));
    let asin = "B0RACE0001";
    h.record_missing_sighting(asin, "Race Widget");
    assert_eq!(h.state().missing(asin).unwrap().sightings, 1);
    *h.state_save_delay_once.lock().unwrap() = 400;
    let h2 = Arc::clone(&h);
    let confirm = std::thread::spawn(move || h2.record_missing_sighting(asin, "Race Widget"));
    while *h.state_save_delay_once.lock().unwrap() != 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(h.clear_missing_review(asin), "the entry exists mid-write, so the dismiss succeeds");
    confirm.join().unwrap();
    assert!(h.state().missing(asin).is_none());
    let on_disk = js::json_parse(&std::fs::read_to_string(t.path().join(".headless-sync.json")).unwrap()).unwrap();
    assert!(on_disk["reviewMissing"].get(asin).is_none(), "the in-flight write must not bring it back");
}

#[test]
fn t61_browser_cache_keys_and_enoent() {
    let _g = global();
    headless::reset_browser_cache_for_tests();
    let t = TempDir::new("cache");
    let fake = fake_browser(t.path(), "fake", None);
    // A real program, so that once it is deleted the spawn itself fails (a
    // .cmd would still start cmd.exe).
    #[cfg(windows)]
    let gone = {
        let p = t.path().join("gone.exe");
        let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        std::fs::copy(Path::new(&sys).join("System32").join("PING.EXE"), &p).unwrap();
        p.to_string_lossy().into_owned()
    };
    #[cfg(unix)]
    let gone = fake_browser(t.path(), "gone", None);
    let a = Headless::new_for_tests(t.path().join("a"), false, &fake, false, t.path().join("pa"));
    let b = Headless::new_for_tests(t.path().join("b"), false, &gone, false, t.path().join("pb"));
    std::fs::create_dir_all(t.path().join("b")).unwrap();
    assert_eq!(a.resolve_browser(), Some(PathBuf::from(&fake)));
    assert_eq!(b.resolve_browser(), Some(PathBuf::from(&gone)));
    assert_eq!(a.resolve_browser(), Some(PathBuf::from(&fake)), "B never contaminates A");
    std::fs::remove_file(&gone).unwrap();
    let r = done(b.run_headless_sync(None));
    assert_eq!(r["lastResult"], "error");
    assert_eq!(r["lastError"], "browser failed to start");
    assert_ne!(b.resolve_browser(), Some(PathBuf::from(&gone)), "the failed spawn invalidated the cache");
    assert_eq!(a.resolve_browser(), Some(PathBuf::from(&fake)));
    headless::reset_browser_cache_for_tests();
}

/// The stand-in browser is a console program here. In both ways to start it, it gets a console of
/// its own that has no window. Without the flag it shares ours, or Windows opens a window.
#[cfg(windows)]
#[test]
fn a_browser_is_started_without_a_console_window() {
    use windows_sys::Win32::System::Console::{AttachConsole, FreeConsole, GetConsoleProcessList, GetConsoleWindow, ATTACH_PARENT_PROCESS};
    // Like the app, the tests have no console of their own. Take that of the program that started
    // them, if any.
    // SAFETY: this takes no pointer.
    let attached = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) != 0 };
    // The script below starts this same test once more, to see what a program in it has.
    if let Some(report) = std::env::var_os("AOS_CONSOLE_REPORT") {
        let mut programs = [0u32; 64];
        // SAFETY: the list is as long as the call is told. Neither call keeps a pointer.
        let (count, window) = unsafe { (GetConsoleProcessList(programs.as_mut_ptr(), 64), !GetConsoleWindow().is_null()) };
        let seen = json!({ "window": window, "programs": programs[..(count as usize).min(64)] });
        std::fs::write(Path::new(&report).with_extension("part"), js::stringify(&seen)).unwrap();
        std::fs::rename(Path::new(&report).with_extension("part"), &report).unwrap();
        return;
    }
    let _g = global();
    let t = TempDir::new("console");
    let (script, report) = (t.path().join("browser.cmd"), t.path().join("report.json"));
    let me = std::env::current_exe().unwrap();
    let name = "unit_tests::a_browser_is_started_without_a_console_window";
    let lines =
        format!("@set AOS_CONSOLE_REPORT={}\r\n@\"{}\" --exact {}\r\n@ping -n 61 127.0.0.1 >nul\r\n", report.display(), me.display(), name);
    std::fs::write(&script, lines).unwrap();
    std::fs::create_dir_all(t.path().join("notes")).unwrap();
    let browser =
        |script: &Path| Headless::new_for_tests(t.path().join("notes"), true, &script.to_string_lossy(), false, t.path().join("profile"));
    let check = |how: &str| {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !report.is_file() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let seen = js::json_parse(&std::fs::read_to_string(&report).unwrap()).unwrap();
        std::fs::remove_file(&report).unwrap();
        assert_eq!(seen["window"], false, "{}", how);
        let programs = seen["programs"].as_array().unwrap();
        assert!(!programs.is_empty() && !programs.contains(&json!(std::process::id())), "{} shares our console: {:?}", how, programs);
    };

    let h = browser(&script);
    let run = start_run(&h);
    check("a sync");
    assert!(h.complete(&json!({ "ok": true, "processed": 0 })));
    done(run.join().unwrap());

    // The login window is never closed by the app: this one ends by itself.
    let short = t.path().join("login.cmd");
    std::fs::write(&short, std::fs::read_to_string(&script).unwrap().replace("@ping -n 61 127.0.0.1 >nul\r\n", "")).unwrap();
    headless::reset_browser_cache_for_tests();
    browser(&short).launch_setup_browser().unwrap();
    check("the login window");
    headless::reset_browser_cache_for_tests();
    if attached {
        // SAFETY: this takes no pointer.
        unsafe { FreeConsole() };
    }
}

#[cfg(unix)]
#[test]
fn t65_browser_cache_ttl_revalidates() {
    use std::os::unix::fs::PermissionsExt;
    let _g = global();
    headless::reset_browser_cache_for_tests();
    headless::set_browser_cache_ttl_for_tests(Some(60));
    let t = TempDir::new("ttl");
    let fake = fake_browser(t.path(), "ttl", None);
    let empty = t.path().join("empty-path");
    std::fs::create_dir_all(&empty).unwrap();
    let old_path = std::env::var_os("PATH");
    std::env::set_var("PATH", &empty);
    let h = Headless::new_for_tests(t.path().join("n"), false, &fake, false, t.path().join("p"));
    let mode = |m: u32| std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(m)).unwrap();
    assert_eq!(h.resolve_browser(), Some(PathBuf::from(&fake)));
    mode(0o644);
    assert_eq!(h.resolve_browser(), Some(PathBuf::from(&fake)), "within the TTL the cached hit is served");
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(h.resolve_browser(), None, "past the TTL it is re-validated");
    mode(0o755);
    assert_eq!(h.resolve_browser(), None, "a cached miss is served within its TTL too");
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(h.resolve_browser(), Some(PathBuf::from(&fake)));
    match old_path {
        Some(p) => std::env::set_var("PATH", p),
        None => std::env::remove_var("PATH"),
    }
    headless::set_browser_cache_ttl_for_tests(None);
    headless::reset_browser_cache_for_tests();
}

#[test]
fn t55_login_block_survives_a_restart() {
    let t = TempDir::new("login");
    std::fs::write(t.path().join(".headless-sync.json"), "{\"lastResult\":\"error\",\"lastError\":\"login-required\"}\n").unwrap();
    let h = Headless::new_for_tests(t.path().to_path_buf(), true, "", false, t.path().join("p"));
    h.load_state();
    assert!(h.login_blocked(), "the gate survives a daemon restart");
    let st = |r: Option<&str>, e: Option<&str>| headless::State {
        last_result: r.map(String::from),
        last_error: e.map(String::from),
        ..Default::default()
    };
    assert!(headless::is_login_blocked(&st(Some("error"), Some("login-required"))));
    assert!(headless::is_login_blocked(&st(Some("error"), Some("Please login again"))));
    assert!(!headless::is_login_blocked(&st(Some("error"), Some("no-browser"))));
    assert!(!headless::is_login_blocked(&st(Some("ok"), None)));
    assert!(!headless::is_login_blocked(&st(None, None)));
}

#[cfg(windows)]
#[test]
fn a_running_server_is_looked_for_only_when_the_start_fails() {
    use crate::daemon::StartError;
    use crate::tray::{start_or_find, Server};
    let mock = Mock::new(|_, _, _| json_reply(200, json!({ "ok": true, "version": "1.2.3", "pid": 4 })));
    let port = mock.server.server_addr().to_ip().unwrap().port();
    let tries = std::cell::Cell::new(0);
    // The start fails so many times.
    let run = |port: u16, failures: usize| {
        tries.set(0);
        start_or_find(port, || {
            tries.set(tries.get() + 1);
            if tries.get() > failures {
                Ok("here")
            } else {
                Err(StartError::Locked(format!("failure {}", tries.get())))
            }
        })
    };
    assert!(matches!(run(port, 0), Ok(Server::Here("here"))));
    assert_eq!((tries.get(), mock.calls.lock().unwrap().len()), (1, 0));
    assert!(matches!(run(port, 9), Ok(Server::There(h)) if h.version == "1.2.3" && h.pid == 4));
    assert_eq!((tries.get(), mock.calls.lock().unwrap().len()), (1, 1));
    // Nobody answers, and what was in the way has ended, or not.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    assert!(matches!(run(free, 1), Ok(Server::Here("here"))));
    assert_eq!(run(free, 9).err().map(|e| e.to_string()), Some("failure 2".into()));
}

#[test]
fn t64_instance_lock_acquire_release() {
    let t = TempDir::new("lock");
    crate::daemon::acquire_instance_lock(t.path(), 27483).unwrap();
    let lock = js::json_parse(&std::fs::read_to_string(t.path().join(".daemon.lock")).unwrap()).unwrap();
    assert_eq!(lock["pid"], json!(std::process::id()));
    assert_eq!(lock["port"], json!(27483));
    assert!(lock["startedAt"].as_str().map(|s| !s.is_empty()).unwrap_or(false));
    crate::daemon::release_instance_lock(t.path());
    assert!(!t.path().join(".daemon.lock").exists(), "release removes our lock");
    // A dead pid is taken over; a foreign live one is refused; ours is not removed by others.
    std::fs::write(t.path().join(".daemon.lock"), "{\"pid\": 2147483000}\n").unwrap();
    crate::daemon::acquire_instance_lock(t.path(), 1).unwrap();
    std::fs::write(t.path().join(".daemon.lock"), "not json").unwrap();
    crate::daemon::acquire_instance_lock(t.path(), 1).unwrap();
    std::fs::write(t.path().join(".daemon.lock"), "{\"pid\": 2147483000}\n").unwrap();
    crate::daemon::release_instance_lock(t.path());
    assert!(t.path().join(".daemon.lock").exists(), "someone else's lock is left alone");
}

#[test]
fn t70_config_validation() {
    let cfg = |v: Value| config::from_value(PathBuf::from("c.json"), &v);
    assert_eq!(cfg(json!({})).review_cutoff_days, 60);
    assert_eq!(cfg(json!({ "reviewCutoffDays": -5 })).review_cutoff_days, 60);
    assert_eq!(cfg(json!({ "reviewCutoffDays": 1.5 })).review_cutoff_days, 60);
    assert_eq!(cfg(json!({ "reviewCutoffDays": 0 })).review_cutoff_days, 0);
    assert_eq!(cfg(json!({ "reviewCutoffDays": 30.0 })).review_cutoff_days, 30);
    let c = cfg(
        json!({ "port": 70000, "geminiModel": "bad model!", "geminiTemperature": 3, "syncReminderDays": 0, "notificationsEnabled": "no", "autoSyncEnabled": "yes" }),
    );
    assert_eq!(c.port, 27483);
    assert_eq!(c.gemini_model, config::DEFAULT_GEMINI_MODEL);
    assert_eq!(c.gemini_temperature, config::DEFAULT_GEMINI_TEMPERATURE);
    assert_eq!(c.sync_reminder_days, 7);
    assert!(c.notifications_enabled, "only a literal false disables");
    assert!(!c.auto_sync_enabled, "only a literal true enables");
    let c = cfg(json!({ "geminiModel": " gemini-x.1 ", "geminiTemperature": 0, "port": 8080, "styleExemplars": false }));
    assert_eq!((c.gemini_model.as_str(), c.gemini_temperature, c.port, c.style_exemplars), ("gemini-x.1", 0.0, 8080, false));
}

#[test]
fn scheduled_runs_open_the_configured_marketplace() {
    let of = |v: Value| config::from_value(PathBuf::new(), &json!({ "marketplace": v })).marketplace;
    assert_eq!(config::from_value(PathBuf::new(), &json!({})).marketplace, "amazon.com");
    assert_eq!(of(json!("amazon.de")), "amazon.de");
    assert_eq!(of(json!(" www.Amazon.co.uk ")), "amazon.co.uk");
    for bad in [json!("amazon.evil.example"), json!("evil.example/amazon.de"), json!("de"), json!(""), json!(4), json!(null)] {
        assert_eq!(of(bad.clone()), "amazon.com", "{}", bad);
    }

    // The tests' runner is set to amazon.de.
    let t = TempDir::new("market");
    let h = Headless::new_for_tests(t.path().to_path_buf(), false, "", false, t.path().join("p"));
    assert_eq!(h.sync_url(123), "https://www.amazon.de/your-orders#aos-autosync-123");
    assert_eq!(h.review_check_url("B0 1", 123), "https://www.amazon.de/review/create-review?asin=B0%201#aos-reviewcheck-123");

    // Every marketplace is one the extension may read, and the other way round.
    let manifest: Value = serde_json::from_str(include_str!("../browser-extension/manifest.json")).unwrap();
    let mut hosts: Vec<String> = manifest["host_permissions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p.as_str().unwrap().split_once("://*.").map(|(_, host)| host.trim_end_matches("/*").to_string()))
        .collect();
    let mut known = config::MARKETPLACES.map(String::from).to_vec();
    hosts.sort();
    known.sort();
    assert_eq!(hosts, known);
}

#[test]
fn only_the_run_in_progress_has_an_active_token() {
    let _g = global();
    let t = TempDir::new("token");
    let fake = fake_browser(t.path(), "tokens", None);
    let h = Headless::new_for_tests(t.path().join("n"), false, &fake, false, t.path().join("p"));
    assert!(!h.is_active_run(""), "idle");
    let run = start_run(&h);
    let token = h.run_token_for_tests().unwrap();
    assert!(token.len() >= 13 && token.bytes().all(|b| b.is_ascii_digit()), "{}", token);
    assert!(h.is_active_run(&token));
    for other in ["", "1", &token[1..], &format!("{}0", token)] {
        assert!(!h.is_active_run(other), "{:?}", other);
    }
    h.stop();
    done(run.join().unwrap());
    assert!(!h.is_active_run(&token), "the run is over");
}

#[test]
fn t72_stuck_run_recovery() {
    let t = TempDir::new("stuck");
    let h = Headless::new_for_tests(t.path().to_path_buf(), true, "", false, t.path().join("p"));
    // Running with nothing pending: a stop force-recovers instead of 409ing.
    h.force_stuck_for_tests(false);
    assert_eq!(h.stop(), Some(false));
    assert!(!h.running());
    assert_eq!(h.run_started_at_for_tests(), None, "run hygiene fields cleared");
    assert_eq!(h.run_options(), headless::default_run_options());
    assert_eq!(h.stop(), None, "idle: the plain 409");
    // The scheduler's sweep clears the same state with no stop call.
    h.force_stuck_for_tests(false);
    assert!(h.sweep_stuck_run_flag());
    assert!(!h.running());
    assert!(!h.sweep_stuck_run_flag(), "idle is left alone");
    // A run that is really pending is left alone, and stops as cancelled.
    h.force_stuck_for_tests(true);
    assert!(!h.sweep_stuck_run_flag());
    assert!(h.running());
    assert_eq!(h.stop(), Some(true));
    let o = h.take_outcome_for_tests().unwrap();
    assert_eq!((o.last_result.as_str(), o.last_error, o.orders_synced), ("cancelled", None, 0));
}
