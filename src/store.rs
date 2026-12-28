//! The notes folder: walking it, writing notes atomically, the sidecar files
//! (.review-context.json, .price-history.json), product images, the parse
//! cache, and the sync write path (createOrUpdateOrder).

use crate::config::Config;
use crate::folders::NoteFinder;
use crate::gemini::{self, Draft, ReviewItem};
use crate::js::{self, to_str, to_str_or_empty};
use crate::jsdate;
use crate::lists;
use crate::notes::{self, prop, ItemExtra};
use crate::owned::{self, Change, Place, What};
use crate::sections::{Layout, Section};
use crate::swap;
use crate::{elog, log};
use indexmap::{IndexMap, IndexSet};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

pub const ASSET_TYPES: [(&str, &str); 6] = [
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("png", "image/png"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("avif", "image/avif"),
];
const MAX_IMAGE_BYTES: u64 = 5 * 1024 * 1024;
const PRICE_HISTORY_CAP: usize = 90;
const STYLE_EXEMPLAR_POOL: usize = 10;
const STYLE_EXEMPLAR_TTL_MS: i64 = 10 * 60 * 1000;

pub fn asset_type(ext: &str) -> Option<&'static str> {
    ASSET_TYPES.iter().find(|(e, _)| *e == ext).map(|(_, t)| *t)
}

pub fn tmp_suffix() -> String {
    let mut b = [0u8; 6];
    let _ = getrandom::fill(&mut b);
    let hex: String = b.iter().map(|x| format!("{:02x}", x)).collect();
    format!(".tmp-{}-{}", std::process::id(), hex)
}

pub fn tmp_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_os_string();
    s.push(tmp_suffix());
    PathBuf::from(s)
}

pub fn transient(e: &std::io::Error) -> bool {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        return true;
    }
    match e.raw_os_error() {
        #[cfg(windows)]
        Some(5) | Some(32) | Some(33) => true,
        #[cfg(unix)]
        Some(libc::EPERM) | Some(libc::EBUSY) | Some(libc::EACCES) => true,
        _ => false,
    }
}

/// A rename over a file an indexer, antivirus or editor holds open fails for
/// a moment on Windows: retry, then remove the temp file.
pub fn rename_with_retry(from: &Path, to: &Path, tries: u32) -> std::io::Result<()> {
    let mut i = 0;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => {
                if i + 1 >= tries || !transient(&e) {
                    let _ = std::fs::remove_file(from);
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(50 * (i as u64 + 1)));
                i += 1;
            }
        }
    }
}

/// Write `content` next to `path` and rename it into place.
pub fn write_atomic(path: &Path, content: &[u8], retry: bool) -> std::io::Result<()> {
    let tmp = tmp_path(path);
    std::fs::write(&tmp, content)?;
    if retry {
        rename_with_retry(&tmp, path, 8)
    } else {
        std::fs::rename(&tmp, path)
    }
}

pub fn io_msg(e: &std::io::Error) -> String {
    e.to_string()
}

/// fs.readdir order: libuv sorts with strcmp on Unix; Windows keeps the
/// directory's own order.
pub fn read_dir_sorted(dir: &Path) -> std::io::Result<Vec<std::fs::DirEntry>> {
    let mut v: Vec<_> = std::fs::read_dir(dir)?.filter_map(Result::ok).collect();
    if cfg!(unix) {
        v.sort_by(|a, b| a.file_name().as_encoded_bytes().cmp(b.file_name().as_encoded_bytes()));
    }
    Ok(v)
}

pub fn mtime_ms(md: &std::fs::Metadata) -> f64 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as f64 * 1000.0 + d.subsec_nanos() as f64 / 1e6)
        .unwrap_or(0.0)
}

pub fn file_name_str(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Read a file as UTF-8 the way Node does (invalid bytes become U+FFFD).
pub fn read_text(p: &Path) -> std::io::Result<String> {
    let b = {
        let _whole = swap::reading();
        std::fs::read(p)?
    };
    Ok(match String::from_utf8(b) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    })
}

struct CacheEntry {
    mtime_ms: f64,
    size: u64,
    sort_key: f64,
    parsed: Value,
}

#[derive(Default)]
struct ScanCache {
    files: IndexMap<PathBuf, CacheEntry>,
    /// The product images that the entries were last given.
    images: HashMap<String, String>,
    walked: usize,
    reparsed: usize,
}

/// The product numbers a note lists, kept until the file changes.
struct ListedAsins {
    mtime_ms: f64,
    size: u64,
    asins: HashSet<String>,
}

/// The app's record of the drafts it wrote, in the notes folder.
const GENERATED_DRAFTS: &str = ".generated-drafts.json";
/// In a record whose keys are of whole drafts. Up to 3.2.0 they ended at a line with `- [` or `---`.
const WHOLE_DRAFTS: &str = "whole-drafts";

struct RecordError {
    /// Missing or damaged, as opposed to a file that cannot be opened right now.
    lost: bool,
    why: String,
}

fn in_use(what: &str, e: &std::io::Error) -> String {
    format!("{} in your notes folder cannot be {} ({}). Close any program that has it open.", GENERATED_DRAFTS, what, io_msg(e))
}

/// Why a note was not written.
enum Stop {
    /// Another program was at work on it.
    Changed,
    Why(String),
}

impl From<String> for Stop {
    fn from(why: String) -> Stop {
        Stop::Why(why)
    }
}

pub struct DraftRecord {
    keys: IndexSet<String>,
    pub readable: bool,
    /// Why the record cannot be read, or why the last draft could not be added to it.
    pub problem: Option<String>,
}

impl DraftRecord {
    /// Whether `text` may still be word for word what the app wrote: a Gemini draft or a
    /// template. When the record cannot be read, every review may be.
    pub fn is_unedited(&self, text: &str) -> bool {
        let Some(key) = notes::draft_key(text) else { return false };
        let earlier = || !self.keys.contains(WHOLE_DRAFTS) && notes::earlier_draft_key(text).is_some_and(|key| self.keys.contains(&key));
        !self.readable
            || self.keys.contains(&key)
            || earlier()
            || notes::FALLBACK_REVIEWS.iter().any(|(_, body)| notes::draft_key(body).as_ref() == Some(&key))
    }
    /// Whether the app wrote all of the review of this product in this note, to the last sign: a
    /// draft, or a review from Amazon. The same words somewhere else are somebody's own.
    pub fn wrote(&self, note: &Path, asin: &str, review: &str) -> bool {
        notes::review_key(&file_name_str(note), asin, review).is_some_and(|key| self.keys.contains(&key))
    }
}

/// A posted review used as a voice sample: (title, text).
pub type Exemplar = (String, String);

pub struct Store {
    pub notes_path: PathBuf,
    pub gemini_api_key: String,
    pub sync_reminder_days: i64,
    pub review_check_interval_days: i64,
    pub gemini_daily_limit: i64,
    pub review_cutoff_days: i64,
    pub notifications_enabled: bool,
    pub gemini_model: String,
    pub gemini_temperature: f64,
    pub style_exemplars: bool,
    pub gemini_endpoint: gemini::Endpoint,
    pub marketplace: String,
    exemplar_cache: Mutex<Option<(i64, Vec<Exemplar>)>>,
    scan: Mutex<ScanCache>,
    pub finder: NoteFinder,
    listed_asins: Mutex<HashMap<PathBuf, ListedAsins>>,
    /// Why the last draft could not be recorded, while that is so.
    draft_failure: Mutex<Option<String>>,
    editing: Mutex<()>,
}

pub fn notify(msg: &str) {
    log!("{}", msg);
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("notify-send")
            .arg("Amazon Order Sync")
            .arg(if msg.starts_with("Amazon Sync Server running on port ") { "Your local dashboard is ready." } else { msg })
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|mut c| std::thread::spawn(move || c.wait()));
    }
}

impl Store {
    pub fn new(cfg: &Config) -> Store {
        Store {
            notes_path: cfg.notes_path.clone(),
            gemini_api_key: cfg.gemini_api_key.clone(),
            sync_reminder_days: cfg.sync_reminder_days,
            review_check_interval_days: cfg.review_check_interval_days,
            gemini_daily_limit: cfg.gemini_daily_limit,
            review_cutoff_days: cfg.review_cutoff_days,
            notifications_enabled: cfg.notifications_enabled,
            gemini_model: cfg.gemini_model.clone(),
            gemini_temperature: cfg.gemini_temperature,
            style_exemplars: cfg.style_exemplars,
            gemini_endpoint: gemini::Endpoint::from_env(),
            marketplace: cfg.marketplace.clone(),
            exemplar_cache: Mutex::new(None),
            scan: Mutex::new(ScanCache::default()),
            finder: NoteFinder::default(),
            listed_asins: Mutex::new(HashMap::new()),
            draft_failure: Mutex::new(None),
            editing: Mutex::new(()),
        }
    }

    /// notesPath joined with a vault-relative "a/b/c" path.
    pub fn vault_path(&self, rel: &str) -> PathBuf {
        let mut p = self.notes_path.clone();
        for part in rel.split('/') {
            if !part.is_empty() {
                p.push(part);
            }
        }
        p
    }

    pub fn ensure_folder_exists(&self, rel: &str) {
        if let Err(e) = std::fs::create_dir_all(self.vault_path(rel)) {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                elog!("Failed to create folder: {}", e);
            }
        }
    }

    pub fn walk_orders(&self) -> Vec<PathBuf> {
        self.walk_orders_with(|path, _| path)
    }

    fn walk_orders_with<T>(&self, each: impl Fn(PathBuf, &std::fs::DirEntry) -> T) -> Vec<T> {
        fn walk<T>(dir: &Path, each: &impl Fn(PathBuf, &std::fs::DirEntry) -> T, out: &mut Vec<T>) {
            let Ok(entries) = read_dir_sorted(dir) else { return };
            for e in entries {
                let Ok(ft) = e.file_type() else { continue };
                let full = dir.join(e.file_name());
                if ft.is_dir() {
                    walk(&full, each, out);
                } else if ft.is_file() {
                    out.push(each(full, &e));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.notes_path.join("Orders"), &each, &mut out);
        out
    }

    /// The note of an order, where it is now.
    pub fn find_order_file(&self, order_id: &str) -> Option<PathBuf> {
        self.finder.find(&self.notes_path.join("Orders"), &format!("Order-{}.md", order_id))
    }

    /// The notes that may hold `asin`, in walk order. Only notes whose size or time is new are
    /// read. One that cannot be read is included, so that the caller meets the error. For
    /// showing a review only: a change that keeps both size and time goes unseen, so a caller
    /// that writes must read the notes itself.
    pub fn notes_with_asin(&self, asin: &str) -> Vec<PathBuf> {
        let mut index = self.listed_asins.lock().unwrap();
        let mut current = HashMap::with_capacity(index.len());
        let mut found = Vec::new();
        // The size and time come from the folder listing: on Windows that saves opening every note.
        for (file, md) in self.walk_orders_with(|path, e| (path, e.metadata())) {
            if !file.to_string_lossy().ends_with(".md") {
                continue;
            }
            let Ok(md) = md else {
                found.push(file);
                continue;
            };
            let entry = match index.remove(&file).filter(|e| e.mtime_ms == mtime_ms(&md) && e.size == md.len()) {
                Some(unchanged) => unchanged,
                None => match read_text(&file) {
                    Ok(content) => ListedAsins { mtime_ms: mtime_ms(&md), size: md.len(), asins: notes::listed_asins(&content) },
                    Err(_) => {
                        found.push(file);
                        continue;
                    }
                },
            };
            if entry.asins.contains(asin) {
                found.push(file.clone());
            }
            current.insert(file, entry);
        }
        *index = current;
        found
    }

    /// Hold this while a note is read, changed and written, so that of two changes at the same
    /// moment neither is lost.
    pub fn edit(&self) -> MutexGuard<'_, ()> {
        self.editing.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Write a note as it is, as an editor does.
    #[cfg(test)]
    pub fn overwrite(&self, path: &Path, content: &str) -> std::io::Result<()> {
        let written = write_atomic(path, content.as_bytes(), true);
        self.forget(path);
        written
    }

    /// Forget the old note after a write, so that no lookup during it can bring it back.
    fn forget(&self, path: &Path) {
        self.listed_asins.lock().unwrap().remove(path);
        self.scan.lock().unwrap().files.shift_remove(path);
    }

    // ------------------------------------------------------------------
    // Product images
    // ------------------------------------------------------------------

    /// Returns the note's image reference: None = undefined, Some(Null) =
    /// skipped by a guard, else the cached assets path or the original URL.
    pub fn download_image(&self, url: Option<&Value>, asin: Option<&Value>) -> Option<Value> {
        let truthy = match url {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => !s.is_empty(),
            Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
            _ => true,
        };
        let u = to_str(url);
        if !truthy || !js::test(js::re(r"^https?:\/\/", "i"), &u) {
            return url.cloned();
        }
        match self.download_image_inner(&u, asin) {
            Ok(v) => v,
            Err(e) => {
                elog!("Failed to download image Error: {}", e);
                url.cloned()
            }
        }
    }

    fn download_image_inner(&self, url: &str, asin: Option<&Value>) -> Result<Option<Value>, String> {
        #[cfg(test)]
        assert!(url.starts_with("http://127.0.0.1"), "a test must not ask another computer for {}", url);
        self.ensure_folder_exists("Orders/assets");
        let assets_dir = self.vault_path("Orders/assets");
        let base = notes::sanitize_id(asin);
        if let Ok(entries) = read_dir_sorted(&assets_dir) {
            for e in entries {
                if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                    continue;
                }
                let name = e.file_name().to_string_lossy().into_owned();
                let Some(dot) = name.rfind('.') else { continue };
                if dot == 0 {
                    continue;
                }
                let ext = name[dot + 1..].to_lowercase();
                if name[..dot] == base && asset_type(&ext).is_some() {
                    return Ok(Some(Value::String(format!("assets/{}", name))));
                }
            }
        }
        let agent = agent(Duration::from_secs(10));
        let resp = match agent.get(url).call() {
            Ok(r) => r,
            Err(ureq::Error::Status(code, _)) => return Err(format!("HTTP {}", code)),
            Err(e) => return Err(format!("fetch failed ({})", e)),
        };
        let ct = resp.header("content-type").unwrap_or("").split(';').next().unwrap_or("").trim().to_lowercase();
        if !ct.starts_with("image/") {
            return Ok(Some(Value::Null));
        }
        let Some((ext, _)) = ASSET_TYPES.iter().find(|(_, t)| *t == ct) else { return Ok(Some(Value::Null)) };
        let declared = js::string_to_number(resp.header("content-length").unwrap_or("0"));
        if declared > MAX_IMAGE_BYTES as f64 {
            return Ok(Some(Value::Null));
        }
        let mut buf = Vec::new();
        resp.into_reader().take(MAX_IMAGE_BYTES + 1).read_to_end(&mut buf).map_err(|e| format!("fetch failed ({})", e))?;
        if buf.len() as u64 > MAX_IMAGE_BYTES {
            return Ok(Some(Value::Null));
        }
        let file_name = format!("{}.{}", base, ext);
        std::fs::write(assets_dir.join(&file_name), &buf).map_err(|e| io_msg(&e))?;
        Ok(Some(Value::String(format!("assets/{}", file_name))))
    }

    // ------------------------------------------------------------------
    // Voice-of-customer sidecar
    // ------------------------------------------------------------------

    fn review_context_file(&self) -> PathBuf {
        self.notes_path.join(".review-context.json")
    }

    fn clean_reviews(v: &Value) -> Option<Vec<Value>> {
        let a = v.as_array()?;
        let out: Vec<Value> = a
            .iter()
            .filter_map(|r| r.as_str())
            .map(|r| js::utf16_prefix(js::trim(r), 500))
            .filter(|r| !r.is_empty())
            .take(3)
            .map(Value::String)
            .collect();
        Some(out)
    }

    pub fn load_review_context(&self) -> Map<String, Value> {
        let Ok(txt) = read_text(&self.review_context_file()) else { return Map::new() };
        let Some(Value::Object(m)) = js::json_parse(&txt) else { return Map::new() };
        let mut clean = Map::new();
        for (asin, reviews) in m {
            if !notes::context_asin_ok(&asin) {
                continue;
            }
            if let Some(valid) = Self::clean_reviews(&reviews) {
                if !valid.is_empty() {
                    clean.insert(asin, Value::Array(valid));
                }
            }
        }
        clean
    }

    pub fn update_review_context(&self, items: &[Value]) -> Map<String, Value> {
        let mut updates: Vec<(String, Value)> = Vec::new();
        for item in items {
            let asin = to_str_or_empty(prop(item, "asin"));
            if !notes::context_asin_ok(&asin) {
                continue;
            }
            let Some(tr) = prop(item, "top_reviews") else { continue };
            let Some(reviews) = Self::clean_reviews(tr) else { continue };
            if !reviews.is_empty() {
                if let Some(e) = updates.iter_mut().find(|(a, _)| *a == asin) {
                    e.1 = Value::Array(reviews);
                } else {
                    updates.push((asin, Value::Array(reviews)));
                }
            }
        }
        let mut merged = self.load_review_context();
        if updates.is_empty() {
            return merged;
        }
        for (a, r) in updates {
            merged.insert(a, r);
        }
        js::order_object(&mut merged);
        let body = js::stringify_pretty(&Value::Object(merged.clone())) + "\n";
        if let Err(e) = write_atomic(&self.review_context_file(), body.as_bytes(), false) {
            elog!("Failed to persist review context: {}", e);
        }
        merged
    }

    // ------------------------------------------------------------------
    // Price-drop watch sidecar
    // ------------------------------------------------------------------

    fn price_history_file(&self) -> PathBuf {
        self.notes_path.join(".price-history.json")
    }

    pub fn load_price_history(&self) -> Map<String, Value> {
        let Ok(txt) = read_text(&self.price_history_file()) else { return Map::new() };
        let Some(Value::Object(m)) = js::json_parse(&txt) else { return Map::new() };
        let mut clean = Map::new();
        for (asin, entry) in m {
            if !notes::context_asin_ok(&asin) {
                continue;
            }
            let Value::Object(e) = &entry else { continue };
            let Some(paid) = js::json_num(e.get("paid")).filter(|p| p.is_finite()) else { continue };
            let hist: Vec<Value> = e
                .get("history")
                .and_then(|h| h.as_array())
                .map(|a| {
                    a.iter()
                        .filter(|h| {
                            js::json_num(h.get("t")).map(f64::is_finite).unwrap_or(false)
                                && js::json_num(h.get("price")).map(f64::is_finite).unwrap_or(false)
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            let skip = hist.len().saturating_sub(PRICE_HISTORY_CAP);
            let hist: Vec<Value> = hist[skip..].iter().map(|h| json!({ "t": h["t"], "price": h["price"] })).collect();
            clean.insert(asin, json!({ "paid": js::jnum(paid), "history": hist }));
        }
        clean
    }

    pub fn update_price_history(&self, items: &[Value]) -> Result<(), String> {
        let mut updates: Vec<(String, f64, f64)> = Vec::new();
        for item in items {
            let asin = to_str_or_empty(prop(item, "asin"));
            if !notes::context_asin_ok(&asin) {
                continue;
            }
            let listing = notes::parse_price_number(prop(item, "listing_price"));
            let paid = notes::parse_price_number(prop(item, "current_price"));
            let (Some(listing), Some(paid)) = (listing, paid) else { continue };
            if let Some(e) = updates.iter_mut().find(|(a, _, _)| *a == asin) {
                e.1 = paid;
                e.2 = listing;
            } else {
                updates.push((asin, paid, listing));
            }
        }
        if updates.is_empty() {
            return Ok(());
        }
        let mut history = self.load_price_history();
        let now = jsdate::now_ms() as f64;
        for (asin, paid, listing) in updates {
            let mut entry = history.get(&asin).cloned().unwrap_or_else(|| json!({ "paid": js::jnum(paid), "history": [] }));
            entry["paid"] = js::jnum(paid);
            let hist = entry["history"].as_array_mut().unwrap();
            let same_day = hist.last().and_then(|l| l["t"].as_f64()).map(|t| jsdate::same_local_day(t, now)).unwrap_or(false);
            if same_day {
                hist.last_mut().unwrap()["price"] = js::jnum(listing);
            } else {
                hist.push(json!({ "t": js::jnum(now), "price": js::jnum(listing) }));
            }
            while hist.len() > PRICE_HISTORY_CAP {
                hist.remove(0);
            }
            history.insert(asin, entry);
        }
        js::order_object(&mut history);
        let body = js::stringify_pretty(&Value::Object(history)) + "\n";
        write_atomic(&self.price_history_file(), body.as_bytes(), false).map_err(|e| io_msg(&e))
    }

    // ------------------------------------------------------------------
    // Gemini
    // ------------------------------------------------------------------

    pub fn gemini_config(&self) -> gemini::GeminiConfig {
        gemini::GeminiConfig {
            api_key: self.gemini_api_key.clone(),
            notes_path: self.notes_path.clone(),
            daily_limit: self.gemini_daily_limit,
            notifications_enabled: self.notifications_enabled,
            model: self.gemini_model.clone(),
            temperature: self.gemini_temperature,
            style_exemplars: self.style_exemplars,
            endpoint: self.gemini_endpoint.clone(),
        }
    }

    /// Your own posted reviews, most helpful first: voice samples for drafts.
    pub fn style_exemplars_for(&self) -> Vec<(String, String)> {
        if !self.style_exemplars {
            return Vec::new();
        }
        let now = jsdate::now_ms();
        if let Some((at, items)) = self.exemplar_cache.lock().unwrap().as_ref() {
            if now - at < STYLE_EXEMPLAR_TTL_MS {
                return items.clone();
            }
        }
        let orders = self.scan_notes();
        let record = self.draft_record();
        let mut cands: Vec<(String, String, f64, f64)> = Vec::new();
        for o in &orders {
            let modified = js::to_number(o.get("modified"));
            let modified = if modified.is_nan() { 0.0 } else { modified };
            for it in o["items"].as_array().into_iter().flatten() {
                let text = js::trim(it["reviewText"].as_str().unwrap_or("")).to_string();
                let title = js::trim(it["reviewTitle"].as_str().unwrap_or("")).to_string();
                let len = js::utf16_len(&text);
                if it["posted"] != Value::Bool(true) || !(120..=1600).contains(&len) || title.is_empty() {
                    continue;
                }
                // Not the app's own words, which somebody may have posted as they were.
                if record.is_unedited(&text) {
                    continue;
                }
                let votes = js::to_number(it.get("helpfulVotes"));
                let votes = if votes.is_nan() { 0.0 } else { votes };
                cands.push((title, text, votes, modified));
            }
        }
        cands.sort_by(|a, b| {
            let d = b.2 - a.2;
            let d = if d != 0.0 { d } else { b.3 - a.3 };
            d.partial_cmp(&0.0).unwrap_or(std::cmp::Ordering::Equal)
        });
        let items: Vec<(String, String)> = cands.into_iter().take(STYLE_EXEMPLAR_POOL).map(|(t, x, _, _)| (t, x)).collect();
        *self.exemplar_cache.lock().unwrap() = if items.is_empty() { None } else { Some((now, items.clone())) };
        items
    }

    pub fn generate_review(
        &self,
        item: &ReviewItem,
        rating: Option<f64>,
        top_reviews: &[String],
        tone: &str,
        shape_seed: Option<u32>,
    ) -> Draft {
        let cfg = self.gemini_config();
        gemini::generate_review(&cfg, item, rating, top_reviews, tone, shape_seed, &|| self.style_exemplars_for())
    }

    // ------------------------------------------------------------------
    // Sync
    // ------------------------------------------------------------------

    pub fn process_payload(&self, payload: &mut Value) -> Result<(), String> {
        if self.notifications_enabled {
            notify(&format!("Syncing order {}...", to_str(prop(payload, "order_id"))));
        }
        self.create_or_update_order(payload, true)?;
        let items: Vec<Value> = prop(payload, "items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        if let Err(e) = self.update_price_history(&items) {
            elog!("Failed to update price history: {}", e);
        }
        if self.notifications_enabled {
            notify(&format!("Order {} synced!", to_str(prop(payload, "order_id"))));
        }
        Ok(())
    }

    pub fn create_or_update_order(&self, payload: &mut Value, generate_drafts: bool) -> Result<(), String> {
        self.write_order(payload, generate_drafts, false).map(|_| ())
    }

    /// Write the note of an order that `find_order_file` has just not found. When it has turned
    /// up since, it stays as it is, and this gives false.
    pub fn create_order(&self, payload: &mut Value) -> Result<bool, String> {
        self.write_order(payload, false, true)
    }

    fn write_order(&self, payload: &mut Value, generate_drafts: bool, only_new: bool) -> Result<bool, String> {
        match payload {
            Value::Null => return Err("Cannot set properties of null (setting 'items')".into()),
            Value::Object(m) => {
                if !matches!(m.get("items"), Some(Value::Array(_))) {
                    m.insert("items".into(), Value::Array(Vec::new()));
                }
                let items = m["items"].as_array().cloned().unwrap_or_default();
                let deduped = notes::dedupe_items_by_asin(&items, m.get("order_id"));
                m.insert("items".into(), Value::Array(deduped));
            }
            Value::Array(_) => {}
            // Strict-mode JS: `payload.items = []` on a primitive throws.
            other => {
                let kind = match other {
                    Value::Bool(_) => "boolean",
                    Value::Number(_) => "number",
                    _ => "string",
                };
                return Err(format!("Cannot create property 'items' on {} '{}'", kind, to_str(Some(other))));
            }
        }
        let order_id = notes::sanitize_id(prop(payload, "order_id"));
        if !notes::is_safe_id(&order_id) {
            return Err("Invalid order_id".into());
        }
        let items: Vec<Value> = prop(payload, "items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        if items.iter().any(Value::is_null) {
            return Err("Cannot read properties of null (reading 'image')".into());
        }
        // When the note was saved in the dashboard, in an editor or by another computer meanwhile,
        // or has only now arrived, start again from what it says now, without another draft.
        let mut pictures = Vec::new();
        for n in 0..5 {
            match self.try_order(payload, items.clone(), &order_id, generate_drafts && n == 0, only_new, &mut pictures, n == 4) {
                Err(Stop::Changed) if only_new => return Ok(false),
                Err(Stop::Changed) => {}
                Err(Stop::Why(why)) => return Err(why),
                Ok(written) => return Ok(written),
            }
        }
        Err(format!("Order-{}.md was not changed, because another program keeps writing to it. Sync again.", order_id))
    }

    /// In the `last` try no other request can change the note between the first look and the write. It
    /// takes the `pictures` of the one before, so that nobody waits for them.
    #[allow(clippy::too_many_arguments)]
    fn try_order(
        &self,
        payload: &Value,
        mut items: Vec<Value>,
        order_id: &str,
        generate_drafts: bool,
        only_new: bool,
        pictures: &mut Vec<Option<Value>>,
        last: bool,
    ) -> Result<bool, Stop> {
        let editing = last.then(|| self.edit());
        let mut folder = "Orders".to_string();
        if js_truthy(prop(payload, "date")) {
            if let Some(t) = jsdate::parse(&to_str(prop(payload, "date")).replacen("Ordered on ", "", 1)) {
                let p = jsdate::local_parts(t);
                folder = format!("Orders/{}/{:02}-{}", p.year, p.month0 + 1, jsdate::MONTH_NAMES[p.month0 as usize]);
            }
        }
        // No walk through the notes follows a link, so a note behind one would not be seen again.
        let above: Vec<&str> = folder.match_indices('/').map(|(at, _)| &folder[..at]).chain([&folder[..]]).collect();
        let is_link = |dir: &&&str| **dir != "Orders" && self.vault_path(dir).symlink_metadata().is_ok_and(|md| md.is_symlink());
        let no_links = || match above.iter().find(is_link) {
            Some(dir) => {
                Err(format!("{} in your notes folder is a link to another folder. Make it a folder of its own, then sync again.", dir))
            }
            None => Ok(()),
        };
        no_links()?;
        self.ensure_folder_exists(&folder);
        let note = format!("Order-{}.md", order_id);
        let file_path = self.vault_path(&folder).join(&note);

        // A note already where this one belongs is the one to update, and is never replaced by
        // another copy.
        let find =
            || if file_path.is_file() { Some(file_path.clone()) } else { self.finder.find_anew(&self.notes_path.join("Orders"), &note) };
        let existing_file = if only_new { None } else { find() };
        let read = |file: &Path| match read_text(file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(Stop::Changed),
            text => text.map_err(|e| Stop::Why(io_msg(&e))),
        };
        let existing = match &existing_file {
            Some(file) => read(file)?,
            None => String::new(),
        };
        let layout = Layout::read(&existing);
        let list = |field: &str| {
            let values = notes::values(notes::frontmatter(&existing).unwrap_or_default(), field, &layout.products);
            values.map_err(|why| format!("{} was not changed, because {}. Give each product one entry, then sync again.", note, why))
        };
        let (ratings, votes, tones) = (list("rating")?, list("helpful_votes")?, list("tone")?);
        let named: Vec<_> = items.iter().map(|i| (to_str_or_empty(prop(i, "asin")), lists::flat(&to_str(prop(i, "name"))))).collect();
        let mut placed = layout.place(&named);
        // A product that the order no longer lists stays, unless all that the note has of it is the
        // app's. When it may be one that the order does list, nobody can tell which.
        let listed = items.len();
        let open: Vec<&String> = named.iter().zip(&placed).filter(|(_, place)| place.is_none()).map(|((asin, _), _)| asin).collect();
        for place in owned::held(&existing, &layout) {
            let section = &layout.sections[place];
            if placed.contains(&Some(place)) || open.iter().any(|asin| *asin == layout.asin(section)) {
                continue;
            }
            let value = |field: &str| list(field).map(|all| section.product.and_then(|n| all.get(n)).cloned().unwrap_or_default());
            items.push(json!({
                "asin": layout.asin(section),
                "name": section.name,
                "brand": value("brand")?,
                "current_price": value("price")?,
                "link": value("url")?,
                "image": section.image,
                "features": section.features,
            }));
            placed.push(Some(place));
        }
        let mut order = payload.clone();
        order["items"] = json!(items);

        // First all that needs no picture and no draft, so that a note which has to stay as it is
        // costs neither.
        let mut extras = Vec::new();
        let mut changes = Vec::new();
        // The items that get a draft, with the stars in their review and the line with these. When
        // nobody can tell how many stars a line means, it still stays.
        let mut undrafted = Vec::new();
        let mut imported = Vec::new();
        for (n, (item, place)) in items.iter().zip(&placed).enumerate() {
            let section = place.map(|place| &layout.sections[place]);
            let asin = notes::sanitize_id(prop(item, "asin"));
            let written = section.map_or("", Section::review);
            let mut stars = (notes::written_rating(written), notes::rating_line(written));
            let own = notes::own_review(written);
            let title_ok = js_truthy(prop(item, "review_title")) && prop(item, "review_title") != Some(&json!("Unknown"));
            let text_ok = js_truthy(prop(item, "review_text")) && prop(item, "review_text") != Some(&json!("Unknown"));
            let is_posted = js_truthy(prop(item, "is_reviewed")) && title_ok && text_ok;
            let was_posted = section.is_some_and(|s| s.posted);
            let picture = to_str_or_empty(prop(item, "image"));
            let mut change = Change { from: place.map(Place::Section), to: Place::Section(n), picture, ..Change::default() };
            if is_posted && !was_posted {
                change.also(What::Posted);
            }

            let template = own.as_deref().is_some_and(notes::is_template_draft);
            let is_draft = !is_posted && !was_posted && n < listed && !self.gemini_api_key.is_empty() && generate_drafts;
            // Only words that the app can tell to be its own make room for others.
            let import = is_posted && own.as_deref().is_none_or(|own| self.wrote(&file_path, &asin, own));
            if import || is_draft && (own.is_none() || template) {
                change.adds.push(What::Words);
                if own.is_some() {
                    change.drops.push(What::Words);
                }
                if notes::made_up_stars(written) {
                    stars = (None, None);
                    change.drops.push(What::Stars);
                }
                if is_draft {
                    undrafted.push((n, stars.clone()));
                }
            }
            let review = if import {
                let (title, text) = (to_str_or_empty(prop(item, "review_title")), to_str_or_empty(prop(item, "review_text")));
                let review = with_rating(stars.1, &title, &text);
                imported.push((asin, notes::review_lines(&title, &text)));
                change.review = Some((title, text, None));
                review
            } else if let Some(own) = own {
                own
            } else if let Some(line) = notes::rating_line(written) {
                notes::PLACEHOLDER.replace("**Rating:** ", &line)
            } else {
                notes::PLACEHOLDER.to_string()
            };

            // This item's place in the lists of the note (strict equality: only a string ASIN
            // can match).
            let asin_index = section.and_then(|s| s.product).or_else(|| match prop(item, "asin") {
                Some(Value::String(a)) if !a.is_empty() => layout.products.iter().position(|x| x == a),
                _ => None,
            });
            let kept = |list: &[String]| asin_index.and_then(|i| list.get(i)).filter(|v| !v.is_empty()).cloned();
            let mut rating: Option<Value> = prop(item, "review_rating").cloned();
            if js_truthy(rating.as_ref()) {
                change.also(What::Rating);
            } else {
                rating = kept(&ratings).map(Value::String).or(rating);
            }
            let mut helpful_votes = notes::non_negative_int(prop(item, "helpful_votes"));
            if helpful_votes.is_some() {
                change.also(What::Votes);
            } else {
                helpful_votes = kept(&votes).and_then(|v| notes::non_negative_int_str(Some(&v)));
            }
            let typed = |text: Option<&str>| text.unwrap_or_default().replace("\r\n", "\n");
            // Lines below a name can be the rest of a long one. When they are not, somebody typed them,
            // or Amazon has given the product another name. They stay in either case.
            let name = section.filter(|s| n >= listed || !s.below_name.is_empty() && s.whole_name() != named[n].1);
            let name = name.map(|s| {
                let first = if n < listed { &named[n].1 } else { s.name };
                format!("{}\n{}", first, typed(Some(s.below_name))).trim_end().to_string()
            });
            extras.push(ItemExtra {
                image: None,
                review: Some(review),
                posted: is_posted || was_posted,
                mark: section.map_or("", |s| s.mark).to_string(),
                rating: Some(rating.filter(|v| !v.is_null()).unwrap_or_else(|| json!(""))),
                helpful_votes,
                tone: kept(&tones).unwrap_or_default(),
                features: section.and_then(|s| notes::kept_features(s.features)),
                name,
                above: typed(section.map(|s| s.above)),
                remark: typed(section.map(|s| s.remark)),
                below: typed(section.map(|s| s.below)),
            });
            changes.push(change);
        }
        // Use the actual destination, including a previous location when moving a note into its
        // new month failed.
        let build = |target: &Path, extras: &[ItemExtra]| {
            let folder = target.parent().and_then(|dir| dir.strip_prefix(self.vault_path("Orders")).ok());
            let depth = folder.map_or(0, |rel| rel.components().count());
            notes::keep_properties(notes::build_note(&order, extras, depth, &self.marketplace), &existing)
        };
        check_note(&file_path, &existing, &build(&file_path, &extras), &changes)?;

        let context = self.update_review_context(&items[..listed]);
        if !last {
            pictures.clear();
        }
        for (n, (item, extra)) in items.iter().zip(&mut extras).enumerate() {
            let image = prop(item, "image");
            if n == pictures.len() && n < listed {
                pictures.push(self.download_image(image, prop(item, "asin")));
            }
            extra.image = if n < listed { pictures[n].clone() } else { image.cloned() };
        }
        for (n, (rating, line)) in undrafted {
            let item = &items[n];
            let (asin_key, asin) = (to_str_or_empty(prop(item, "asin")), notes::sanitize_id(prop(item, "asin")));
            let top: Vec<String> = context
                .get(&asin_key)
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                .unwrap_or_default();
            let kept = self.prepare_draft_record().and_then(|_| {
                let draft = self.generate_review(&ReviewItem::from_payload(item), rating, &top, "balanced", None);
                if js_truthy(Some(&draft.text)) {
                    let (title, text) = (to_str(Some(&draft.title)), notes::safe_review_text(&to_str(Some(&draft.text))));
                    // The rating is the owner's to give: write only one that was already there.
                    let before = extras[n].review.replace(with_rating(line, &title, &text));
                    changes[n].review = Some((title.clone(), text.clone(), None));
                    let checked = check_note(&file_path, &existing, &build(&file_path, &extras), &changes);
                    if let Err(why) = checked.and_then(|_| self.remember_generated_draft(&file_path, &asin, &title, &text)) {
                        (extras[n].review, changes[n].review) = (before, None);
                        return Err(why);
                    }
                }
                Ok(())
            });
            if let Err(why) = kept {
                elog!("No review draft for {}; the next sync tries again. {}", asin_key, why);
            }
        }

        // Images and drafts take time, and the note can have changed. It may have moved to another
        // folder.
        let _editing = editing.unwrap_or_else(|| self.edit());
        no_links()?;
        let now = find();
        if only_new && now.is_some() {
            return Ok(false);
        }
        // One that was there can have moved while the folders were listed, and be in one of them.
        let same = match &now {
            // Another program may have it open, perhaps to change it. The next sync tries again.
            Some(file) => read(file)? == existing,
            None => existing_file.is_none(),
        };
        if !same {
            return Err(Stop::Changed);
        }
        if now.as_ref() == Some(&file_path) && build(&file_path, &extras) == existing {
            // Nothing to write. The dashboard goes by the time of the file to say when the last sync was.
            let file = std::fs::File::options().write(true).open(&file_path);
            let _ = file.and_then(|file| file.set_modified(std::time::SystemTime::now()));
        } else {
            self.replace_note(now.as_deref(), &file_path, &existing, &|target| build(target, &extras), &changes)?;
        }
        self.remember_posted(&file_path, &imported);
        Ok(true)
    }

    /// Write a note, over the one at `from` when there is one. This is the only way to do that:
    /// the old text and the one that is written are compared first, and when something of the
    /// owner's would be lost or change hands, the old file stays as it is.
    fn replace_note(
        &self,
        from: Option<&Path>,
        to: &Path,
        old: &str,
        new: &dyn Fn(&Path) -> String,
        changes: &[Change],
    ) -> Result<(), Stop> {
        let mut target = to;
        let text = loop {
            let text = new(target);
            check_note(target, old, &text, changes)?;
            let Some(from) = from.filter(|from| *from != target) else { break text };
            match swap::rename_new(from, target) {
                Ok(()) => break text,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound || target.is_file() => return Err(Stop::Changed),
                Err(e) => {
                    elog!("Failed to move file to new folder: {}", e);
                    target = from;
                }
            }
        };
        let written = swap::replace(target, from.map(|_| old), &text);
        // A note that is only half there stays beside the copy that has all of it.
        let whole = matches!(written, Err(swap::Failed::Changed | swap::Failed::Io(_)));
        if let Some(from) = from.filter(|from| whole && *from != target) {
            if let Err(e) = swap::rename_new(target, from) {
                elog!("Failed to move file back to its folder: {}", e);
            }
        }
        [from, Some(target)].into_iter().flatten().for_each(|path| self.forget(path));
        written.map_err(|e| match e {
            swap::Failed::Changed => Stop::Changed,
            swap::Failed::Io(e) => {
                let from_system = if e.raw_os_error().is_some() { "the app could not write to it: " } else { "" };
                Stop::Why(format!("{} was not written, because {}{}", file_name_str(target), from_system, io_msg(&e)))
            }
            swap::Failed::Half(why) => Stop::Why(format!("{}: {}", file_name_str(target), why)),
        })
    }

    /// Write a change to one product into its note. `old` is what the note says now.
    pub fn change_note(&self, file: &Path, old: &str, new: &str, change: Change) -> Result<(), String> {
        if old == new {
            return Ok(());
        }
        self.replace_note(Some(file), file, old, &|_| new.to_string(), &[change]).map_err(|stop| match stop {
            Stop::Changed => {
                format!("{} was changed by another program at this moment, so it was left alone. Try again.", file_name_str(file))
            }
            Stop::Why(why) => why,
        })
    }

    // ------------------------------------------------------------------
    // Generated drafts: the extension fills Amazon's form only from words
    // the owner has changed or written.
    // ------------------------------------------------------------------

    fn generated_drafts_file(&self) -> PathBuf {
        self.notes_path.join(GENERATED_DRAFTS)
    }

    fn load_generated_drafts(&self) -> Result<IndexSet<String>, RecordError> {
        let lost = |how: &str| RecordError {
            lost: true,
            why: format!("{} in your notes folder is {}. Restart the app to make a new one.", GENERATED_DRAFTS, how),
        };
        let parse = |text: String| -> Option<IndexSet<String>> {
            js::json_parse(&text)?.as_array()?.iter().map(|key| key.as_str().map(String::from)).collect()
        };
        match read_text(&self.generated_drafts_file()) {
            Ok(text) => {
                let mut keys = parse(text).ok_or_else(|| lost("damaged"))?;
                // When two computers write the record, sync programs keep one as it is and give the
                // other a longer name.
                for e in read_dir_sorted(&self.notes_path).unwrap_or_default() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name != GENERATED_DRAFTS && name.starts_with(".generated-drafts") && name.ends_with(".json") {
                        keys.extend(read_text(&e.path()).ok().and_then(parse).unwrap_or_default());
                    }
                }
                Ok(keys)
            }
            // The app makes the record before it asks for its first draft.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !gemini::usage_path(&self.notes_path).exists() => Ok(IndexSet::new()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(lost("missing")),
            Err(e) => Err(RecordError { lost: false, why: in_use("read", &e) }),
        }
    }

    /// What the app knows of the drafts it wrote, read once for a whole answer.
    pub fn draft_record(&self) -> DraftRecord {
        let failure = self.draft_failure.lock().unwrap();
        match self.load_generated_drafts() {
            Ok(keys) => DraftRecord {
                keys,
                readable: true,
                problem: failure
                    .as_ref()
                    .map(|why| format!("The last review draft was left out, because the app could not record it. {}", why)),
            },
            Err(e) => DraftRecord {
                keys: IndexSet::new(),
                readable: false,
                problem: Some(format!("The app cannot tell which reviews you have edited, so it offers none to Amazon's form. {}", e.why)),
            },
        }
    }

    /// Make sure that a draft can be recorded, before a request is spent on one.
    pub fn prepare_draft_record(&self) -> Result<(), String> {
        self.update_draft_record(&[])
    }

    /// Record a draft before it goes into a note. When this fails the draft must not be
    /// written: later it would pass for the owner's own words.
    pub fn remember_generated_draft(&self, note: &Path, asin: &str, title: &str, text: &str) -> Result<(), String> {
        let whole = notes::review_key(&file_name_str(note), asin, &notes::review_lines(title, text));
        self.update_draft_record(&notes::draft_key(text).into_iter().chain(whole).collect::<Vec<_>>())
    }

    /// Record the reviews that came from Amazon for these products of a note, so that a newer text
    /// from there can take their place as long as nobody changes them here. What is not recorded is
    /// the owner's.
    pub fn remember_posted(&self, note: &Path, reviews: &[(String, String)]) {
        let _recording = self.draft_failure.lock().unwrap();
        let Ok(mut keys) = self.load_generated_drafts() else { return };
        let before = keys.len();
        keys.extend(reviews.iter().filter_map(|(asin, review)| notes::review_key(&file_name_str(note), asin, review)));
        if keys.len() > before {
            if let Err(e) = self.save_generated_drafts(&keys) {
                log!("A review from Amazon counts as your own words from now on. {}", e);
            }
        }
    }

    /// Whether the app can tell that the review of this product in this note is its own: a template,
    /// a draft or a review from Amazon that nobody has changed. The rating may be the owner's.
    pub fn wrote(&self, note: &Path, asin: &str, review: &str) -> bool {
        let recorded = || {
            let record = self.draft_record();
            record.wrote(note, asin, &notes::without_rating(review)) || record.wrote(note, asin, review)
        };
        notes::is_template_draft(review) || recorded()
    }

    fn save_generated_drafts(&self, keys: &IndexSet<String>) -> Result<(), String> {
        let body = js::stringify(&json!(keys.iter().collect::<Vec<_>>())) + "\n";
        write_atomic(&self.generated_drafts_file(), body.as_bytes(), true).map_err(|e| in_use("written", &e))
    }

    fn update_draft_record(&self, new: &[String]) -> Result<(), String> {
        let mut failure = self.draft_failure.lock().unwrap();
        // After a failure, find out whether the record can be written again before a request is spent.
        let try_again = failure.is_some();
        let update = || {
            let (mut keys, mut save) = match self.load_generated_drafts() {
                Ok(keys) => (keys, !self.generated_drafts_file().exists()),
                Err(e) if e.lost => {
                    // Only the words, which keep a review from Amazon's form. For a write that proves
                    // nothing.
                    let unposted = self.reviews()?.into_iter().filter(|(posted, _)| !posted);
                    let keys = unposted.filter_map(|(_, text)| notes::draft_key(&text)).chain([WHOLE_DRAFTS.to_string()]);
                    (keys.collect(), true)
                }
                Err(e) => return Err(e.why),
            };
            if !keys.contains(WHOLE_DRAFTS) {
                // Reviews that count as unedited by the words before such a line still do.
                let earlier = if keys.is_empty() { Ok(Vec::new()) } else { self.reviews() };
                if let Ok(reviews) = earlier {
                    let is_known = |text: &str| {
                        [notes::draft_key(text), notes::earlier_draft_key(text)].iter().flatten().any(|key| keys.contains(key))
                    };
                    let known = reviews.iter().filter(|(_, text)| is_known(text));
                    let whole: Vec<_> = known.filter_map(|(_, text)| notes::draft_key(text)).collect();
                    keys.extend(whole.into_iter().chain([WHOLE_DRAFTS.to_string()]));
                    save = true;
                }
            }
            for key in new {
                save |= keys.insert(key.clone());
            }
            save |= try_again;
            if save {
                self.save_generated_drafts(&keys)?;
            }
            Ok(())
        };
        let result = update();
        *failure = result.clone().err();
        result
    }

    /// Every review: whether it is posted, and its words, from the same notes that the review form
    /// reads.
    fn reviews(&self) -> Result<Vec<(bool, String)>, String> {
        let mut reviews = Vec::new();
        for file in self.walk_orders().into_iter().filter(|f| f.to_string_lossy().ends_with(".md")) {
            let content = read_text(&file).map_err(|e| format!("{} cannot be read ({}).", file_name_str(&file), io_msg(&e)))?;
            reviews.extend(Layout::read(&content).sections.iter().map(|s| (s.posted, notes::title_and_text(s.review()).1)));
        }
        Ok(reviews)
    }

    /// Earlier versions did not record what they generated. The first time this one opens notes
    /// that have had Gemini drafts, or when the record was lost, it cannot tell which reviews
    /// the owner has changed, so all that are not posted yet count as unedited.
    pub fn record_earlier_drafts(&self) {
        match self.load_generated_drafts() {
            Ok(keys) if !keys.is_empty() && !keys.contains(WHOLE_DRAFTS) => {
                if let Err(why) = self.update_draft_record(&[]) {
                    elog!("Failed to update the record of the drafts so far. {}", why);
                }
                return;
            }
            Err(e) if e.lost => {}
            _ => return,
        }
        match self.update_draft_record(&[]) {
            Ok(()) => log!("Reviews that are not posted yet count as unedited until you change a word in them."),
            Err(why) => elog!("Failed to record the drafts so far. {}", why),
        }
    }

    // ------------------------------------------------------------------
    // Scan (per-file parse cache)
    // ------------------------------------------------------------------

    #[cfg(test)]
    pub fn last_scan_stats(&self) -> (usize, usize) {
        let s = self.scan.lock().unwrap();
        (s.walked, s.reparsed)
    }

    pub fn asset_images(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        let Ok(entries) = read_dir_sorted(&self.notes_path.join("Orders").join("assets")) else { return map };
        for e in entries {
            if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(dot) = name.rfind('.') else { continue };
            if dot == 0 {
                continue;
            }
            let ext = name[dot + 1..].to_lowercase();
            if asset_type(&ext).is_none() {
                continue;
            }
            map.entry(name[..dot].to_string()).or_insert_with(|| format!("assets/{}", name));
        }
        map
    }

    fn refresh_scan(&self, cache: &mut ScanCache) {
        // The size and time come from the folder listing: on Windows that saves opening every note.
        let mut files = self.walk_orders_with(|path, e| {
            let name = file_name_str(&path);
            (name.starts_with("Order-") && name.ends_with(".md")).then(|| (path, e.metadata()))
        });
        files.retain(Option::is_some);
        let images = self.asset_images();
        let image_for = |asin: &str| images.get(&notes::sanitize_id_str(asin)).cloned();
        if cache.images != images {
            for it in cache.files.values_mut().filter_map(|e| e.parsed["items"].as_array_mut()).flatten() {
                it["image"] = json!(it["asin"].as_str().and_then(image_for));
            }
        }
        let mut seen = HashSet::new();
        let mut reparsed = 0;
        for (file, md) in files.iter().flatten() {
            seen.insert(file);
            let Ok(md) = md else { continue };
            let mt = mtime_ms(md);
            if let Some(c) = cache.files.get(file) {
                if c.mtime_ms == mt && c.size == md.len() {
                    continue;
                }
            }
            let Ok(content) = read_text(file) else {
                cache.files.shift_remove(file);
                continue;
            };
            let rel = file
                .strip_prefix(&self.notes_path)
                .map(|p| p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"))
                .unwrap_or_default();
            match notes::parse_note(&content, &rel, js::math_round(mt), &image_for) {
                Some(p) => {
                    let entry = CacheEntry { mtime_ms: mt, size: md.len(), sort_key: p.sort_key, parsed: p.order };
                    cache.files.insert(file.clone(), entry);
                }
                None => {
                    cache.files.shift_remove(file);
                }
            }
            reparsed += 1;
        }
        cache.files.retain(|k, _| seen.contains(k));
        cache.walked = files.len();
        cache.reparsed = reparsed;
        cache.images = images;
    }

    /// The toolbar popup only needs the count and newest modification.
    /// Skip sorting and copying the notes, names, images and review data.
    pub fn archive_summary(&self) -> (usize, Option<f64>) {
        let mut cache = self.scan.lock().unwrap();
        self.refresh_scan(&mut cache);
        let newest = cache.files.values().map(|entry| js::math_round(entry.mtime_ms)).filter(|ms| *ms > 0.0).reduce(f64::max);
        (cache.files.len(), newest)
    }

    /// Parsed orders, newest first.
    pub fn scan_notes(&self) -> Vec<Value> {
        self.scan_notes_mut(|_| {})
    }

    /// Scan, then let `f` annotate the cached order objects in place (the
    /// /api/orders route adds fields that later scans keep, as in the Node
    /// server), and return copies.
    pub fn scan_notes_mut(&self, f: impl FnOnce(&mut Vec<&mut Value>)) -> Vec<Value> {
        let mut cache = self.scan.lock().unwrap();
        self.refresh_scan(&mut cache);
        let mut entries: Vec<&mut CacheEntry> = cache.files.values_mut().collect();
        entries.sort_by(|a, b| {
            let d = b.sort_key - a.sort_key;
            d.partial_cmp(&0.0).unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut orders: Vec<&mut Value> = entries.into_iter().map(|e| &mut e.parsed).collect();
        f(&mut orders);
        orders.into_iter().map(|v| v.clone()).collect()
    }

    /// Dashboard edits identify a single order. Keep product-only requests
    /// compatible with existing clients, but never fall back to another order
    /// if a targeted note has gone missing or no longer contains the product.
    pub fn review_note(&self, asin: &str, order: Option<&Value>) -> Option<(PathBuf, String)> {
        let Some(order) = order else { return self.find_latest_note_with_asin(asin) };
        let id = order.as_str()?;
        if !notes::is_safe_id(id) {
            return None;
        }
        let file = self.find_order_file(id)?;
        let content = read_text(&file).ok()?;
        notes::listed_asins(&content).contains(asin).then_some((file, content))
    }

    /// The most recently modified note whose frontmatter lists the ASIN. Its callers write to
    /// it, so this reads every note.
    pub fn find_latest_note_with_asin(&self, asin: &str) -> Option<(PathBuf, String)> {
        let mut best: Option<(PathBuf, String, f64)> = None;
        for file in self.walk_orders() {
            if !file.to_string_lossy().ends_with(".md") {
                continue;
            }
            let Ok(content) = read_text(&file) else { continue };
            let Ok(md) = std::fs::metadata(&file) else { continue };
            if !notes::listed_asins(&content).contains(asin) {
                continue;
            }
            let mt = mtime_ms(&md);
            if best.as_ref().map(|b| mt > b.2).unwrap_or(true) {
                best = Some((file, content, mt));
            }
        }
        best.map(|(f, c, _)| (f, c))
    }
}

/// Whether `new` may be written over what a note says, with the reason when it may not.
fn check_note(file: &Path, old: &str, new: &str, changes: &[Change]) -> Result<(), String> {
    owned::check(old, new, changes).map_err(|why| format!("{} was not changed, because {}", file_name_str(file), why))
}

/// A review with the line of its rating, when there is one.
fn with_rating(line: Option<String>, title: &str, text: &str) -> String {
    format!("{}{}", line.map_or(String::new(), |line| line + "\n"), notes::review_lines(title, text))
}

/// JS truthiness of a JSON value (None = undefined).
pub fn js_truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0 && !f.is_nan()).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// An HTTP client with an overall timeout (system TLS on Windows).
pub fn agent(timeout: Duration) -> ureq::Agent {
    let b = ureq::AgentBuilder::new().timeout(timeout);
    #[cfg(windows)]
    let b = match native_tls::TlsConnector::new() {
        Ok(c) => b.tls_connector(std::sync::Arc::new(c)),
        Err(_) => b,
    };
    b.build()
}
