//! The halfling shell.

mod app;
mod bar;
mod server;
mod style;
mod watch;

use relm4::RelmApp;

const APP_ID: &str = "dev.halfling.Shell";

/// Sets the log level, for example `debug` or `halfling=debug`.
const LOG_ENV: &str = "HALFLING_LOG";

fn main() {
    let env = env_logger::Env::new().filter_or(LOG_ENV, "info");
    let mut logger = env_logger::Builder::from_env(env);
    // The journal already records the time.
    if std::env::var_os("JOURNAL_STREAM").is_some() {
        logger.format_timestamp(None);
    }
    logger.init();

    // relm4 creates an adw::Application, which also initializes libadwaita.
    // The root window only keeps the application alive and is never shown.
    RelmApp::new(APP_ID)
        .visible_on_activate(false)
        .run::<app::Shell>(());
}
