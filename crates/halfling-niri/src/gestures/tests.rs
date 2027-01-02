use std::os::unix::net::UnixListener;

use halfling_config::gestures::{GestureLayout, SwipeAction};
use halfling_config::rules::{TextKind, TextMatch};

use super::*;

const NASTY: &str = "a \"quoted\" \\ back\\slash\nnew {};//* ^$.|?( é 🐟 \u{2028}";

/// Every kind of entry, with hostile texts.
fn everything() -> Gestures {
    let mut gestures = Gestures {
        layout: GestureLayout::FourWindow,
        swap_directions: true,
        distance: 120,
        ..Gestures::default()
    };
    for (at, kind) in TextKind::ALL.into_iter().enumerate() {
        let text = match kind {
            TextKind::Regex => "a\"b|c\\.d".to_owned(),
            _ => NASTY.to_owned(),
        };
        gestures.apps.push(GestureApp {
            name: format!("{NASTY} {at}"),
            app_id: Some(TextMatch::new(kind, text)),
            left: SwipeAction::Keys("Ctrl+Shift+Alt+Super+F5".into()),
            right: SwipeAction::Nothing,
            distance: Some(40),
            ..GestureApp::default()
        });
    }
    gestures.apps.push(GestureApp {
        trigger: Trigger::Repeat,
        repeat_distance: 60,
        ..GestureApp::default()
    });
    gestures
}

#[test]
fn every_entry_is_written_and_escaped() {
    let gestures = everything();
    let text = file(&gestures, false, false);
    let document = knuffel::parse_ast::<knuffel::span::Span>("t.kdl", &text)
        .unwrap_or_else(|error| panic!("{error:?}\n{text}"));
    let swipes = document.nodes[0].children().next().unwrap();
    let apps: Vec<_> = swipes
        .children()
        .filter(|node| &**node.node_name == "app")
        .collect();
    // The test area's, the presets and ours.
    assert_eq!(apps.len(), 1 + gestures.apps.len());
    for (node, app) in apps[1..].iter().zip(&gestures.apps) {
        let name = match &*node.arguments[0].literal {
            knuffel::ast::Literal::String(s) => s.to_string(),
            other => panic!("{other:?}"),
        };
        assert_eq!(name, app.title());
        let pattern = node
            .properties
            .iter()
            .find(|(n, _)| n.to_string() == "app-id");
        assert_eq!(
            pattern.map(|(_, value)| match &*value.literal {
                knuffel::ast::Literal::String(s) => s.to_string(),
                other => panic!("{other:?}"),
            }),
            app.app_id.as_ref().map(TextMatch::pattern)
        );
    }
    for line in [
        "window-fingers 4",
        "swap-directions",
        "app-id=\"^dev\\\\.halfling\\\\.Settings$\"",
        "left \"Ctrl+Shift+Alt+Super+F5\"",
        "right \"none\"",
        "left \"forward\"",
        "distance 40",
        "repeat-distance 60",
    ] {
        assert!(text.contains(line), "missing {line}\n{text}");
    }
}

#[test]
fn off_is_empty_and_bad_entries_are_left_out() {
    let mut gestures = Gestures {
        enabled: false,
        ..Gestures::default()
    };
    assert_eq!(file(&gestures, false, false), HEADER);
    gestures.enabled = true;
    gestures.apps[0].enabled = false;
    gestures.apps[1].app_id = Some(TextMatch::new(TextKind::Regex, "("));
    let text = file(&gestures, false, false);
    assert!(
        !text.contains("Web Browsers") && !text.contains("Files"),
        "{text}"
    );
    assert!(check(&gestures.apps[1], &|_| Validation::Unavailable).is_err());
}

#[test]
fn locked_swipes_are_the_volume_keys_where_niri_can() {
    let gestures = Gestures {
        layout: GestureLayout::FourWindow,
        distance: 120,
        lock_repeat_distance: 60,
        ..Gestures::default()
    };
    let text = file(&gestures, true, false);
    let locked = &text[text.find("locked {").expect("a locked block")..];
    let lines: Vec<_> = locked.lines().take(5).map(str::trim).collect();
    assert_eq!(
        lines[1..],
        [
            r#"up "halflingctl" "volume" "up""#,
            r#"down "halflingctl" "volume" "down""#,
            "distance 120",
            "repeat-distance 60",
        ]
    );
    // A niri without the patch would refuse the whole section.
    assert!(!file(&gestures, false, false).contains("locked"));
    let off = Gestures {
        lock_volume: false,
        ..gestures
    };
    assert!(!file(&off, true, false).contains("locked"));
}

/// Needs a patched niri on `PATH`, as in the flake's `halfling-patched-niri`
/// check; passes without looking otherwise.
#[test]
fn the_patched_niri_takes_what_is_written() {
    if !understood(&validate_with_niri) {
        eprintln!("no patched niri; not validated");
        return;
    }
    let scratch = Scratch::new().unwrap();
    let text = file(&everything(), lock_understood(&validate_with_niri), false);
    assert_eq!(
        scratch.ask(&text, &validate_with_niri),
        Some(Validation::Valid),
        "{text}"
    );
    assert_eq!(
        check(&Gestures::default().apps[0], &validate_with_niri),
        Ok(())
    );
    let bad = GestureApp {
        left: SwipeAction::Keys("Ctrl+NoSuchKey".into()),
        ..GestureApp::default()
    };
    assert!(check(&bad, &validate_with_niri).is_err());
}

#[test]
fn progress_is_followed_from_trigger_to_trigger() {
    let lines = [
        r#"{"AppSwipeBegan":{"fingers":4,"app_id":"firefox","entry":"Web Browsers"}}"#,
        r#"{"AppSwipeProgressed":{"travel":-50.0,"next":-100.0,"triggers":0}}"#,
        r#"{"AppSwipeProgressed":{"travel":-130.0,"next":-200.0,"triggers":1}}"#,
        r#"{"AppSwipeProgressed":{"travel":-20.0,"next":0.0,"triggers":1}}"#,
        r#"{"AppSwipeProgressed":{"travel":10.0,"next":100.0,"triggers":2}}"#,
        r#"{"AppSwipeEnded":{"completed":true,"triggers":2}}"#,
    ];
    let mut swipe = Swipe::default();
    let mut seen = Vec::new();
    for line in lines {
        swipe.apply(&serde_json::from_str(line).unwrap());
        seen.push((swipe.toward_next(), swipe.side, swipe.fingers));
    }
    assert_eq!(seen[1], (0.5, None, Some(4)));
    assert_eq!((seen[2].1, seen[2].2), (Some(Side::Left), Some(4)));
    assert!((seen[2].0 - 0.3).abs() < 1e-9, "{}", seen[2].0);
    assert_eq!(seen[4].1, Some(Side::Right));
    assert_eq!(seen[5].2, None);
    assert_eq!(swipe.completed, Some(true));
    assert_eq!(swipe.triggers, 2);
}

#[test]
fn the_stream_is_read_and_a_refusal_ends_it() {
    let path = std::env::temp_dir().join(format!("halfling-swipes-{}", std::process::id()));
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let server = thread::spawn(move || {
        for reply in [
            "{\"Ok\":\"Handled\"}\n{\"Later\":{}}\n{\"AppSwipeEnded\":{\"completed\":false,\"triggers\":0}}\n",
            "{\"Err\":\"error parsing request\"}\n",
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            BufReader::new(&stream).read_line(&mut request).unwrap();
            assert_eq!(request, "\"GestureEventStream\"\n");
            stream.write_all(reply.as_bytes()).unwrap();
        }
    });
    let mut events = Vec::new();
    let mut take = |event| {
        events.push(event);
        true
    };
    assert!(follow(&path, &mut take).unwrap());
    assert!(!follow(&path, &mut take).unwrap());
    server.join().unwrap();
    assert_eq!(
        events,
        [SwipeEvent::AppSwipeEnded {
            completed: false,
            triggers: 0
        }]
    );
    fs::remove_file(&path).unwrap();
}

#[test]
fn a_touchpad_section_of_the_users_is_found() {
    let dir = std::env::temp_dir().join(format!("halfling-touchpad-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("user.kdl"), "// input { touchpad { tap; } }\n").unwrap();
    assert_eq!(user_touchpad(&dir), None);
    fs::write(
        dir.join("more.kdl"),
        "input { touchpad { tap; accel-speed 0.5; scroll-method \"edge\"; }; }\n",
    )
    .unwrap();
    fs::write(dir.join("user.kdl"), "include \"more.kdl\"\n").unwrap();
    assert_eq!(
        user_touchpad(&dir).unwrap(),
        ["tap", "accel-speed 0.5", "scroll-method edge"]
    );
    // The user's section replaces halfling's, and one without the flag is off.
    let config = halfling_config::Config::default();
    assert!(natural_scroll(&config, None));
    assert!(!natural_scroll(&config, Some(&dir)));
    fs::write(
        dir.join("user.kdl"),
        "input { touchpad { natural-scroll; }; }\n",
    )
    .unwrap();
    assert!(natural_scroll(&config, Some(&dir)));
    fs::remove_dir_all(&dir).unwrap();
}
