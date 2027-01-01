use halfling_config::load_layers;
use halfling_config::niri::Niri;
use halfling_config::rules::{CONDITIONS, TextKind};

use super::*;
use crate::install::validate_with_niri;
use crate::render::render as render_all;

/// Every property, as config, with the node niri gets for it.
const PROPERTIES: &[(&str, &str)] = &[
    (
        "default_column_width = 0.5",
        "default-column-width {\n        proportion 0.5;\n    }",
    ),
    ("default_column_width = \"800px\"", "fixed 800;"),
    (
        "default_column_width = \"auto\"",
        "default-column-width {\n    }",
    ),
    (
        "default_window_height = 0.25",
        "default-window-height {\n        proportion 0.25;",
    ),
    ("default_window_height = \"300px\"", "fixed 300;"),
    (
        "open_on_output = \"Make \\\"X\\\" 1\"",
        "open-on-output \"Make \\\"X\\\" 1\"",
    ),
    ("open_on_workspace = \"chat\"", "open-on-workspace \"chat\""),
    ("open_maximized = true", "open-maximized true"),
    (
        "open_maximized_to_edges = false",
        "open-maximized-to-edges false",
    ),
    ("open_fullscreen = true", "open-fullscreen true"),
    ("open_floating = true", "open-floating true"),
    ("open_focused = false", "open-focused false"),
    ("min_width = 100", "min-width 100"),
    ("max_width = 65535", "max-width 65535"),
    ("min_height = 0", "min-height 0"),
    ("max_height = 300", "max-height 300"),
    ("opacity = 1", "opacity 1.0"),
    ("opacity = 0.85", "opacity 0.85"),
    ("corner_radius = 12", "geometry-corner-radius 12.0"),
    (
        "corner_radius = [8, 8, 0, 0]",
        "geometry-corner-radius 8.0 8.0 0.0 0.0",
    ),
    ("clip_to_geometry = true", "clip-to-geometry true"),
    (
        "draw_border_with_background = false",
        "draw-border-with-background false",
    ),
    ("tiled_state = true", "tiled-state true"),
    (
        "focus_ring = { enabled = false }",
        "focus-ring {\n        off",
    ),
    (
        "focus_ring = { enabled = true, width = 2 }",
        "on\n        width 2.0",
    ),
    (
        "border = { active_color = \"#f00\", inactive_color = \"gray\", urgent_color = \"#00000080\" }",
        "active-color \"#f00\"\n        inactive-color \"gray\"\n        urgent-color \"#00000080\"",
    ),
    (
        "border = { active_gradient = { from = \"red\", to = \"blue\", angle = 45, relative_to = \"workspace-view\", in = \"oklch longer hue\" } }",
        "active-gradient from=\"red\" to=\"blue\" angle=45 relative-to=\"workspace-view\" in=\"oklch longer hue\"",
    ),
    (
        "focus_ring = { inactive_gradient = { from = \"red\", to = \"blue\" }, urgent_gradient = { from = \"red\", to = \"blue\" } }",
        "urgent-gradient from=\"red\" to=\"blue\"",
    ),
    ("shadow = { enabled = true }", "shadow {\n        on"),
    (
        "shadow = { offset = { x = 1, y = -2 }, softness = 30, spread = -1, draw_behind_window = true, color = \"#0007\", inactive_color = \"#0004\" }",
        "offset x=1.0 y=-2.0\n        softness 30.0\n        spread -1.0\n        draw-behind-window true\n        color \"#0007\"\n        inactive-color \"#0004\"",
    ),
    (
        "tab_indicator = { active_color = \"red\", inactive_gradient = { from = \"red\", to = \"blue\" } }",
        "tab-indicator {\n        active-color \"red\"\n        inactive-gradient",
    ),
    (
        "background_effect = { xray = false, blur = true, noise = 0.05, saturation = 3 }",
        "background-effect {\n        xray false\n        blur true\n        noise 0.05\n        saturation 3.0",
    ),
    (
        "popups = { opacity = 0.5, corner_radius = 15, background_effect = { blur = true } }",
        "popups {\n        opacity 0.5\n        geometry-corner-radius 15.0\n        background-effect {\n            blur true",
    ),
    (
        "block_out_from = \"screencast\"",
        "block-out-from \"screencast\"",
    ),
    (
        "block_out_from = \"screen-capture\"",
        "block-out-from \"screen-capture\"",
    ),
    ("variable_refresh_rate = true", "variable-refresh-rate true"),
    ("scroll_factor = 0.75", "scroll-factor 0.75"),
    ("baba_is_float = true", "baba-is-float true"),
    (
        "default_column_display = \"tabbed\"",
        "default-column-display \"tabbed\"",
    ),
    (
        "default_column_display = \"normal\"",
        "default-column-display \"normal\"",
    ),
    (
        "default_floating_position = { x = 32, y = 0, relative_to = \"bottom\" }",
        "default-floating-position x=32.0 y=0.0 relative-to=\"bottom\"",
    ),
    (
        "default_floating_position = { x = 1.5, y = 2 }",
        "default-floating-position x=1.5 y=2.0\n",
    ),
];

fn rule(toml: &str) -> WindowRule {
    WindowRule::from_table(toml.parse().unwrap()).unwrap_or_else(|e| panic!("{toml}: {e}"))
}

/// The real niri, where there is one (as the other tests here do).
fn accepted(text: &str) {
    let scratch = Scratch::new().unwrap();
    let file = scratch.0.join("config.kdl");
    fs::write(&file, text).unwrap();
    match validate_with_niri(&file) {
        Validation::Valid => {}
        Validation::Unavailable => eprintln!("niri is not installed; not validated"),
        other => panic!("{other:?}\n{text}"),
    }
}

#[test]
fn every_property_alone_and_all_together() {
    let mut all = String::new();
    for (toml, node) in PROPERTIES {
        let text = render(&rule(toml));
        assert!(text.contains(node), "{toml}: {text}");
        knuffel::parse_ast::<knuffel::span::Span>("t.kdl", &text).unwrap();
        accepted(&text);
        all.push_str(&text);
    }
    accepted(&all);
    // One rule with every key there is.
    let mut together = WindowRule::default();
    for (toml, _) in PROPERTIES {
        for (key, value) in rule(toml).properties() {
            together = together.with(&key, Some(value)).unwrap();
        }
    }
    accepted(&render(&together));
    assert_eq!(rule(&together.to_table().to_string()), together);
}

#[test]
fn every_matcher_alone_and_together() {
    let mut everything = Match {
        app_id: Some(TextMatch::new(TextKind::Is, "a.b")),
        title: Some(TextMatch::new(TextKind::Contains, "x\"y")),
        ..Match::default()
    };
    let mut text = String::new();
    for (key, _) in CONDITIONS {
        for on in [true, false] {
            let mut one = Match::default();
            one.set_condition(key, Some(on));
            let rule = WindowRule {
                matches: vec![one],
                ..WindowRule::default()
            };
            let line = format!("match {}={on}", key.replace('_', "-"));
            assert!(render(&rule).contains(&line), "{line}");
            text.push_str(&render(&rule));
        }
        everything.set_condition(key, Some(true));
    }
    let rule = WindowRule {
        matches: vec![everything.clone(), Match::default()],
        excludes: vec![everything],
        ..WindowRule::default()
    };
    let one = render(&rule);
    assert!(
        one.contains("match app-id=\"^a\\\\.b$\" title=\"x\\\"y\" is-floating=true"),
        "{one}"
    );
    assert!(one.contains("\n    exclude app-id="), "{one}");
    text.push_str(&one);
    accepted(&text);
}

#[test]
fn hostile_strings_stay_inside_their_strings() {
    let long = "é\"\\".repeat(1000);
    let hostile = [
        "a\"b\\c\nd\r\t",
        "}; window-rule { opacity 0.0 }",
        "\\\" \"#r\"#",
        "^$.*+?()[]{}|",
        "\u{1}\u{b}\u{c}\u{7f}\u{85}\u{2028}\u{2029}\u{feff}\u{fffd}🐟",
        "/* // /-",
        long.as_str(),
    ];
    let mut text = String::new();
    for value in hostile {
        for kind in [TextKind::Is, TextKind::Contains, TextKind::StartsWith] {
            let rule = WindowRule {
                name: value.to_owned(),
                matches: vec![Match {
                    app_id: Some(TextMatch::new(kind, value)),
                    title: Some(TextMatch::new(kind, value)),
                    ..Match::default()
                }],
                opacity: Some(0.5),
                ..WindowRule::default()
            };
            text.push_str(&file(std::slice::from_ref(&rule)));
        }
    }
    let document = knuffel::parse_ast::<knuffel::span::Span>("t.kdl", &text).unwrap();
    assert_eq!(document.nodes.len(), hostile.len() * 3);
    for node in &document.nodes {
        assert_eq!(&**node.node_name, "window-rule");
        assert_eq!(node.children().count(), 2);
    }
    // The expression niri reads is the one that was meant.
    let first = document.nodes[0].children().next().unwrap();
    let app_id = first
        .properties
        .iter()
        .find(|(name, _)| name.to_string() == "app-id")
        .unwrap();
    let knuffel::ast::Literal::String(pattern) = &*app_id.1.literal else {
        panic!("not a string");
    };
    assert!(regex::Regex::new(pattern).unwrap().is_match(hostile[0]));
    accepted(&text);
}

#[test]
fn rules_are_written_in_order_and_only_those_that_are_on() {
    let named = |name: &str, enabled| WindowRule {
        name: name.into(),
        enabled,
        opacity: Some(0.5),
        ..WindowRule::default()
    };
    let text = file(&[named("one", true), named("off", false), named("two", true)]);
    assert!(text.find("// one").unwrap() < text.find("// two").unwrap());
    assert!(!text.contains("off"), "{text}");
    assert_eq!(text.matches("window-rule {").count(), 2);
    assert!(!file(&[]).contains("window-rule"));
}

#[test]
fn a_config_becomes_the_generated_file() {
    let loaded = load_layers([(
        "/c.toml".into(),
        Ok(
            "[[niri.window_rules]]\nname = \"t\"\nmatch = [{ app_id = { is = \"foot\" } }]\n\
            opacity = 0.9\n[[niri.window_rules]]\nopen_floating = true\n"
                .to_owned(),
        ),
    )]);
    assert!(
        loaded.errors.is_empty() && loaded.warnings.is_empty(),
        "{loaded:?}"
    );
    let files = render_all(&loaded.config.niri, None, false).unwrap();
    let text = &files[FILE];
    assert!(text.contains("match app-id=\"^foot$\""), "{text}");
    assert!(text.find("opacity").unwrap() < text.find("open-floating").unwrap());
    assert!(!render_all(&Niri::default(), None, false).unwrap()[FILE].contains("window-rule"));
}

#[test]
fn the_rules_niri_rejects_are_found() {
    let good = rule("opacity = 0.5");
    let color = rule("name = \"c\"\nborder = { active_color = \"zzz\" }");
    let factor = rule("scroll_factor = 500");
    let regex = rule("match = [{ title = { regex = \"(\" } }]");
    let off = rule("enabled = false\nscroll_factor = 500");
    let rules = [
        good.clone(),
        color.clone(),
        good.clone(),
        factor,
        regex,
        off,
    ];
    let found = rejected(&rules, &validate_with_niri);
    if found.len() == 1 {
        eprintln!("niri is not installed; only expressions were checked");
        return;
    }
    let at: Vec<_> = found.iter().map(|(at, _)| *at).collect();
    assert_eq!(at, [1, 3, 4], "{found:?}");
    assert!(found[0].1.contains("active-color \"zzz\""), "{found:?}");
    assert!(found[1].1.contains("between 0 and 100"), "{found:?}");
    assert!(found[2].1.contains("unclosed group"), "{found:?}");
    for (_, error) in &found {
        assert!(!error.contains('╭') && !error.contains('\n'), "{error}");
    }
    assert!(check(&good, &validate_with_niri).is_ok());
    assert!(check(&color, &validate_with_niri).is_err());
}

#[test]
fn a_hung_or_missing_niri_rejects_nothing() {
    let rules = [rule("opacity = 0.5")];
    for answer in [Validation::Unavailable, Validation::TimedOut] {
        let validate = move |_: &Path| answer.clone();
        assert!(rejected(&rules, &validate).is_empty());
    }
}

#[test]
fn a_varied_user_file_is_read() {
    let scratch = Scratch::new().unwrap();
    let write = |name: &str, text: &str| fs::write(scratch.0.join(name), text).unwrap();
    write(
        "user.kdl",
        "// mine\nwindow-rule {\n    match app-id=r#\"^a\\.b$\"# is-floating=true\n    \
         match title=\"x\"\n    exclude title=\"y\"\n    // why\n    opacity 0.5\n    \
         focus-ring {\n        width 2\n    }\n}\nbinds { Mod+Alt+Y { quit; }; }\n\
         include \"more.kdl\"\ninclude \"absent.kdl\"\nwindow-rule { open-floating true; }\n\
         window-rule\n",
    );
    write(
        "more.kdl",
        "window-rule {\n    default-column-width {}\n}\n",
    );
    let read = user_rules(&scratch.0.join("user.kdl"));
    assert!(read.problems.is_empty(), "{read:?}");
    assert_eq!(read.rules.len(), 4);
    let first = &read.rules[0];
    assert_eq!(
        first.matches,
        ["app-id=r#\"^a\\.b$\"# is-floating=true", "title=\"x\""]
    );
    assert_eq!(first.excludes, ["title=\"y\""]);
    assert_eq!(first.properties, ["opacity 0.5", "focus-ring { width 2 }"]);
    assert_eq!(read.rules[1].file, scratch.0.join("more.kdl"));
    assert_eq!(read.rules[2].properties, ["open-floating true"]);
}

#[test]
fn broken_empty_and_large_user_files_are_no_trouble() {
    let scratch = Scratch::new().unwrap();
    let user = scratch.0.join("user.kdl");
    assert_eq!(user_rules(&user), UserRules::default());
    fs::write(&user, "").unwrap();
    assert_eq!(user_rules(&user), UserRules::default());
    for broken in [&b"window-rule {"[..], b"\xff\xfe\0", b"}}}}"] {
        fs::write(&user, broken).unwrap();
        let read = user_rules(&user);
        assert!(read.rules.is_empty());
        assert_eq!(read.problems.len(), 1, "{broken:?}");
    }
    fs::write(&user, "window-rule { opacity 0.5; }\n".repeat(200)).unwrap();
    assert_eq!(user_rules(&user).rules.len(), 200);
    // A file that includes itself twice over ends.
    fs::write(&user, "include \"user.kdl\"\ninclude \"user.kdl\"\n").unwrap();
    assert!(user_rules(&user).rules.is_empty());
}

/// What niri 26.12 says, as [`plain`] is to shorten it.
#[test]
fn a_complaint_names_the_line_at_fault_and_its_own_reason() {
    let heading = "\
Error:   × error loading config
  ├─▶ error parsing
  ╰─▶ error parsing KDL

";
    let included = "\
Error:   × failed to parse included config
   ╭─[config.kdl:6:1]
 6 │ include \"halfling/gestures.kdl\"
 7 │ include \"halfling/binds.kdl\"
   · ───┬───
   ·    ╰── node starts here
   ╰────
Error:   × error parsing KDL

";
    let twice = "\
Error:   × keybind first defined here
   ╭─[binds.kdl:1:1]
 2 │   Mod+T { quit; }
   ·   ──┬──
   ·     ╰── node starts here
   ╰────
Error:   × duplicate keybind later defined here
   ╭─[binds.kdl:2:1]
 3 │   Mod+T { close-window; }
   ·   ──┬──
   ·     ╰── unexpected keybind
   ╰────
";
    let unknown = "\
Error:   × invalid keybind
  ├─▶ invalid keybind
  ╰─▶ invalid key: Foo
   ╭─[binds.kdl:3:1]
 4 │   Mod+Foo { quit; }
   ·   ───┬───
   ·      ╰── invalid value
   ╰────
";
    let missing = "\
Error:   × failed to read included config from \"/home/me/.config/niri/
  │ missing.kdl\"
  ╰─▶ No such file or
  │ directory (os error 2)
   ╭─[config.kdl:1:1]
 1 │ include \"missing.kdl\"
   · ───┬───
   ╰────
";
    for (said, plainly) in [
        (
            format!("{heading}{included}{unknown}"),
            "niri does not accept `Mod+Foo { quit; }`: invalid key: Foo",
        ),
        (
            format!("{heading}{twice}{unknown}"),
            "niri does not accept `Mod+T { close-window; }`: duplicate keybind later defined here",
        ),
        (
            format!("{heading}{missing}"),
            "niri does not accept `include \"missing.kdl\"`: No such file or directory (os error 2)",
        ),
        (
            heading.to_owned(),
            "niri does not accept it: error parsing KDL",
        ),
        ("odd".to_owned(), "niri does not accept it: odd"),
    ] {
        assert_eq!(plain(&said), plainly);
    }
}
