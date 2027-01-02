//! The halfling shell.

mod app;
mod bar;
mod capture;
mod clipboard;
mod clock_panel;
mod display_change;
mod idle;
mod launcher;
mod layer;
mod notifications;
mod osd;
mod panels;
mod power_mode;
mod quick_settings;
mod rule_picker;
mod server;
mod session;
mod session_lock;
mod style;
mod swipe;
mod token;
mod tray;
mod wallpaper;

use relm4::RelmApp;

const APP_ID: &str = "dev.halfling.Shell";

/// Sets the log level, for example `debug` or `halfling=debug`.
const LOG_ENV: &str = "HALFLING_LOG";

/// Gives memory for anything large back to the system as soon as it is free.
/// Left to itself, glibc stops doing so after the first few large copies on the
/// clipboard, and a cleared history would still take up its size.
fn return_large_memory() {
    #[cfg(target_env = "gnu")]
    // SAFETY: called before there are other threads.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
    }
}

/// No core dumps: a password being typed would be in them.
fn no_core_dumps() {
    use rustix::process::{Resource, Rlimit, setrlimit};
    let none = Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    if let Err(error) = setrlimit(Resource::Core, none) {
        eprintln!("core dumps stay on: {error}");
    }
}

fn main() {
    if std::env::args().nth(1).is_some_and(|a| a == "--version") {
        println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
        return;
    }
    no_core_dumps();
    return_large_memory();
    let env = env_logger::Env::new().filter_or(LOG_ENV, "info");
    let mut logger = env_logger::Builder::from_env(env);
    // The journal already records the time.
    if std::env::var_os("JOURNAL_STREAM").is_some() {
        logger.format_timestamp(None);
    }
    logger.init();

    // GApplication would hand over to the first instance and exit without a
    // word, so ask the control socket first.
    if let Some(socket) = halfling_ipc::socket_path()
        && halfling_ipc::send(&socket, &halfling_ipc::Request::Ping).is_ok()
    {
        eprintln!("halfling is already running");
        return;
    }

    // relm4 creates an adw::Application, which also initializes libadwaita.
    // The root window only keeps the application alive and is never shown.
    RelmApp::new(APP_ID)
        .visible_on_activate(false)
        .run::<app::Shell>(());
}
