// On Windows the program is a tray app: no console window when it starts
// from Explorer or the Run key. `serve` attaches to the parent's console.
#![cfg_attr(windows, windows_subsystem = "windows")]
#![warn(clippy::undocumented_unsafe_blocks)]

mod backfill;
mod config;
mod daemon;
mod folders;
mod gemini;
mod headless;
mod http;
mod js;
mod jsdate;
mod lists;
mod logbuf;
mod notes;
mod owned;
mod sections;
mod store;
mod swap;
#[cfg(windows)]
mod tray;
#[cfg(test)]
mod unit_tests;
#[cfg(windows)]
mod winproc;

use std::sync::{Arc, Mutex};

const HELP: &str = "Amazon Order Sync
Save Amazon orders as local Markdown notes

Usage
  amazon-order-sync [command]

Commands
  serve       Run the local dashboard in this terminal
  config      Print the settings file, order folder and port
  setup       Open a browser to sign in for background sync
  --version   Print the installed version
  --help      Show this guide

With no command, Windows opens the tray app. Linux starts the server.
To select a different config.json, set AMAZON_SYNC_CONFIG.";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |a: &str| args.iter().any(|x| x == a);

    let usage_error = args.len() > 1
        || args.first().is_some_and(|arg| {
            !matches!(arg.as_str(), "serve" | "--serve" | "setup" | "--setup-headless" | "config" | "--version" | "-V" | "--help" | "-h")
                && !(cfg!(windows) && arg == "--autostart")
        });
    if usage_error {
        attach_console();
        eprintln!("[x] Expected one command. Run amazon-order-sync --help for usage.");
        std::process::exit(2);
    }
    if has("--version") || has("-V") {
        attach_console();
        println!("{}", http::VERSION);
        return;
    }
    if has("--help") || has("-h") {
        attach_console();
        println!("{}", HELP);
        return;
    }
    if has("--setup-headless") || args.first().map(String::as_str) == Some("setup") {
        attach_console();
        std::process::exit(daemon::setup_headless_cli());
    }
    if args.first().map(String::as_str) == Some("config") {
        // For install scripts: where the config is and what it resolves to.
        attach_console();
        match config::load() {
            Ok(c) => {
                println!("configPath={}", c.config_path.display());
                println!("notesPath={}", c.notes_path.display());
                println!("port={}", c.port);
                return;
            }
            Err(e) => {
                eprintln!("[x] Could not read the configuration. {}", e);
                std::process::exit(1);
            }
        }
    }
    let serve = args.first().map(String::as_str) == Some("serve") || has("--serve");
    #[cfg(windows)]
    if !serve {
        let code = tray::run(&args);
        std::process::exit(code);
    }
    let _ = serve;
    attach_console();
    std::process::exit(serve_foreground());
}

/// A GUI-subsystem program has no console: borrow the parent's, if any, so
/// `serve` and `--version` print in a terminal. Redirected handles (a pipe
/// from a test or the tray) are kept as they are.
fn attach_console() {
    #[cfg(windows)]
    // SAFETY: neither call takes a pointer, and the handle is only compared, never used.
    unsafe {
        use windows_sys::Win32::System::Console::{AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE};
        let h = GetStdHandle(STD_OUTPUT_HANDLE);
        if h.is_null() || h == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(unix)]
fn block_signals() -> libc::sigset_t {
    // SAFETY: `set` is a plain C struct that sigemptyset fills in before anything reads it. The
    // calls get pointers to it that are valid while they run, and a null old mask is allowed.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    }
}

pub fn serve_foreground() -> i32 {
    // Signals are blocked before any thread starts, so only the waiter
    // below receives SIGTERM/SIGINT.
    #[cfg(unix)]
    let sigset = block_signals();

    let holder: Arc<Mutex<Option<Arc<daemon::Running>>>> = Arc::new(Mutex::new(None));
    let h2 = Arc::clone(&holder);
    let on_shutdown: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if let Some(r) = h2.lock().unwrap().as_ref() {
            r.exit_hygiene();
        }
        std::process::exit(0);
    });
    let running = match daemon::start(on_shutdown) {
        Ok(r) => r,
        Err(e) => {
            elog!("{}", e);
            if let daemon::StartError::PortInUse(_) | daemon::StartError::Bind(_) = e {
                elog!("Amazon Order Sync could not bind the port. Check for a running copy.");
            }
            return 1;
        }
    };
    *holder.lock().unwrap() = Some(Arc::clone(&running));

    #[cfg(unix)]
    {
        let mut sig: libc::c_int = 0;
        // SAFETY: `sigset` was filled in by block_signals, and both pointers are to live locals.
        unsafe {
            libc::sigwait(&sigset, &mut sig);
        }
        running.exit_hygiene();
        0
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
        static RUNNING: std::sync::OnceLock<Arc<daemon::Running>> = std::sync::OnceLock::new();
        let _ = RUNNING.set(Arc::clone(&running));
        unsafe extern "system" fn handler(_ctrl: u32) -> i32 {
            if let Some(r) = RUNNING.get() {
                r.exit_hygiene();
            }
            std::process::exit(0);
        }
        // SAFETY: `handler` has the signature Windows expects and, being a function, stays valid
        // for the life of the process. RUNNING is set before it is registered.
        unsafe {
            SetConsoleCtrlHandler(Some(handler), 1);
        }
        loop {
            std::thread::park();
        }
    }
}
