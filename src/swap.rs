//! Writing a note while editors, sync programs and backups may be at work on the same one. The
//! last look and the write go through one open file. So they are about the same file, wherever it
//! is by then, and whatever another program has put in its place stays as it is.
//!
//! On Windows nobody else can write, move, replace or delete the file between the two. Other
//! systems have no such lock: there, what a program writes into this very file in the moment
//! between them is lost.
//!
//! Only a file with more names than one is not written to, see `over_links`.

use crate::store::{file_name_str, tmp_path, transient};
use std::fs::File;
use std::io::{Error, ErrorKind, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{RwLock, RwLockReadGuard};
use std::time::Duration;

#[derive(Debug)]
pub enum Failed {
    /// Another program has written, made, moved or removed the file meanwhile.
    Changed,
    Io(Error),
    /// The file may have only a part of the text. This says where the whole is.
    Half(String),
}

/// How a note is opened and how it gets to the disk. Both can be others in the tests.
#[derive(Clone, Copy)]
pub struct Disk {
    pub open: fn(&Path) -> std::io::Result<File>,
    pub sync: fn(&File) -> std::io::Result<()>,
}

pub const DISK: Disk = Disk { open, sync: File::sync_all };

impl Disk {
    /// Wait until the disk has it all. A drive that cannot be asked for that is no failure.
    fn keep(&self, file: &File) -> std::io::Result<()> {
        let cannot = |e: &Error| {
            matches!(e.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput)
                || cfg!(windows) && matches!(e.raw_os_error(), Some(1) | Some(50))
        };
        (self.sync)(file).or_else(|e| if cannot(&e) { Ok(()) } else { Err(e) })
    }
}

static WRITING: RwLock<()> = RwLock::new(());

/// While this is held the app writes over no file, so that it never reads one that is half new.
pub fn reading() -> RwLockReadGuard<'static, ()> {
    WRITING.read().unwrap_or_else(|e| e.into_inner())
}

/// Write `new` to `path`, where `old` stands. Without an old text there must be no file yet.
pub fn replace(path: &Path, old: Option<&str>, new: &str) -> Result<(), Failed> {
    match old {
        Some(old) => write_over(path, old, new, DISK),
        None => new_file(path, new, |tmp| patiently(|| rename_new(tmp, path).map_err(gone))),
    }
}

/// Write a new file. `name` gives it its name when all is in it.
fn new_file(path: &Path, new: &str, name: impl FnOnce(&Path) -> Result<(), Failed>) -> Result<(), Failed> {
    let tmp = tmp_path(path);
    let made = std::fs::write(&tmp, new).map_err(Failed::Io).and_then(|()| name(&tmp));
    if made.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    made
}

fn gone(e: Error) -> Failed {
    if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::AlreadyExists) {
        Failed::Changed
    } else {
        Failed::Io(e)
    }
}

/// An indexer, a virus scanner or an editor may have the file open for a moment.
fn patiently(mut step: impl FnMut() -> Result<(), Failed>) -> Result<(), Failed> {
    let mut tries = 0;
    loop {
        match step() {
            Err(Failed::Io(e)) if tries < 7 && transient(&e) => tries += 1,
            done => return done,
        }
        std::thread::sleep(Duration::from_millis(50 * tries));
    }
}

pub fn write_over(path: &Path, old: &str, new: &str, disk: Disk) -> Result<(), Failed> {
    // The app or the computer can stop in the middle. Until the file is written, all of it is
    // also beside it, under a name that people find.
    let copy = copy_beside(path, new, disk).map_err(Failed::Io)?;
    let written = patiently(|| look_and_write(path, old, new, disk));
    if let Err(Failed::Half(why)) = written {
        return Err(Failed::Half(format!("{}. All of it is in the file \"{}\" in the same folder.", why, file_name_str(&copy))));
    }
    // Somebody can have put another file there.
    let _ = patiently(|| match std::fs::read(&copy) {
        Ok(text) if text != new.as_bytes() => Ok(()),
        read => read.and_then(|_| std::fs::remove_file(&copy)).map_err(Failed::Io),
    });
    written
}

fn copy_beside(path: &Path, text: &str, disk: Disk) -> std::io::Result<PathBuf> {
    let mut n = 1;
    let (copy, mut file) = loop {
        let number = if n > 1 { format!(" {}", n) } else { String::new() };
        let copy = path.with_file_name(format!("{} (copy{}).txt", path.file_stem().unwrap_or_default().to_string_lossy(), number));
        match File::create_new(&copy) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists && n < 100 => n += 1,
            made => break (copy, made?),
        }
    };
    // To the disk, before the note.
    if let Err(e) = file.write_all(text.as_bytes()).and_then(|()| disk.keep(&file)) {
        drop(file);
        let _ = std::fs::remove_file(&copy);
        return Err(e);
    }
    Ok(copy)
}

fn look_and_write(path: &Path, old: &str, new: &str, disk: Disk) -> Result<(), Failed> {
    let _nobody_reads = WRITING.write().unwrap_or_else(|e| e.into_inner());
    let mut file = (disk.open)(path).map_err(|e| {
        // That does not pass, so there is no use in waiting.
        let marked = e.kind() == ErrorKind::PermissionDenied && std::fs::metadata(path).is_ok_and(|md| md.permissions().readonly());
        gone(if marked { Error::other("it is marked as read-only. Take that mark away, then try again.") } else { e })
    })?;
    let mut now = Vec::new();
    file.read_to_end(&mut now).map_err(Failed::Io)?;
    if now != old.as_bytes() {
        let same = String::from_utf8_lossy(&now) == old;
        let why = "it has characters that are not UTF-8. Save it as UTF-8 in your editor, then try again.";
        return Err(if same { Failed::Io(Error::new(ErrorKind::InvalidData, why)) } else { Failed::Changed });
    }
    if names(&file) > 1 {
        drop(file);
        return over_links(path, old, new, disk);
    }
    if let Err(e) = fill(&mut file, new, old.len()) {
        // Such as a full drive. The old text had room there, and no more than that.
        let back = fill(&mut file, old, 0).and_then(|()| disk.keep(&file));
        return Err(if back.is_ok() { Failed::Io(e) } else { Failed::Half(format!("{}. Only a part of the note was written", e)) });
    }
    disk.keep(&file).map_err(|e| Failed::Half(format!("{}. The drive may not have kept the note", e)))?;
    // Where it was not locked, this may by now be a file that another program has moved, deleted or
    // replaced. Then start again with the one that is there.
    let there = std::fs::read(path).is_ok_and(|there| there == new.as_bytes());
    if there {
        Ok(())
    } else {
        Err(Failed::Changed)
    }
}

/// A backup can have the same file under another name, and then has every change to it. So the
/// note gets a new file, and the backup keeps the old one. This is the one case with two steps:
/// what another program writes in the short moment between the look and the rename is lost.
fn over_links(path: &Path, old: &str, new: &str, disk: Disk) -> Result<(), Failed> {
    new_file(path, new, |tmp| {
        File::options().write(true).open(tmp).and_then(|file| disk.keep(&file)).map_err(Failed::Io)?;
        if std::fs::read(path).map_err(gone)? != old.as_bytes() {
            return Err(Failed::Changed);
        }
        std::fs::rename(tmp, path).map_err(Failed::Io)
    })
}

/// How many names a file has. One when the drive does not say.
#[cfg(windows)]
fn names(file: &File) -> u32 {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
    // SAFETY: the handle is open, and all zero is a value of this plain struct.
    unsafe {
        let mut about: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(file.as_raw_handle(), &mut about) == 0 {
            1
        } else {
            about.nNumberOfLinks
        }
    }
}

#[cfg(not(windows))]
fn names(file: &File) -> u64 {
    file.metadata().map_or(1, |about| std::os::unix::fs::MetadataExt::nlink(&about))
}

/// Write a text over one of `before` bytes.
fn fill(file: &mut File, text: &str, before: usize) -> std::io::Result<()> {
    let mut all = text.as_bytes().to_vec();
    // Whoever reads it before it is cut finds blank lines at its end, not the rest of the old text.
    all.resize(before.max(text.len()), b'\n');
    file.rewind()?;
    file.write_all(&all)?;
    file.set_len(text.len() as u64)
}

/// Open a file for reading and writing, while others can only read it.
#[cfg(windows)]
pub fn open(path: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    File::options().read(true).write(true).share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ).open(path)
}

#[cfg(not(windows))]
pub fn open(path: &Path) -> std::io::Result<File> {
    File::options().read(true).write(true).open(path)
}

/// Rename a file to a name that nothing has. Unlike `std::fs::rename` this never replaces one.
#[cfg(windows)]
pub fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let wide = |path: &Path| -> std::io::Result<Vec<u16>> {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return Err(ErrorKind::InvalidInput.into()) };
        // The full path in the form that may be longer than 260 characters. Some virtual drives
        // cannot tell it.
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        Ok(dir.join(name).as_os_str().encode_wide().chain([0]).collect())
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
    #[cfg(target_os = "linux")]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let (old, new) = (CString::new(from.as_os_str().as_bytes())?, CString::new(to.as_os_str().as_bytes())?);
        const NO_REPLACE: libc::c_uint = 1;
        // SAFETY: both are strings with a zero at the end that live until the call returns.
        let done = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, old.as_ptr(), libc::AT_FDCWD, new.as_ptr(), NO_REPLACE) };
        if done == 0 {
            return Ok(());
        }
        let e = Error::last_os_error();
        // Anything else can mean that this drive does not know such a rename.
        if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::AlreadyExists) {
            return Err(e);
        }
    }
    match std::fs::hard_link(from, to) {
        Ok(()) => std::fs::remove_file(from),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(e),
        // Drives without such links.
        Err(_) if std::fs::symlink_metadata(to).is_ok() => Err(ErrorKind::AlreadyExists.into()),
        Err(_) => std::fs::rename(from, to),
    }
}
