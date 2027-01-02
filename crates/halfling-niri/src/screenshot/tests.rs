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

fn region() -> Screenshot {
    Screenshot {
        shot: Shot::Region,
        pointer: false,
        path: Some("/a.png".into()),
        copy: false,
    }
}

#[test]
fn a_patched_niri_lacks_nothing() {
    let all = REQUIRED.map(|name| format!("\"{name}\"")).join(",");
    let (niri, server) = niri(
        "patched",
        &[&format!(
            r#"{{"Ok":{{"Features":[{all},"something-newer"]}}}}"#
        )],
    );
    assert!(missing(niri.path().unwrap()).unwrap().is_empty());
    assert_eq!(server.join().unwrap(), ["\"Features\""]);
}

#[test]
fn a_niri_with_some_patches_is_told_what_it_lacks() {
    let (niri, server) = niri(
        "some",
        &[r#"{"Ok":{"Features":["screenshot-result","window-memory"]}}"#],
    );
    let lacks = missing(niri.path().unwrap()).unwrap();
    assert_eq!(lacks.len(), REQUIRED.len() - 2);
    assert!(lacks.contains(&"swipe-gestures"));
    assert!(!lacks.contains(&"window-memory"));
    server.join().unwrap();
}

#[test]
fn an_unpatched_niri_lacks_everything() {
    let (niri, server) = niri("unpatched", &[r#"{"Err":"error parsing request"}"#]);
    assert_eq!(missing(niri.path().unwrap()).unwrap(), REQUIRED);
    server.join().unwrap();
}

#[test]
fn niri_is_asked_for_the_result() {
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
        .map(|_| niri.screenshot(&region()).unwrap())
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
