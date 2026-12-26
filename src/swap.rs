//! Putting a new text in the place of a note while editors, sync programs and backups may be at
//! work on the same file. Whatever one of them wrote is either in the text that the app has
//! compared, or the file stays as it is.

use crate::store::{tmp_path, transient};
use std::io::{Error, ErrorKind, Read};
use std::path::Path;
use std::time::Duration;

#[derive(Debug)]
pub enum Failed {
    /// Another program has written, made, moved or removed the file meanwhile.
    Changed,
    Io(Error),
}

/// Write `new` to `path`, where `old` stands. Without an old text there must be no file yet.
pub fn replace(path: &Path, old: Option<&str>, new: &str) -> Result<(), Failed> {
    let tmp = tmp_path(path);
    let written = std::fs::write(&tmp, new).map_err(Failed::Io).and_then(|()| {
        let mut tries = 0;
        loop {
            // An indexer, a virus scanner or an editor may have it open for a moment.
            match put(&tmp, path, old) {
                Err(Failed::Io(e)) if tries < 7 && transient(&e) => tries += 1,
                done => return done,
            }
            std::thread::sleep(Duration::from_millis(50 * tries));
        }
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

fn put(tmp: &Path, path: &Path, old: Option<&str>) -> Result<(), Failed> {
    let gone = |e: Error| if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::AlreadyExists) { Failed::Changed } else { Failed::Io(e) };
    let Some(old) = old else { return rename_new(tmp, path).map_err(gone) };
    // As the last thing before the new file takes its place, look at what is there.
    let mut held = open(path).map_err(gone)?;
    let mut now = Vec::new();
    held.read_to_end(&mut now).map_err(Failed::Io)?;
    if now != old.as_bytes() {
        let same = String::from_utf8_lossy(&now) == old;
        let why = "it has characters that are not UTF-8. Save it as UTF-8 in your editor";
        return Err(if same { Failed::Io(Error::new(ErrorKind::InvalidData, why)) } else { Failed::Changed });
    }
    // Windows lets nobody write to the file until it is replaced. Only NTFS can do that while
    // the file is open.
    if !path.parent().is_some_and(crate::folders::is_local_ntfs) {
        drop(held);
    }
    std::fs::rename(tmp, path).map_err(Failed::Io)
}

/// Open a file so that others can read, move and delete it, and not write to it.
#[cfg(windows)]
fn open(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
    std::fs::File::options().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE).open(path)
}

#[cfg(not(windows))]
fn open(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::open(path)
}

/// Rename a file to a name that nothing has. Unlike `std::fs::rename` this never replaces one.
#[cfg(windows)]
pub fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    // The full path in the form that may be longer than 260 characters.
    let wide = |path: &Path| -> std::io::Result<Vec<u16>> {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return Err(ErrorKind::InvalidInput.into()) };
        Ok(dir.canonicalize()?.join(name).as_os_str().encode_wide().chain([0]).collect())
    };
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: both are strings with a zero at the end that live until the call returns.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::hard_link(from, to) {
        Ok(()) => std::fs::remove_file(from),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(e),
        // Drives without such links.
        Err(_) if std::fs::symlink_metadata(to).is_ok() => Err(ErrorKind::AlreadyExists.into()),
        Err(_) => std::fs::rename(from, to),
    }
}
