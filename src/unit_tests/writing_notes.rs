//! What stands between a new text and the note on the disk: a full drive, a backup that shares the
//! file, a note that nobody may write to, and other changes to it at the same moment.

use super::untidy_notes::{Vault, A, B};
use super::*;
use std::cell::RefCell;
use std::fs;

const LAMP: (&str, &str) = ("Lamp", A);
const BULB: (&str, &str) = ("Bulb", B);

/// The names of the files in a folder.
fn names(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    all.sort();
    all
}

/// A picture that takes its time and does not come. Each time it is asked for, `then` happens.
fn slow_picture(then: impl Fn(usize) + Send + Sync + 'static) -> Mock {
    Mock::new(move |n, _, _| {
        then(n);
        json_reply(404, json!({}))
    })
}

fn with_picture(mock: &Mock) -> Value {
    let mut items = Vault::items();
    items[0]["image"] = json!(format!("{}/lamp.jpg", mock.url));
    items
}

#[test]
fn a_backup_that_shares_the_file_keeps_the_old_text() {
    let v = Vault::written("linked");
    let file = v.store().find_order_file("7-1").unwrap();
    let backup = v.store().notes_path.join("backup.md");
    // Each way to write to a note.
    type Way = fn(&Vault) -> u16;
    let ways: [Way; 3] = [|v| v.save(B, "Second", "Words three.", 4), |v| v.mark(B, true), |v| v.sync_items(&[LAMP]).0];
    for write in ways {
        let before = v.text();
        fs::hard_link(&file, &backup).unwrap();
        assert_eq!(write(&v), 200);
        assert_ne!(v.text(), before);
        assert_eq!(fs::read_to_string(&backup).unwrap(), before);
        assert_eq!(names(file.parent().unwrap()), ["Order-7-1.md"]);
        fs::remove_file(&backup).unwrap();
    }
}

#[test]
fn a_line_typed_while_a_shared_file_is_replaced_stays() {
    thread_local!(static NOTE: RefCell<PathBuf> = RefCell::default());
    let dir = TempDir::new("linked-typed");
    let (note, backup) = (dir.path().join("a.md"), dir.path().join("b.md"));
    fs::write(&note, "one").unwrap();
    fs::hard_link(&note, &backup).unwrap();
    NOTE.set(note.clone());
    // Another program saves when the new file is ready.
    let typing = |file: &fs::File| {
        let note = NOTE.with_borrow(PathBuf::clone);
        if names(note.parent().unwrap()).len() == 4 {
            fs::write(note, "one, and theirs").unwrap();
        }
        file.sync_all()
    };
    let written = swap::write_over(&note, "one", "two", swap::Disk { sync: typing, ..swap::DISK });
    assert!(matches!(written, Err(swap::Failed::Changed)), "{:?}", written);
    assert_eq!((fs::read_to_string(&note).unwrap(), names(dir.path())), ("one, and theirs".into(), vec!["a.md".into(), "b.md".into()]));
}

#[test]
fn a_note_that_is_replaced_during_the_write_is_looked_at_again() {
    let dir = TempDir::new("replaced");
    let note = dir.path().join("a.md");
    fs::write(&note, "one").unwrap();
    let open = |note: &Path| {
        // As on systems that let others move an open file.
        let mut how = fs::File::options();
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut how, 7);
        let file = how.read(true).write(true).open(note)?;
        fs::rename(note, note.with_file_name("away.md"))?;
        fs::write(note, "theirs")?;
        Ok(file)
    };
    let written = swap::write_over(&note, "one", "two", swap::Disk { open, ..swap::DISK });
    assert!(matches!(written, Err(swap::Failed::Changed)), "{:?}", written);
    assert_eq!((fs::read_to_string(&note).unwrap(), names(dir.path())), ("theirs".into(), vec!["a.md".into(), "away.md".into()]));
}

#[test]
fn a_copy_that_somebody_replaced_is_not_deleted() {
    let dir = TempDir::new("their-copy");
    let note = dir.path().join("a.md");
    fs::write(&note, "one").unwrap();
    let open = |note: &Path| {
        fs::write(note.with_file_name("a (copy).txt"), "theirs")?;
        swap::open(note)
    };
    let written = swap::write_over(&note, "one", "two", swap::Disk { open, ..swap::DISK });
    assert!(written.is_ok(), "{:?}", written);
    assert_eq!(fs::read_to_string(dir.path().join("a (copy).txt")).unwrap(), "theirs");
    assert_eq!(fs::read_to_string(&note).unwrap(), "two");
}

#[test]
fn a_drive_that_does_not_keep_the_note_is_no_success() {
    use std::io::{Error, ErrorKind};
    thread_local!(static ASKED: RefCell<usize> = RefCell::default());
    let dir = TempDir::new("drive");
    let (note, copy) = (dir.path().join("a.md"), dir.path().join("a (copy).txt"));
    fs::write(&note, "one").unwrap();
    let write = |sync: fn(&fs::File) -> std::io::Result<()>| swap::write_over(&note, "one", "two", swap::Disk { sync, ..swap::DISK });
    let now = || (fs::read_to_string(&note).unwrap(), copy.exists());
    // It fails before the note is touched.
    assert!(matches!(write(|_| Err(Error::other("gone"))), Err(swap::Failed::Io(_))));
    assert_eq!(now(), ("one".into(), false));
    // It fails when it comes to the note.
    let later = write(|_| {
        ASKED.set(ASKED.take() + 1);
        if ASKED.with_borrow(|n| *n == 1) {
            Ok(())
        } else {
            Err(Error::other("gone"))
        }
    });
    let Err(swap::Failed::Half(why)) = later else { panic!("{:?}", later) };
    assert!(why.contains("gone") && why.contains("\"a (copy).txt\""), "{}", why);
    assert_eq!((now(), fs::read_to_string(&copy).unwrap()), (("two".into(), true), "two".into()));
    // Some drives cannot do it at all. That is no failure.
    fs::remove_file(&copy).unwrap();
    fs::write(&note, "one").unwrap();
    assert!(write(|_| Err(ErrorKind::Unsupported.into())).is_ok());
    assert_eq!(now(), ("two".into(), false));
}

/// Another program holds these bytes of a file: it can be read there, and not written.
#[cfg(windows)]
fn hold(file: &Path, from: usize) -> fs::File {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    extern "system" {
        fn LockFileEx(file: *mut std::ffi::c_void, how: u32, zero: u32, low: u32, high: u32, at: *mut [u64; 4]) -> i32;
    }
    let holder = fs::File::options().read(true).share_mode(7).open(file).unwrap();
    // SAFETY: the handle is open, and the third number is where the bytes begin.
    assert_ne!(unsafe { LockFileEx(holder.as_raw_handle(), 0, 0, 1 << 20, 0, &mut [0, 0, from as u64, 0]) }, 0);
    holder
}

/// As on a full drive: what the note already has can be written, and not one sign more.
#[cfg(windows)]
#[test]
fn a_longer_text_that_has_no_room_leaves_the_old_one() {
    let dir = TempDir::new("no-room");
    let note = dir.path().join("a.md");
    fs::write(&note, "old words").unwrap();
    let _holder = hold(&note, "old words".len());
    let written = swap::replace(&note, Some("old words"), "old words and a few new ones");
    assert!(matches!(written, Err(swap::Failed::Io(_))), "{:?}", written);
    assert_eq!((fs::read(&note).unwrap(), names(dir.path())), (b"old words".to_vec(), vec!["a.md".into()]));
    // When the drive has perhaps not kept the old text either, the copy stays.
    let sync = |file: &fs::File| {
        let new = file.metadata()?.len() > 9;
        new.then_some(()).ok_or_else(|| std::io::Error::other("gone"))
    };
    let written = swap::write_over(&note, "old words", "old words and a few new ones", swap::Disk { sync, ..swap::DISK });
    assert!(matches!(written, Err(swap::Failed::Half(_))), "{:?}", written);
    assert_eq!(fs::read_to_string(dir.path().join("a (copy).txt")).unwrap(), "old words and a few new ones");
}

/// The message names the file that has all of the text, and that one is beside the note.
#[cfg(windows)]
#[test]
fn a_note_that_is_half_written_stays_beside_its_copy() {
    let v = Vault::written("half-moved");
    let (month, old) = (v.store().find_order_file("7-1").unwrap(), v.store().notes_path.join("Orders/Order-7-1.md"));
    fs::rename(&month, &old).unwrap();
    let holder = hold(&old, 0);
    let (status, why) = v.sync_items(&[LAMP]);
    drop(holder);
    assert!(status != 200 && why.contains("Order-7-1.md") && why.contains("\"Order-7-1 (copy).txt\" in the same folder"), "{}", why);
    assert_eq!((names(month.parent().unwrap()), old.exists()), (vec!["Order-7-1 (copy).txt".to_string(), "Order-7-1.md".into()], false));
    assert!(fs::read_to_string(month.with_file_name("Order-7-1 (copy).txt")).unwrap().contains("Words one."));
}

#[test]
fn a_note_marked_as_read_only_is_named_at_once() {
    let v = Vault::written("read-only");
    assert_eq!(v.sync_items(&[LAMP, BULB]).0, 200);
    let file = v.store().find_order_file("7-1").unwrap();
    let mark = |on: bool| {
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        permissions.set_readonly(on);
        fs::set_permissions(&file, permissions).unwrap();
    };
    mark(true);
    let start = std::time::Instant::now();
    let before = v.text();
    let mut arriving = order("7-1", json!([widget(A)]));
    arriving["status"] = json!("Arriving");
    let answer = v.answer("/api/sync", arriving.clone());
    v.refuses(answer, &before, "Order-7-1.md was not written, because it is marked as read-only.");
    assert_ne!(v.save(B, "Mine", "Other words.", 1), 200);
    assert_eq!((v.text(), start.elapsed() < Duration::from_secs(2)), (before, true));
    // A sync that has nothing to write has nothing to say either.
    assert_eq!(v.sync_items(&[LAMP, BULB]), (200, String::new()));
    mark(false);
    assert_eq!(v.answer("/api/sync", arriving), (200, String::new()));
}

/// Each picture that does not come gives the dashboard time to save something.
#[test]
fn a_sync_ends_however_often_the_dashboard_saves() {
    let v = Vault::written("busy");
    let (url, agent) = (v.site.url.clone(), v.site.agent.clone());
    let mock = slow_picture(move |n| {
        let save = json!({ "asin": B, "orderId": "7-1", "title": "Second", "text": format!("Save {}.", n), "rating": 5 });
        agent.post(&format!("{}/api/save-review", url)).set("Content-Type", "application/json").send_string(&js::stringify(&save)).unwrap();
    });
    let mut arriving = order("7-1", with_picture(&mock));
    arriving["status"] = json!("Arriving");
    assert_eq!(v.answer("/api/sync", arriving), (200, String::new()));
    assert!(v.text().contains("**Status:** Arriving") && v.item(B)["reviewText"] == "Save 3.", "{}", v.text());
    // The fifth and last try goes without waiting for it once more.
    assert_eq!(mock.calls.lock().unwrap().len(), 4);
}

/// The last try lets no save come between its look at the note and the write.
#[test]
fn a_sync_ends_while_the_dashboard_saves_all_the_time() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let v = Vault::written("saving");
    let done = AtomicBool::new(false);
    let failed: Vec<(u16, String)> = std::thread::scope(|scope| {
        for name in ["one", "two", "three"] {
            let (url, agent, done) = (v.site.url.clone(), v.site.agent.clone(), &done);
            scope.spawn(move || {
                for n in 0.. {
                    let text = format!("Save {} of {}.", n, name);
                    let save = json!({ "asin": B, "orderId": "7-1", "title": "Second", "text": text, "rating": 5 });
                    let sent = agent.post(&format!("{}/api/save-review", url)).set("Content-Type", "application/json");
                    if sent.send_string(&js::stringify(&save)).is_err() || done.load(Ordering::SeqCst) {
                        return;
                    }
                }
            });
        }
        let answers = (0..5).map(|n| {
            let mut arriving = order("7-1", Vault::items());
            arriving["status"] = json!(format!("Arriving {}", n));
            v.answer("/api/sync", arriving)
        });
        let failed = answers.filter(|answer| answer.0 != 200).collect();
        done.store(true, Ordering::SeqCst);
        failed
    });
    assert!(failed.is_empty(), "{:?}", failed);
    assert!(v.text().contains("**Status:** Arriving 4") && v.text().contains("**Review:** Save "), "{}", v.text());
}

#[test]
fn a_month_that_becomes_a_link_during_a_sync_is_named() {
    let v = Vault::written("link-later");
    let file = v.store().find_order_file("7-1").unwrap();
    let (month, elsewhere) = (file.parent().unwrap().to_path_buf(), v.store().notes_path.join("elsewhere"));
    let (from, to, link) = (month.clone(), elsewhere.clone(), v.store().notes_path.join("link"));
    super::typed_by_hand::link_folder(&elsewhere, &link);
    let mock = slow_picture(move |n| {
        if n == 0 {
            for (from, to) in [(&from, &to), (&link, &from)] {
                // Another program may look into the folder.
                while fs::rename(from, to).is_err() {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    });
    let before = v.text();
    let mut arriving = order("7-1", with_picture(&mock));
    arriving["status"] = json!("Arriving");
    let (status, why) = v.answer("/api/sync", arriving);
    assert!(status != 200 && why.contains("Orders/2026/08-August"), "{} {}", status, why);
    assert_eq!((fs::read_to_string(elsewhere.join("Order-7-1.md")).unwrap(), names(&elsewhere).len()), (before, 1));
    super::typed_by_hand::remove_link(&month);
}

/// Only its time is new. By that the dashboard says when the last sync was.
#[test]
fn a_note_with_nothing_new_is_not_written() {
    let v = Vault::written("unchanged");
    assert_eq!(v.sync_items(&[LAMP, BULB]).0, 200);
    let file = v.store().find_order_file("7-1").unwrap();
    let backup = v.store().notes_path.join("backup.md");
    fs::hard_link(&file, &backup).unwrap();
    let long_ago = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    fs::File::options().write(true).open(&file).unwrap().set_modified(long_ago).unwrap();
    let before = v.text();
    assert_eq!(v.sync_items(&[LAMP, BULB]), (200, String::new()));
    let last = v.site.get("/api/orders")["lastSyncAt"].as_f64().unwrap();
    assert!(jsdate::now_ms() as f64 - last < 60_000.0, "{}", last);
    // It is still the same file, so what is written to one name is in the other.
    assert_eq!((v.text(), names(file.parent().unwrap()).len()), (before, 1));
    fs::write(&backup, "the same file").unwrap();
    assert_eq!(v.text(), "the same file");
}
