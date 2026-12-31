//! What is typed into the launcher's search field may have been meant for a
//! password prompt. Searching logs none of it, at any level.
//!
//! A test of its own, as the logger is the process's.

use std::fs;
use std::sync::Mutex;

use halfling_services::apps::{self, Environment, Usage};

static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        LINES.lock().unwrap().push(record.args().to_string());
    }

    fn flush(&self) {}
}

#[test]
fn searching_neither_logs_nor_writes_the_query() {
    const SENTINEL: &str = "hunter2sentinel";

    log::set_logger(&Capture).unwrap();
    log::set_max_level(log::LevelFilter::Trace);

    let root = std::env::temp_dir().join(format!("halfling-privacy-{}", std::process::id()));
    let applications = root.join("applications");
    let state = root.join("state");
    fs::create_dir_all(&applications).unwrap();
    fs::create_dir_all(&state).unwrap();
    fs::write(
        applications.join("a.desktop"),
        "[Desktop Entry]\nType=Application\nName=Editor\nExec=true\n",
    )
    .unwrap();

    let environment = Environment {
        directories: vec![applications],
        path: Vec::new(),
        locale: None,
    };
    let found = apps::scan(&environment);
    let mut usage = Usage::load(Some(&state));
    // Each prefix, as typing would have it.
    for end in 1..=SENTINEL.len() {
        apps::search::results(&found, &usage, &SENTINEL[..end], 50, 0);
    }
    usage.record("a.desktop", 0);

    for line in LINES.lock().unwrap().iter() {
        assert!(!line.contains("hunter"), "{line}");
    }
    for file in fs::read_dir(&state).unwrap() {
        let text = fs::read_to_string(file.unwrap().path()).unwrap();
        assert!(!text.contains("hunter"), "{text}");
    }
    fs::remove_dir_all(root).unwrap();
}
