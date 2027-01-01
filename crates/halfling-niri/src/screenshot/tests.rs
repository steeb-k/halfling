use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::thread::{self, JoinHandle};

use super::*;

/// A stand-in for niri's socket: answers each connection in turn with the
/// next of `replies`, and hands back the lines it was sent.
fn niri(name: &str, replies: &[&str]) -> (Niri, JoinHandle<Vec<String>>) {
    let path: PathBuf =
        std::env::temp_dir().join(format!("halfling-screenshot-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let replies: Vec<String> = replies.iter().map(|&reply| reply.to_owned()).collect();
    let server = {
        let path = path.clone();
        thread::spawn(move || {
            let lines = replies
                .iter()
                .map(|reply| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut line = String::new();
                    BufReader::new(&stream).read_line(&mut line).unwrap();
                    writeln!(stream, "{reply}").unwrap();
                    line.trim_end().to_owned()
                })
                .collect();
            std::fs::remove_file(path).unwrap();
            lines
        })
    };
    (Niri { socket: Some(path) }, server)
}

const ALL: Features = Features {
    copy_option: true,
    result: true,
    swipes: false,
    swipe_lock: false,
    swipe_lock_only: false,
    maximize_request: false,
    overview_guard: false,
    window_memory: false,
    swipe_progress: false,
};

fn region() -> Screenshot {
    Screenshot {
        shot: Shot::Region,
        pointer: false,
        path: Some("/a.png".into()),
        copy: false,
    }
}

#[test]
fn a_patched_niri_says_what_it_offers() {
    let (niri, server) = niri(
        "patched",
        &[
            r#"{"Ok":{"Features":["screenshot-copy-option","screenshot-result","something-newer"]}}"#,
            r#"{"Ok":{"Features":["screenshot-result"]}}"#,
        ],
    );
    assert_eq!(niri.features().unwrap(), ALL);
    let only = Features {
        result: true,
        ..Features::default()
    };
    assert_eq!(niri.features().unwrap(), only);
    assert_eq!(server.join().unwrap(), ["\"Features\"", "\"Features\""]);
}

#[test]
fn an_unpatched_niri_offers_nothing() {
    let (niri, server) = niri("unpatched", &[r#"{"Err":"error parsing request"}"#]);
    assert_eq!(niri.features().unwrap(), Features::default());
    server.join().unwrap();
}

#[test]
fn an_unpatched_niri_is_sent_what_it_always_was() {
    let shots = [Shot::Region, Shot::Screen, Shot::Window(7)];
    let (niri, server) = niri("plain", &[r#"{"Ok":"Handled"}"#; 3]);
    for shot in shots {
        let screenshot = Screenshot { shot, ..region() };
        let result = niri.screenshot(&screenshot, Features::default()).unwrap();
        assert_eq!(result, None);
    }
    let typed = |action| serde_json::to_string(&niri_ipc::Request::Action(action)).unwrap();
    let expected = [
        typed(niri_ipc::Action::Screenshot {
            show_pointer: false,
            send_notification: false,
            path: Some("/a.png".into()),
        }),
        typed(niri_ipc::Action::ScreenshotScreen {
            write_to_disk: true,
            show_pointer: false,
            send_notification: false,
            path: Some("/a.png".into()),
        }),
        typed(niri_ipc::Action::ScreenshotWindow {
            id: Some(7),
            write_to_disk: true,
            show_pointer: false,
            send_notification: false,
            path: Some("/a.png".into()),
        }),
    ];
    let sent: Vec<Value> = server
        .join()
        .unwrap()
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let expected: Vec<Value> = expected
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(sent, expected);
}

#[test]
fn a_patched_niri_is_asked_for_the_result() {
    let (niri, server) = niri(
        "result",
        &[
            r#"{"Ok":{"Screenshot":{"Saved":{"path":"/a.png"}}}}"#,
            r#"{"Ok":{"Screenshot":"Canceled"}}"#,
            r#"{"Ok":{"Screenshot":"NotSaved"}}"#,
            r#"{"Ok":{"Screenshot":{"Failed":{"message":"no"}}}}"#,
        ],
    );
    let results: Vec<_> = (0..4)
        .map(|_| niri.screenshot(&region(), ALL).unwrap().unwrap())
        .collect();
    assert_eq!(
        results,
        [
            ShotResult::Saved {
                path: "/a.png".into()
            },
            ShotResult::Canceled,
            ShotResult::NotSaved,
            ShotResult::Failed {
                message: "no".into()
            },
        ]
    );
    let sent: Value = serde_json::from_str(&server.join().unwrap()[0]).unwrap();
    assert_eq!(
        sent,
        json!({ "ScreenshotWithResult": { "Screenshot": {
            "show_pointer": false,
            "path": "/a.png",
            "copy_to_clipboard": false,
            "send_notification": false,
        } } })
    );
}
