//! The config of the niri the login screen runs in: nothing but the screen
//! itself, with the keyboard and displays of the system's settings so that a
//! password types as it does in the session and the scale matches.

use halfling_config::{Config, Origin, Origins};
use halfling_niri::Computer;

/// niri's side of the login screen, without the program it runs.
pub const BASE: &str = include_str!("greeter.kdl");

/// For the `gestures` section of a niri that can be told: every swipe does
/// nothing.
const SWIPES: &str = "    swipes {\n        ignore-all\n    }\n";

/// The whole config. `program` is the login screen itself; niri quits when it
/// ends, so that greetd can go on. `ignore_swipes` for a niri that can be told
/// to: nothing is to be had by swiping at the login screen. `computer` answers
/// for the computer's keyboard ([`halfling_niri::computer_keyboard`]).
pub fn config(
    system: &Config,
    origins: &Origins,
    program: &str,
    ignore_swipes: bool,
    computer: &dyn Fn() -> Option<Computer>,
) -> String {
    let mut niri = system.niri.clone();
    // Without a layout of the system file's own, niri takes the system's
    // (localectl), which halfling's compiled "us" would hide.
    if origins.of(&["niri", "input", "keyboard", "layout"]) == Origin::Default {
        niri.input.keyboard.layout = String::new();
    }
    halfling_niri::fill_computer_keyboard(&mut niri.input.keyboard, computer);
    let mut text = if ignore_swipes {
        // Inside the section that is there: one file may not have two.
        BASE.replacen("\ngestures {\n", &format!("\ngestures {{\n{SWIPES}"), 1)
    } else {
        BASE.to_owned()
    };
    niri.binds.clear();
    if let Ok(files) = halfling_niri::render(&niri, None, false) {
        for name in ["halfling/input.kdl", "halfling/outputs.kdl"] {
            if let Some(file) = files.get(name) {
                text.push('\n');
                text.push_str(file);
            }
        }
    }
    text.push_str(&format!(
        "\nspawn-sh-at-startup {}\n",
        // niri gives what it starts no output, so the messages need a way of
        // their own to the journal, where there is one.
        kdl_string(&format!(
            "if command -v systemd-cat > /dev/null; \
             then systemd-cat -t halfling-greeter {0}; else {0}; fi ; \
             niri msg action quit --skip-confirmation",
            shell_word(program)
        ))
    ));
    text
}

fn shell_word(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

fn kdl_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validate(text: &str) {
        let dir = std::env::temp_dir().join(format!("halfling-kdl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("greeter-{}.kdl", text.len()));
        std::fs::write(&path, text).unwrap();
        // Only reads the file: no compositor is started.
        let done = std::process::Command::new("niri")
            .arg("validate")
            .arg("-c")
            .arg(&path)
            .output()
            .expect("niri, from the dev shell");
        assert!(
            done.status.success(),
            "{}\n{text}",
            String::from_utf8_lossy(&done.stderr)
        );
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn niri_accepts_it_with_the_compiled_defaults() {
        let text = config(
            &Config::default(),
            &Origins::default(),
            "/x/bin/it's",
            false,
            &|| None,
        );
        assert!(!text.contains("swipes"), "{text}");
        assert!(!text.contains("layout \"us\""), "{text}");
        assert!(!text.contains("numlock"));
        assert!(text.contains(r"then systemd-cat -t halfling-greeter '/x/bin/it'\\''s'; else"));
        validate(&text);
        validate(BASE);
    }

    #[test]
    fn swipes_are_ignored_where_niri_can() {
        let text = config(&Config::default(), &Origins::default(), "/x", true, &|| {
            None
        });
        assert!(text.contains("ignore-all"), "{text}");
        // niri refuses a second section in one file.
        assert_eq!(text.matches("\ngestures {").count(), 1, "{text}");
        // Only the patched niri takes it (the flake's check has that one).
        if halfling_niri::gestures::lock_understood(&halfling_niri::validate_with_niri) {
            validate(&text);
        }
    }

    #[test]
    fn the_system_files_displays_are_used() {
        let loaded = halfling_config::load_layers([(
            "system".into(),
            Ok("[niri.outputs.\"Virtual-1\"]\nscale = 2.0\n".to_owned()),
        )]);
        let text = config(&loaded.config, &Origins::default(), "/x", false, &|| None);
        assert!(text.contains("output \"Virtual-1\""), "{text}");
        validate(&text);
    }

    #[test]
    fn options_without_a_layout_carry_the_computers() {
        let loaded = halfling_config::load_layers([(
            "system".into(),
            Ok("[niri.input.keyboard]\noptions = \"compose:ralt\"\n".to_owned()),
        )]);
        let computer = || {
            Some(Computer {
                layout: "de".into(),
                options: "grp:alt_shift_toggle".into(),
                ..Computer::default()
            })
        };
        let text = config(&loaded.config, &Origins::default(), "/x", false, &computer);
        assert!(text.contains("layout \"de\""), "{text}");
        assert!(
            text.contains("options \"grp:alt_shift_toggle,compose:ralt\""),
            "{text}"
        );
        validate(&text);
    }
}
