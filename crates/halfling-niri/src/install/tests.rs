use std::collections::BTreeMap;
use std::os::unix::fs::{MetadataExt as _, symlink};
use std::time::Duration;

use halfling_config::load_layers;
use halfling_config::niri::Bind;

use super::*;

/// A fresh directory standing in for niri's.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("halfling-install-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn niri(&self) -> PathBuf {
        self.0.join("niri")
    }

    fn path(&self, name: &str) -> PathBuf {
        self.niri().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        fs::create_dir_all(self.path(name).parent().unwrap()).unwrap();
        fs::write(self.path(name), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }

    /// Everything under niri's directory: contents, inode and times. Any write,
    /// rename or touch shows up as a difference.
    fn snapshot(&self) -> BTreeMap<PathBuf, (Vec<u8>, u64, i64, i64)> {
        fn walk(dir: &Path, into: &mut BTreeMap<PathBuf, (Vec<u8>, u64, i64, i64)>) {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            for entry in entries {
                let path = entry.unwrap().path();
                let meta = fs::symlink_metadata(&path).unwrap();
                if meta.is_dir() {
                    walk(&path, into);
                } else {
                    let contents = if meta.is_symlink() {
                        fs::read_link(&path)
                            .unwrap()
                            .into_os_string()
                            .into_encoded_bytes()
                    } else {
                        fs::read(&path).unwrap()
                    };
                    into.insert(
                        path,
                        (contents, meta.ino(), meta.mtime(), meta.mtime_nsec()),
                    );
                }
            }
        }
        let mut all = BTreeMap::new();
        walk(&self.niri(), &mut all);
        all
    }

    fn generate(&self, config: &str) -> Report {
        self.run(config, Request::default(), &accept)
    }

    fn run(
        &self,
        config: &str,
        request: Request,
        validate: &dyn Fn(&Path) -> Validation,
    ) -> Report {
        generate(&load(config), &self.niri(), request, &no_computer, validate)
    }

    fn assert_no_stage_left(&self) {
        for entry in fs::read_dir(self.niri()).into_iter().flatten() {
            let name = entry.unwrap().file_name();
            assert!(
                !name.to_string_lossy().starts_with(".halfling-stage"),
                "{name:?}"
            );
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn load(text: &str) -> Loaded {
    load_layers([(PathBuf::from("/c.toml"), Ok(text.to_owned()))])
}

/// No test talks to the system bus.
fn no_computer() -> Option<Computer> {
    None
}

fn accept(_: &Path) -> Validation {
    Validation::Valid
}

fn reject(_: &Path) -> Validation {
    Validation::Invalid("no".into())
}

fn changed(report: &Report) -> &[String] {
    match &report.outcome {
        Outcome::Installed { changed, .. } => changed,
        other => panic!("not installed: {other:?}"),
    }
}

/// Lets file times move on.
fn tick() {
    std::thread::sleep(Duration::from_millis(20));
}

const GAPS: &str = "[niri.layout]\ngaps = 16";

#[test]
fn the_computers_layout_is_written_with_our_options() {
    let dir = Dir::new("computer");
    let computer = || {
        Some(Computer {
            layout: "de".into(),
            ..Computer::default()
        })
    };
    let config = "[niri.input.keyboard]\nlayout = \"\"\noptions = \"compose:ralt\"";
    let report = generate(
        &load(config),
        &dir.niri(),
        Request::default(),
        &computer,
        &accept,
    );
    assert!(!changed(&report).is_empty());
    let text = fs::read_to_string(dir.niri().join("halfling/input.kdl")).unwrap();
    assert!(text.contains("layout \"de\""), "{text}");
}

#[test]
fn first_run_creates_the_tree() {
    let dir = Dir::new("first");
    let report = dir.generate("");
    assert_eq!(changed(&report).len(), 10, "{report:?}");
    assert!(dir.read(ENTRY).starts_with(MARKER));
    assert_eq!(dir.read(USER), USER_TEMPLATE);
    assert!(dir.read("halfling/binds.kdl").contains("Mod+T "));
    assert_eq!(entry_owner(&dir.niri()), Entry::Ours);
    dir.assert_no_stage_left();
}

#[test]
fn an_unchanged_config_writes_nothing() {
    let dir = Dir::new("same");
    dir.generate("");
    let before = dir.snapshot();
    tick();
    assert!(changed(&dir.generate("")).is_empty());
    assert_eq!(dir.snapshot(), before);
    dir.assert_no_stage_left();
}

#[test]
fn a_change_writes_only_the_file_it_is_in() {
    let dir = Dir::new("one");
    dir.generate("");
    let before = dir.snapshot();
    tick();
    assert_eq!(changed(&dir.generate(GAPS)), ["halfling/layout.kdl"]);
    let after = dir.snapshot();
    for (path, was) in &before {
        let same = after[path] == *was;
        assert_eq!(same, !path.ends_with("layout.kdl"), "{path:?}");
    }
}

#[test]
fn a_foreign_entry_is_never_overwritten() {
    let dir = Dir::new("foreign");
    dir.write(ENTRY, "// mine\nbinds {}\n");
    let before = dir.snapshot();
    assert_eq!(dir.generate("").outcome, Outcome::Unmanaged);
    assert_eq!(dir.snapshot(), before);

    // Nor a marker that is not on the first line, nor an empty file.
    for text in [format!("\n{MARKER}\n"), String::new()] {
        dir.write(ENTRY, &text);
        assert_eq!(dir.generate("").outcome, Outcome::Unmanaged);
        assert_eq!(dir.read(ENTRY), text);
    }
}

#[test]
fn a_symlinked_entry_is_foreign_whatever_it_points_to() {
    let dir = Dir::new("link");
    fs::create_dir_all(dir.niri()).unwrap();
    let elsewhere = dir.0.join("dotfiles.kdl");
    for target in [Some(format!("{MARKER}\n")), None] {
        let _ = fs::remove_file(dir.path(ENTRY));
        let _ = fs::remove_file(&elsewhere);
        if let Some(text) = &target {
            fs::write(&elsewhere, text).unwrap();
        }
        symlink(&elsewhere, dir.path(ENTRY)).unwrap();
        assert_eq!(dir.generate("").outcome, Outcome::Unmanaged);
        assert_eq!(fs::read_link(dir.path(ENTRY)).unwrap(), elsewhere);
        assert_eq!(fs::read_to_string(&elsewhere).ok(), target);
        assert!(!dir.path("halfling").exists());
    }
}

#[test]
fn user_kdl_is_never_modified() {
    let dir = Dir::new("user");
    dir.write(USER, "// precious\n");
    let meta = |dir: &Dir| dir.snapshot()[&dir.path(USER)].clone();
    let before = meta(&dir);
    tick();
    dir.generate("");
    dir.generate(GAPS);
    let adopt = Request {
        adopt: true,
        ..Request::default()
    };
    dir.run("", adopt, &accept);
    dir.run("", Request::default(), &reject);
    assert_eq!(meta(&dir), before);
}

#[test]
fn a_dangling_user_kdl_symlink_is_left_alone() {
    let dir = Dir::new("userlink");
    fs::create_dir_all(dir.niri()).unwrap();
    symlink(dir.0.join("nowhere"), dir.path(USER)).unwrap();
    dir.generate("");
    assert!(!dir.0.join("nowhere").exists());
    assert!(fs::symlink_metadata(dir.path(USER)).unwrap().is_symlink());
}

#[test]
fn nothing_is_installed_when_validation_fails() {
    let dir = Dir::new("invalid");
    dir.generate("");
    let before = dir.snapshot();
    tick();
    let report = dir.run(GAPS, Request::default(), &reject);
    assert_eq!(
        report.outcome,
        Outcome::Failed {
            error: "no".into(),
            fallback: false
        }
    );
    assert_eq!(dir.snapshot(), before);
    dir.assert_no_stage_left();
}

#[test]
fn a_bind_without_an_action_installs_nothing() {
    let dir = Dir::new("noaction");
    dir.generate("");
    let before = dir.snapshot();
    let report = dir.generate("[niri.binds.\"Mod+Alt+Y\"]\ntitle = \"x\"");
    assert!(
        matches!(report.outcome, Outcome::Failed { .. }),
        "{report:?}"
    );
    assert_eq!(dir.snapshot(), before);
}

#[test]
fn a_first_run_that_fails_installs_the_defaults() {
    let dir = Dir::new("fallback");
    // Rejects whatever has 16 pixel gaps.
    let picky = |config: &Path| {
        let layout = config.with_file_name("halfling").join("layout.kdl");
        if fs::read_to_string(layout).unwrap().contains("gaps 16") {
            Validation::Invalid("gaps".into())
        } else {
            Validation::Valid
        }
    };
    let report = dir.run(GAPS, Request::default(), &picky);
    assert_eq!(
        report.outcome,
        Outcome::Failed {
            error: "gaps".into(),
            fallback: true
        }
    );
    assert!(dir.read("halfling/layout.kdl").contains("gaps 4\n"));
    assert_eq!(entry_owner(&dir.niri()), Entry::Ours);

    // If the defaults are rejected too, there is nothing to install.
    let dir = Dir::new("nofallback");
    let report = dir.run(GAPS, Request::default(), &reject);
    assert_eq!(
        report.outcome,
        Outcome::Failed {
            error: "no".into(),
            fallback: false
        }
    );
    assert!(dir.snapshot().is_empty(), "{:?}", dir.snapshot());
}

#[test]
fn a_fault_in_user_kdl_still_installs() {
    let dir = Dir::new("usererror");
    dir.write(USER, "BROKEN\n");
    // Rejects an entry that reads a broken user file.
    let user = dir.path(USER);
    let fussy = move |config: &Path| {
        let entry = fs::read_to_string(config).unwrap();
        if entry.contains(user.to_str().unwrap()) {
            Validation::Invalid(format!("bad {}", config.display()))
        } else {
            Validation::Valid
        }
    };
    let report = dir.run(GAPS, Request::default(), &fussy);
    let Outcome::UserError {
        error,
        changed: written,
    } = &report.outcome
    else {
        panic!("{report:?}");
    };
    assert!(written.contains(&"halfling/layout.kdl".to_owned()));
    // Reported against the real directory, not the staging one.
    assert_eq!(error, &format!("bad {}", dir.path(ENTRY).display()));
    // niri would reject an entry that includes it, so it is left out.
    assert_eq!(dir.read(ENTRY), render::entry(None));
    assert_eq!(entry_owner(&dir.niri()), Entry::Ours);
    assert!(user_skipped(&dir.niri()));
    assert_eq!(dir.read(USER), "BROKEN\n");

    // Again with nothing new: still reported, nothing written.
    let before = dir.snapshot();
    tick();
    let report = dir.run(GAPS, Request::default(), &fussy);
    assert!(
        matches!(&report.outcome, Outcome::UserError { changed, .. } if changed.is_empty()),
        "{report:?}"
    );
    assert_eq!(dir.snapshot(), before);

    // Once niri accepts it, only the entry changes, and names it relatively.
    assert_eq!(changed(&dir.generate(GAPS)), [ENTRY]);
    assert!(dir.read(ENTRY).contains("include \"user.kdl\""));
    assert!(!user_skipped(&dir.niri()));
}

#[test]
fn a_broken_user_kdl_does_not_excuse_halflings_own_errors() {
    let dir = Dir::new("bothbroken");
    dir.generate("");
    dir.write(USER, "BROKEN\n");
    let before = dir.snapshot();
    let report = dir.run(GAPS, Request::default(), &reject);
    assert!(
        matches!(report.outcome, Outcome::Failed { .. }),
        "{report:?}"
    );
    assert_eq!(dir.snapshot(), before);
}

#[test]
fn a_validator_that_hangs_is_given_up_on() {
    let run = |script: &str, patience| {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        run_validation(command, patience)
    };
    let start = Instant::now();
    let patience = Duration::from_millis(100);
    assert_eq!(run("exec sleep 30", patience), Validation::TimedOut);
    assert!(start.elapsed() < Duration::from_secs(10));
    let patience = Duration::from_secs(10);
    assert_eq!(run("exit 0", patience), Validation::Valid);
    // More than a pipe holds: it must be read while niri runs.
    let loud = "head -c 200000 /dev/zero | tr '\\0' x >&2; exit 1";
    assert!(matches!(run(loud, patience), Validation::Invalid(e) if e.starts_with("xxx")));
    assert_eq!(
        run_validation(Command::new("/nonexistent/niri"), patience),
        Validation::Unavailable
    );
}

#[test]
fn a_timeout_installs_nothing_and_blames_no_one() {
    let dir = Dir::new("timeout");
    let report = dir.run(GAPS, Request::default(), &|_| Validation::TimedOut);
    assert!(
        matches!(&report.outcome, Outcome::Failed { error, fallback: false } if error.contains("in time")),
        "{report:?}"
    );
    assert!(!dir.path(ENTRY).exists());
    dir.assert_no_stage_left();
}

#[test]
fn stages_left_by_a_killed_generator_are_removed() {
    let dir = Dir::new("stale");
    dir.write(".halfling-stage-999999-0/halfling/layout.kdl", "old");
    dir.write("keep/.halfling-stage-nested", "not at the top");
    dir.write("elsewhere/file", "x");
    symlink(dir.path("elsewhere"), dir.path(".halfling-stage-link")).unwrap();

    let dry = Request {
        dry_run: true,
        ..Request::default()
    };
    dir.run(GAPS, dry, &accept);
    assert!(dir.path(".halfling-stage-999999-0").exists());

    changed(&dir.generate(GAPS));
    assert!(!dir.path(".halfling-stage-999999-0").exists());
    assert!(dir.path("keep/.halfling-stage-nested").exists());
    assert_eq!(dir.read("elsewhere/file"), "x");
}

#[test]
fn generators_take_turns() {
    let dir = Dir::new("race");
    let running = AtomicU32::new(0);
    let slow = |_: &Path| {
        assert_eq!(running.fetch_add(1, Ordering::SeqCst), 0, "two at once");
        std::thread::sleep(Duration::from_millis(50));
        running.fetch_sub(1, Ordering::SeqCst);
        Validation::Valid
    };
    std::thread::scope(|scope| {
        let runs: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| dir.run(GAPS, Request::default(), &slow)))
            .collect();
        for run in runs {
            changed(&run.join().unwrap());
        }
    });
    assert!(dir.read("halfling/layout.kdl").contains("gaps 16"));
    dir.assert_no_stage_left();
}

#[test]
fn a_read_only_directory_is_an_error_and_stays_as_it_was() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = Dir::new("readonly");
    dir.generate("");
    let before = dir.snapshot();
    let mode = |mode| fs::set_permissions(dir.niri(), fs::Permissions::from_mode(mode)).unwrap();
    mode(0o555);
    // Root may write anyway.
    let enforced = fs::write(dir.path("probe"), "").is_err();
    let report = dir.generate(GAPS);
    mode(0o755);
    if enforced {
        assert!(
            matches!(report.outcome, Outcome::Failed { .. }),
            "{report:?}"
        );
        assert_eq!(dir.snapshot(), before);
    }
}

#[test]
fn without_niri_the_files_are_installed_unchecked() {
    let dir = Dir::new("noniri");
    let report = dir.run("", Request::default(), &|_| Validation::Unavailable);
    assert!(matches!(
        report.outcome,
        Outcome::Installed {
            validated: false,
            ..
        }
    ));
    assert_eq!(
        validate_with("halfling-no-such-program", Path::new("x")),
        Validation::Unavailable
    );
}

#[test]
fn adopt_moves_the_foreign_file_aside() {
    let dir = Dir::new("adopt");
    let adopt = Request {
        adopt: true,
        ..Request::default()
    };
    dir.write(ENTRY, "// first\n");
    let report = dir.run("", adopt, &accept);
    assert_eq!(report.backup, Some(dir.path("config.kdl.pre-halfling")));
    assert_eq!(dir.read("config.kdl.pre-halfling"), "// first\n");
    assert_eq!(entry_owner(&dir.niri()), Entry::Ours);

    // A second time, the first backup is not overwritten.
    dir.write(ENTRY, "// second\n");
    let report = dir.run("", adopt, &accept);
    let backup = report.backup.unwrap();
    assert_ne!(backup, dir.path("config.kdl.pre-halfling"));
    assert_eq!(fs::read_to_string(backup).unwrap(), "// second\n");
    assert_eq!(dir.read("config.kdl.pre-halfling"), "// first\n");
}

#[test]
fn adopt_keeps_a_symlink_as_a_symlink() {
    let dir = Dir::new("adoptlink");
    fs::create_dir_all(dir.niri()).unwrap();
    fs::write(dir.0.join("dotfiles.kdl"), "// theirs\n").unwrap();
    symlink(dir.0.join("dotfiles.kdl"), dir.path(ENTRY)).unwrap();
    let adopt = Request {
        adopt: true,
        ..Request::default()
    };
    let backup = dir.run("", adopt, &accept).backup.unwrap();
    assert!(fs::symlink_metadata(&backup).unwrap().is_symlink());
    assert_eq!(
        fs::read_to_string(dir.0.join("dotfiles.kdl")).unwrap(),
        "// theirs\n"
    );
    assert_eq!(entry_owner(&dir.niri()), Entry::Ours);
}

#[test]
fn adopt_leaves_the_foreign_file_if_it_cannot_take_over() {
    let dir = Dir::new("adoptfail");
    dir.write(ENTRY, "// mine\n");
    let before = dir.snapshot();
    let adopt = Request {
        adopt: true,
        ..Request::default()
    };
    let report = dir.run("", adopt, &reject);
    assert!(
        matches!(report.outcome, Outcome::Failed { .. }),
        "{report:?}"
    );
    assert_eq!(dir.snapshot(), before);
    // Nor with a broken halfling config.
    let report = dir.run("nonsense =", adopt, &accept);
    assert!(matches!(report.outcome, Outcome::Kept { .. }), "{report:?}");
    assert_eq!(dir.snapshot(), before);
}

#[test]
fn manage_false_writes_nothing() {
    let dir = Dir::new("disabled");
    let report = dir.generate("[niri]\nmanage = false");
    assert_eq!(report.outcome, Outcome::Disabled);
    assert!(!dir.niri().exists());

    dir.generate("");
    let before = dir.snapshot();
    dir.generate("[niri]\nmanage = false\n[niri.layout]\ngaps = 16");
    assert_eq!(dir.snapshot(), before);
}

#[test]
fn a_rejected_layer_keeps_the_existing_files() {
    let dir = Dir::new("kept");
    dir.generate(GAPS);
    let before = dir.snapshot();
    tick();
    let report = dir.generate("[niri.layout]\ngaps = \"wide\"");
    assert!(matches!(report.outcome, Outcome::Kept { .. }), "{report:?}");
    assert_eq!(dir.snapshot(), before);

    // But with nothing there yet, what did load is used.
    let dir = Dir::new("kept-first");
    let report = dir.generate("[niri.layout]\ngaps = \"wide\"");
    assert_eq!(changed(&report).len(), 10);
}

#[test]
fn dry_run_writes_nothing() {
    let dir = Dir::new("dry");
    let dry = Request {
        dry_run: true,
        ..Request::default()
    };
    assert_eq!(changed(&dir.run("", dry, &accept)).len(), 10);
    assert!(!dir.niri().exists());

    dir.write(ENTRY, "// mine\n");
    let before = dir.snapshot();
    let report = dir.run(
        "",
        Request {
            adopt: true,
            dry_run: true,
            ..Request::default()
        },
        &accept,
    );
    assert!(report.backup.is_some());
    assert_eq!(dir.snapshot(), before);
}

/// With the real niri, when there is one.
mod niri {
    use super::*;
    use crate::render::tests::everything;

    fn available() -> bool {
        let found = Command::new("niri").arg("--version").output().is_ok();
        if !found {
            eprintln!("skipped: niri is not on PATH");
        }
        found
    }

    fn real(dir: &Dir, loaded: &Loaded) -> Report {
        generate(
            loaded,
            &dir.niri(),
            Request::default(),
            &no_computer,
            &validate_with_niri,
        )
    }

    #[test]
    fn accepts_the_defaults_and_every_option() {
        if !available() {
            return;
        }
        let dir = Dir::new("real");
        let mut loaded = load("");
        for config in [loaded.config.niri.clone(), everything()] {
            loaded.config.niri = config;
            let report = real(&dir, &loaded);
            assert!(
                matches!(
                    report.outcome,
                    Outcome::Installed {
                        validated: true,
                        ..
                    }
                ),
                "{report:?}"
            );
            assert_eq!(validate_with_niri(&dir.path(ENTRY)), Validation::Valid);
        }
    }

    #[test]
    fn rejects_a_key_that_does_not_exist() {
        if !available() {
            return;
        }
        let dir = Dir::new("badkey");
        real(&dir, &load(""));
        let before = dir.snapshot();
        let report = real(
            &dir,
            &load("[niri.binds.\"Mod+NoSuchKey\"]\naction = \"quit\""),
        );
        let Outcome::Failed { error, .. } = &report.outcome else {
            panic!("{report:?}");
        };
        assert!(error.contains("keybind"), "{error}");
        assert_eq!(dir.snapshot(), before);
    }

    #[test]
    fn tells_the_users_mistakes_from_its_own() {
        if !available() {
            return;
        }
        let dir = Dir::new("realuser");
        // A relative include of the user's resolves as it will for niri.
        dir.write("mine/rules.kdl", "window-rule { opacity 0.9; }\n");
        dir.write(USER, "include \"mine/rules.kdl\"\n");
        let report = real(&dir, &load(""));
        assert!(
            matches!(report.outcome, Outcome::Installed { .. }),
            "{report:?}"
        );

        dir.write(USER, "nonsense\n");
        let report = real(&dir, &load(GAPS));
        let Outcome::UserError { error, .. } = &report.outcome else {
            panic!("{report:?}");
        };
        assert!(error.contains("user.kdl"), "{error}");
        assert!(dir.read("halfling/layout.kdl").contains("gaps 16"));
        // What is installed works, without the user's file.
        assert_eq!(validate_with_niri(&dir.path(ENTRY)), Validation::Valid);
        assert!(user_skipped(&dir.niri()));

        dir.write(USER, "window-rule { opacity 0.9; }\n");
        let report = real(&dir, &load(GAPS));
        assert_eq!(changed(&report), [ENTRY]);
        assert!(!user_skipped(&dir.niri()));
        assert_eq!(validate_with_niri(&dir.path(ENTRY)), Validation::Valid);
    }

    /// The user's binds and outputs must win over halfling's.
    #[test]
    fn overrides_in_user_kdl_are_accepted() {
        if !available() {
            return;
        }
        let dir = Dir::new("override");
        dir.write(
            USER,
            "binds { Mod+T { spawn \"foot\"; }; }\noutput \"eDP-1\" { scale 1.0; }\n",
        );
        let mut loaded = load("[niri.outputs.eDP-1]\nscale = 2");
        loaded.config.niri.binds.insert(
            "Mod+Alt+Y".into(),
            Bind {
                action: "quit".into(),
                ..Bind::default()
            },
        );
        let report = real(&dir, &loaded);
        assert!(
            matches!(report.outcome, Outcome::Installed { .. }),
            "{report:?}"
        );
    }
}

#[test]
fn a_user_screenshot_path_wins_over_the_generated_one() {
    let dir = Dir::new("screenshots");
    let shots = "[capture]\ndirectory = \"/srv/shots\"\nfilename = \"s %H\"\n";
    dir.generate(shots);
    assert!(
        dir.read("halfling/misc.kdl")
            .contains("screenshot-path \"/srv/shots/s %H.png\"")
    );
    assert_eq!(crate::user_screenshot_path(&dir.niri()), None);

    dir.write("user.kdl", "screenshot-path \"~/mine/%F.png\"\n");
    dir.generate(shots);
    assert_eq!(
        crate::user_screenshot_path(&dir.niri()),
        Some(Some("~/mine/%F.png".into()))
    );
    // Included after halfling's, so niri takes the user's.
    let entry = dir.read("config.kdl");
    let at = |text: &str| entry.find(text).unwrap();
    assert!(at("halfling/misc.kdl") < at("include \"user.kdl\""));

    // Not if `config.kdl` is not halfling's, and so does not include it.
    let ours = dir.read("config.kdl");
    dir.write("config.kdl", "// mine\n");
    assert_eq!(crate::user_screenshot_path(&dir.niri()), None);
    dir.write("config.kdl", &ours);

    // `null`, an include, and the last one counting.
    dir.write("more.kdl", "screenshot-path null\n");
    dir.write(
        "user.kdl",
        "screenshot-path \"/a.png\"\ninclude \"more.kdl\"\n",
    );
    assert_eq!(crate::user_screenshot_path(&dir.niri()), Some(None));
}

#[test]
fn a_rejected_window_rule_costs_only_itself() {
    let dir = Dir::new("bad-rule");
    let config = "[[niri.window_rules]]\nname = \"good\"\nopacity = 0.5\n\
                  [[niri.window_rules]]\nname = \"bad\"\nscroll_factor = 500\n";
    let report = dir.run(config, Request::default(), &validate_with_niri);
    let Outcome::RulesRejected { rejected, .. } = &report.outcome else {
        // Without niri nothing is checked.
        assert!(
            matches!(
                report.outcome,
                Outcome::Installed {
                    validated: false,
                    ..
                }
            ),
            "{report:?}"
        );
        return;
    };
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].name, "bad");
    let rules = dir.read("halfling/window-rules.kdl");
    assert!(
        rules.contains("// good") && !rules.contains("scroll-factor"),
        "{rules}"
    );
    assert_eq!(validate_with_niri(&dir.path(ENTRY)), Validation::Valid);
    dir.assert_no_stage_left();
}

#[test]
fn an_edit_made_while_generating_is_not_lost() {
    let dir = Dir::new("latest");
    let old = load("[niri.layout]\ngaps = 11\n");
    let new = load("[niri.layout]\ngaps = 22\n");
    let report = crate::generate_latest(
        &old,
        &|| new.clone(),
        &dir.niri(),
        Request::default(),
        &no_computer,
        &accept,
    );
    assert!(report.outcome.is_success(), "{report:?}");
    let mut all = String::new();
    for entry in fs::read_dir(dir.niri().join("halfling")).unwrap() {
        all += &fs::read_to_string(entry.unwrap().path()).unwrap();
    }
    assert!(all.contains("gaps 22") && !all.contains("gaps 11"), "{all}");
}

#[test]
fn gestures_are_written_only_for_a_niri_that_knows_them() {
    let dir = Dir::new("gestures");
    dir.generate("");
    assert_eq!(dir.read("halfling/gestures.kdl"), crate::render::HEADER);
    let patched = Request {
        swipes: true,
        ..Request::default()
    };
    dir.run("", patched, &accept);
    let text = dir.read("halfling/gestures.kdl");
    assert!(text.contains("window-fingers 3"), "{text}");
    assert!(!text.contains("locked"), "{text}");
    let locks = Request {
        swipe_lock: true,
        ..patched
    };
    dir.run("", locks, &accept);
    let text = dir.read("halfling/gestures.kdl");
    assert!(text.contains("locked {"), "{text}");

    // Gesture settings off: the lock still holds swipes back, and nothing else
    // is said about them.
    let off = "[gestures]\nenabled = false\n";
    dir.run(off, locks, &accept);
    let text = dir.read("halfling/gestures.kdl");
    assert!(!text.contains("swipes"), "{text}");
    let only = Request {
        swipe_lock_only: true,
        maximize_request: true,
        window_memory: true,
        ..locks
    };
    dir.run(off, only, &accept);
    let text = dir.read("halfling/gestures.kdl");
    assert!(text.contains("locked-only"), "{text}");
    assert!(text.contains("locked {"), "{text}");
    assert!(!text.contains("window-fingers"), "{text}");
    dir.run(
        "[gestures]\nenabled = false\nlock_volume = false\n",
        only,
        &accept,
    );
    let text = dir.read("halfling/gestures.kdl");
    assert!(text.contains("locked-only"), "{text}");
    assert!(!text.contains("locked {"), "{text}");

    // An entry niri refuses is left out, and named.
    let refuse = |file: &Path| {
        let text = std::fs::read_to_string(file.with_file_name("halfling/gestures.kdl"))
            .or_else(|_| std::fs::read_to_string(file))
            .unwrap_or_default();
        if text.contains("Ctrl+Nope") {
            Validation::Invalid("no such key".into())
        } else {
            Validation::Valid
        }
    };
    let report = dir.run(
        "[[gestures.apps]]\nname = \"Bad\"\nleft = \"Ctrl+Nope\"\n[[gestures.apps]]\nname = \"Good\"\nleft = \"none\"",
        patched,
        &refuse,
    );
    let Outcome::RulesRejected { rejected, .. } = &report.outcome else {
        panic!("{report:?}");
    };
    assert_eq!(rejected.len(), 1, "{rejected:?}");
    assert_eq!(rejected[0].name, "swipes: Bad");
    let text = dir.read("halfling/gestures.kdl");
    assert!(
        text.contains("Good") && !text.contains("Ctrl+Nope"),
        "{text}"
    );

    // Back on a niri without the patches, the section goes.
    dir.generate("");
    assert_eq!(dir.read("halfling/gestures.kdl"), crate::render::HEADER);
}
