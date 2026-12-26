//! Finding a note by its file name without listing every folder each time.
//!
//! This never remembers where a note is: a sync writes to what it finds, and another computer or
//! a restored backup can add, move or remove a copy at any time. It remembers only which folders
//! held no other folder, and when each of them last changed. While that time stands still, asking
//! such a folder for the one name gives the same answer as reading its whole list. Every other
//! folder is listed, and so is every folder on a drive whose times cannot be relied on.
//!
//! A program can set even that time back. So a folder is remembered for a few seconds only: long
//! enough for an import, which looks up order after order, and no longer than a note may stay
//! unseen.

use crate::store::read_dir_sorted;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub use system::keeps_change_times as is_local_ntfs;

/// How long a folder must have been left alone before its time is remembered: 2 seconds, in the
/// 100 ns steps of Windows. The clock moves in ticks, so a change right after the listing could
/// get the same time as one right before it.
const SETTLED: i64 = 2 * 10_000_000;

/// How long after it was listed a folder is remembered.
const REMEMBERED: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct NoteFinder {
    /// Folders without folders in them, when each last changed and when it was listed.
    flat: Mutex<HashMap<PathBuf, (i64, Instant)>>,
    #[cfg(test)]
    pub listed: std::sync::atomic::AtomicUsize,
}

impl NoteFinder {
    /// The first file called `name` in `root` and the folders below it, in walk order.
    pub fn find(&self, root: &Path, name: &str) -> Option<PathBuf> {
        self.find_in(root, OsStr::new(name), system::keeps_change_times(root), false)
    }

    /// The same, from the lists of all folders. For a note that is about to be written: nothing
    /// that is remembered may lead to a second one.
    pub fn find_anew(&self, root: &Path, name: &str) -> Option<PathBuf> {
        self.find_in(root, OsStr::new(name), system::keeps_change_times(root), true)
    }

    /// As if all folders had been listed that much earlier.
    #[cfg(all(test, windows))]
    pub fn age(&self, by: Duration) {
        self.flat.lock().unwrap().values_mut().for_each(|(_, listed)| *listed -= by);
    }

    fn find_in(&self, dir: &Path, name: &OsStr, timed: bool, anew: bool) -> Option<PathBuf> {
        // Read before the listing, so that a change during it makes the time out of date.
        let changed = if timed { system::change_time(dir) } else { None };
        let known = |(time, listed): &(i64, Instant)| Some(*time) == changed && listed.elapsed() < REMEMBERED;
        let known_flat = !anew && self.flat.lock().unwrap().get(dir).is_some_and(known);
        // Only a plain "not found" counts. A hit is looked up in the list too, because Windows
        // also finds names that differ in capitals.
        if known_flat && std::fs::symlink_metadata(dir.join(name)).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
            return None;
        }
        let settled = changed.filter(|t| system::now().saturating_sub(*t) > SETTLED);
        #[cfg(test)]
        self.listed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let listed = Instant::now();
        let entries: Vec<_> = read_dir_sorted(dir).ok()?.into_iter().map(|e| (e.file_type(), e)).collect();
        let flat = entries.iter().all(|(kind, _)| kind.as_ref().is_ok_and(|k| !k.is_dir()));
        match settled.filter(|_| flat) {
            Some(time) => self.flat.lock().unwrap().insert(dir.to_path_buf(), (time, listed)),
            None => self.flat.lock().unwrap().remove(dir),
        };
        entries.into_iter().find_map(|(kind, e)| match kind {
            Ok(kind) if kind.is_dir() => self.find_in(&dir.join(e.file_name()), name, timed, anew),
            Ok(kind) if kind.is_file() && e.file_name() == name => Some(dir.join(name)),
            _ => None,
        })
    }
}

#[cfg(windows)]
mod system {
    use std::fs::File;
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use std::path::Path;
    use windows_sys::Win32::Storage::FileSystem::{
        FileBasicInfo, FileRemoteProtocolInfo, GetFileInformationByHandleEx, GetVolumeInformationByHandleW, FILE_BASIC_INFO,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_REMOTE_PROTOCOL_INFO,
    };

    /// Other programs can still change, move and delete the folder while it is open.
    fn open(dir: &Path) -> Option<File> {
        File::options().access_mode(FILE_READ_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(dir).ok()
    }

    /// Whether folders here get a new change time whenever something is added to them, moved or
    /// removed. NTFS on this computer does that. Network, FAT and cloud drives may not.
    pub fn keeps_change_times(dir: &Path) -> bool {
        let Some(folder) = open(dir) else { return false };
        let mut kind = [0u16; 16];
        // SAFETY: the handle stays open during the call, `kind` is passed with its true length,
        // and Windows accepts null for everything that is not wanted.
        let named = unsafe {
            GetVolumeInformationByHandleW(
                folder.as_raw_handle(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                kind.as_mut_ptr(),
                kind.len() as u32,
            )
        };
        // SAFETY: the struct holds plain numbers, for which zero is a valid value.
        let mut remote: FILE_REMOTE_PROTOCOL_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: the handle stays open during the call, and Windows gets a pointer to a live
        // struct of the type this query fills, with its true size.
        let shared = unsafe {
            GetFileInformationByHandleEx(
                folder.as_raw_handle(),
                FileRemoteProtocolInfo,
                (&raw mut remote).cast(),
                size_of::<FILE_REMOTE_PROTOCOL_INFO>() as u32,
            )
        };
        named != 0 && shared == 0 && kind.starts_with(&[b'N' as u16, b'T' as u16, b'F' as u16, b'S' as u16, 0])
    }

    /// When something in the folder last changed. Unlike the date that Explorer shows, copy and
    /// backup programs do not set this one.
    pub fn change_time(dir: &Path) -> Option<i64> {
        let folder = open(dir)?;
        // SAFETY: the struct holds plain numbers, for which zero is a valid value.
        let mut info: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: the handle stays open during the call, and Windows gets a pointer to a live
        // struct of the type this query fills, with its true size.
        let ok = unsafe {
            GetFileInformationByHandleEx(folder.as_raw_handle(), FileBasicInfo, (&raw mut info).cast(), size_of::<FILE_BASIC_INFO>() as u32)
        };
        (ok != 0 && info.ChangeTime > 0).then_some(info.ChangeTime)
    }

    /// The present in the same steps: 100 ns since 1601.
    pub fn now() -> i64 {
        let since_1970 = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        since_1970.as_nanos() as i64 / 100 + 116_444_736_000_000_000
    }
}

/// Everywhere else every folder is listed.
#[cfg(not(windows))]
mod system {
    use std::path::Path;

    pub fn keeps_change_times(_dir: &Path) -> bool {
        false
    }

    pub fn change_time(_dir: &Path) -> Option<i64> {
        None
    }

    pub fn now() -> i64 {
        0
    }
}
