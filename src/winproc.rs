//! Small Windows process helpers.

use std::process::Command;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, STILL_ACTIVE};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

/// process.kill(pid, 0) on Windows: alive unless the process is gone.
pub fn pid_alive(pid: u32) -> bool {
    // SAFETY: the handle is checked for null before use and closed once, after its last use.
    // `code` is a live local that GetExitCodeProcess writes to.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(h, &mut code);
        CloseHandle(h);
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

/// The program runs with a console that has no window. Only console programs heed it.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// No console window for helper commands (taskkill) when we have none.
pub fn no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(CREATE_NO_WINDOW);
}
