//! `halflingctl rules`: the window rules of the config, listed and edited
//! without a shell. Only choosing a window asks the shell.

use std::io::Read as _;
use std::process::ExitCode;

use clap::{Args, Subcommand};
use halfling_config::edit::{RuleChange, change_window_rules};
use halfling_config::rules::{Match, TextKind, TextMatch, WindowRule, unique_name};
use halfling_config::{Loaded, Paths};
use halfling_ipc::Request;
use halfling_ipc::rules::RulesAction;
use halfling_niri::rules::{check, render, user_rules};
use halfling_niri::{Outcome, USER, apply, validate_with_niri};

#[derive(Subcommand)]
pub enum RulesCommand {
    /// Print the rules in the order niri applies them: a later one wins.
    List,
    /// Print one rule, as config and as niri gets it.
    Show { rule: String },
    /// Choose a window and write a rule for it.
    Pick {
        /// Choose from a list rather than by pointing.
        #[arg(long)]
        list: bool,
        /// Only print the window's id.
        #[arg(long)]
        no_open: bool,
    },
    /// Write a rule for the focused window.
    New,
    /// Add a rule at the end.
    Add(Box<AddOptions>),
    /// Remove a rule, by name or number.
    Remove { rule: String },
    /// Switch a rule on.
    Enable { rule: String },
    /// Switch a rule off, keeping it.
    Disable { rule: String },
    /// Move a rule to another number.
    Move { rule: String, to: usize },
}

#[derive(Args, Default)]
pub struct AddOptions {
    /// What to call it.
    #[arg(long)]
    name: Option<String>,
    /// The app id is exactly this.
    #[arg(
        long,
        value_name = "TEXT",
        allow_hyphen_values = true,
        allow_hyphen_values = true
    )]
    app_id: Option<String>,
    #[arg(
        long,
        value_name = "TEXT",
        allow_hyphen_values = true,
        conflicts_with = "app_id"
    )]
    app_id_contains: Option<String>,
    #[arg(long, value_name = "TEXT", allow_hyphen_values = true, conflicts_with_all = ["app_id", "app_id_contains"])]
    app_id_starts_with: Option<String>,
    #[arg(long, value_name = "REGEX", allow_hyphen_values = true, conflicts_with_all = ["app_id", "app_id_contains", "app_id_starts_with"])]
    app_id_regex: Option<String>,
    /// The title is exactly this.
    #[arg(
        long,
        value_name = "TEXT",
        allow_hyphen_values = true,
        allow_hyphen_values = true
    )]
    title: Option<String>,
    #[arg(
        long,
        value_name = "TEXT",
        allow_hyphen_values = true,
        conflicts_with = "title"
    )]
    title_contains: Option<String>,
    #[arg(long, value_name = "TEXT", allow_hyphen_values = true, conflicts_with_all = ["title", "title_contains"])]
    title_starts_with: Option<String>,
    #[arg(long, value_name = "REGEX", allow_hyphen_values = true, conflicts_with_all = ["title", "title_contains", "title_starts_with"])]
    title_regex: Option<String>,
    /// A property, such as opacity=0.9 or focus_ring.width=2; the value is
    /// TOML or plain text. May be given more than once.
    #[arg(long = "set", value_name = "KEY=VALUE")]
    set: Vec<String>,
    /// Read the rule, or the rest of it, as TOML from standard input.
    #[arg(long)]
    toml: bool,
    /// Match every window, with no condition.
    #[arg(long)]
    all_windows: bool,
}

fn value(text: &str) -> toml::Value {
    // A TOML value if it is one, and else the text itself.
    format!("v = {text}")
        .parse::<toml::Table>()
        .ok()
        .filter(|table| table.len() == 1)
        .and_then(|mut table| table.remove("v"))
        .unwrap_or_else(|| toml::Value::String(text.to_owned()))
}

/// Whether the key holds text, so that `--set open_on_workspace=1` means "1".
fn is_text(key: &str) -> bool {
    let last = key.rsplit('.').next().unwrap_or(key);
    matches!(
        last,
        "name" | "open_on_output" | "open_on_workspace" | "from" | "to" | "relative_to" | "in"
    ) || last.ends_with("color")
}

/// The rule the options describe.
fn built(options: &AddOptions, stdin: &str) -> Result<WindowRule, String> {
    let fragment: toml::Table = stdin
        .parse()
        .map_err(|error: toml::de::Error| format!("standard input: {}", error.message()))?;
    let mut rule = WindowRule::from_table(fragment)?;
    let text = |exact: &Option<String>,
                contains: &Option<String>,
                starts: &Option<String>,
                regex: &Option<String>| {
        [
            (TextKind::Is, exact),
            (TextKind::Contains, contains),
            (TextKind::StartsWith, starts),
            (TextKind::Regex, regex),
        ]
        .into_iter()
        .find_map(|(kind, text)| text.as_ref().map(|text| TextMatch::new(kind, text)))
    };
    let flags = Match {
        app_id: text(
            &options.app_id,
            &options.app_id_contains,
            &options.app_id_starts_with,
            &options.app_id_regex,
        ),
        title: text(
            &options.title,
            &options.title_contains,
            &options.title_starts_with,
            &options.title_regex,
        ),
        ..Match::default()
    };
    if !flags.is_empty() {
        rule.matches.push(flags);
    }
    if let Some(name) = &options.name {
        rule.name.clone_from(name);
    }
    for setting in &options.set {
        let (key, text) = setting
            .split_once('=')
            .ok_or_else(|| format!("`{setting}` is not KEY=VALUE"))?;
        let value = if is_text(key) && !text.starts_with(['"', '\'']) {
            toml::Value::String(text.to_owned())
        } else {
            value(text)
        };
        rule = rule.with(key, Some(value))?;
    }
    if rule.matches.iter().all(Match::is_empty) && !options.all_windows {
        return Err("give something to match, or --all-windows".into());
    }
    Ok(rule)
}

/// A rule by its name, or else by the number `list` shows.
fn find<'a>(rules: &'a [WindowRule], said: &str) -> Result<(usize, &'a WindowRule), String> {
    let named: Vec<_> = rules
        .iter()
        .enumerate()
        .filter(|(_, rule)| rule.name == said)
        .collect();
    match named[..] {
        [found] => return Ok(found),
        [] => {}
        _ => {
            return Err(format!(
                "more than one rule is called {said:?}; use its number"
            ));
        }
    }
    said.parse::<usize>()
        .ok()
        .and_then(|number| number.checked_sub(1))
        .and_then(|at| rules.get(at).map(|rule| (at, rule)))
        .ok_or_else(|| format!("there is no rule {said:?}"))
}

fn fail(error: impl std::fmt::Display) -> ExitCode {
    eprintln!("halflingctl: {error}");
    ExitCode::FAILURE
}

/// Writes the change and brings niri's files up to it.
fn save(paths: &Paths, change: &RuleChange) -> ExitCode {
    if let Err(error) = change_window_rules(paths, change) {
        return fail(error);
    }
    let loaded = halfling_config::load(paths);
    let report = apply(
        &loaded,
        paths,
        "halflingctl",
        halfling_niri::Request::default(),
    );
    match report.outcome {
        Outcome::Installed { .. } | Outcome::Disabled => ExitCode::SUCCESS,
        Outcome::UserError { .. } => {
            eprintln!("note: user.kdl has an error and is left out of niri's config");
            ExitCode::SUCCESS
        }
        Outcome::Unmanaged => {
            eprintln!("note: niri's config is not halfling's, so the rule is only saved");
            ExitCode::SUCCESS
        }
        Outcome::RulesRejected { rejected, .. } => {
            for rule in rejected {
                eprintln!("the rule \"{}\" is left out: {}", rule.name, rule.error);
            }
            ExitCode::FAILURE
        }
        Outcome::Failed { error, .. } => fail(format!("saved, but niri's files were not: {error}")),
        Outcome::Kept { errors } => fail(format!("saved, but niri's files were not: {errors}")),
    }
}

fn line(number: usize, rule: &WindowRule) -> String {
    let state = if rule.enabled { "on " } else { "off" };
    let name = halfling_config::rules::shorten(&rule.name, 80);
    let matches = halfling_config::rules::shorten(&rule.describe_matches(), 120);
    if name.is_empty() {
        format!("{number}\t{state}\t{matches}")
    } else {
        format!("{number}\t{state}\t{name}: {matches}")
    }
}

fn list(paths: &Paths, loaded: &Loaded, json: bool) -> ExitCode {
    let rules = &loaded.config.niri.window_rules;
    if json {
        return match serde_json::to_string(rules) {
            Ok(text) => {
                println!("{text}");
                ExitCode::SUCCESS
            }
            Err(error) => fail(error),
        };
    }
    let radius = loaded.config.niri.window.corner_radius;
    if radius > 0 {
        println!("-\tbuilt in\tevery window: corner radius {radius}");
    }
    for (at, rule) in rules.iter().enumerate() {
        println!("{}", line(at + 1, rule));
    }
    if let Some(dir) = &paths.niri {
        let user = user_rules(&dir.join(USER));
        for rule in &user.rules {
            let matches = if rule.matches.is_empty() {
                "any window".into()
            } else {
                rule.matches.join(" or ")
            };
            println!("-\tuser.kdl\t{matches}: {}", rule.properties.join("; "));
        }
        for problem in &user.problems {
            eprintln!("warning: {problem}");
        }
    }
    ExitCode::SUCCESS
}

pub fn run(command: RulesCommand, json: bool) -> ExitCode {
    let paths = Paths::from_env();
    let ask = |action| crate::send(&Request::Rules { action }, json);
    match command {
        RulesCommand::Pick { list, no_open } => {
            return ask(RulesAction::Pick {
                list,
                open: !no_open,
            });
        }
        RulesCommand::New => return ask(RulesAction::New),
        _ => {}
    }
    let loaded = halfling_config::load(&paths);
    let status = crate::report(&loaded);
    let rules = &loaded.config.niri.window_rules;
    let found = |said: &str| find(rules, said).map(|(at, rule)| (at, rule.clone()));
    let change = match command {
        RulesCommand::List => {
            list(&paths, &loaded, json);
            return status;
        }
        RulesCommand::Show { rule } => {
            return match found(&rule) {
                Ok((_, rule)) => {
                    let mut table = toml::Table::new();
                    table.insert("window_rules".into(), vec![rule.to_table()].into());
                    let mut niri = toml::Table::new();
                    niri.insert("niri".into(), table.into());
                    println!("{niri}");
                    print!("{}", render(&rule));
                    status
                }
                Err(error) => fail(error),
            };
        }
        RulesCommand::Add(options) => {
            let mut stdin = String::new();
            if options.toml
                && let Err(error) = std::io::stdin().take(1 << 20).read_to_string(&mut stdin)
            {
                return fail(error);
            }
            let mut rule = match built(&options, &stdin) {
                Ok(rule) => rule,
                Err(error) => return fail(error),
            };
            if rule.name.is_empty() {
                let base = rule
                    .matches
                    .first()
                    .and_then(|m| m.app_id.as_ref())
                    .map_or("Rule", |app_id| app_id.text.as_str());
                rule.name = unique_name(rules, base);
            } else if rules.iter().any(|known| known.name == rule.name) {
                return fail(format!("there is already a rule called {:?}", rule.name));
            }
            if let Err(error) = check(&rule, &validate_with_niri) {
                return fail(format!("not added: {error}"));
            }
            RuleChange::Add(rule)
        }
        RulesCommand::Remove { rule } => match found(&rule) {
            Ok((at, old)) => RuleChange::Remove { at, old },
            Err(error) => return fail(error),
        },
        RulesCommand::Enable { rule } | RulesCommand::Disable { rule } if found(&rule).is_err() => {
            return fail(format!("there is no rule {rule:?}"));
        }
        RulesCommand::Enable { rule } => {
            let Ok((at, old)) = found(&rule) else {
                return ExitCode::FAILURE;
            };
            let new = WindowRule {
                enabled: true,
                ..old.clone()
            };
            if let Err(error) = check(&new, &validate_with_niri) {
                return fail(format!("not switched on: {error}"));
            }
            RuleChange::Replace { at, old, new }
        }
        RulesCommand::Disable { rule } => {
            let Ok((at, old)) = found(&rule) else {
                return ExitCode::FAILURE;
            };
            let new = WindowRule {
                enabled: false,
                ..old.clone()
            };
            RuleChange::Replace { at, old, new }
        }
        RulesCommand::Move { rule, to } => match found(&rule) {
            Ok(_) if to == 0 || to > rules.len() => {
                return fail(format!("the number has to be 1 to {}", rules.len()));
            }
            Ok((at, old)) => RuleChange::Move {
                at,
                old,
                to: to - 1,
            },
            Err(error) => return fail(error),
        },
        RulesCommand::Pick { .. } | RulesCommand::New => return ExitCode::FAILURE,
    };
    save(&paths, &change)
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use halfling_config::rules::BlockOutFrom;

    use super::*;

    #[derive(Parser)]
    struct Line {
        #[command(subcommand)]
        command: RulesCommand,
    }

    fn parsed(words: &[&str]) -> Option<RulesCommand> {
        let words = ["rules"].iter().chain(words);
        Line::try_parse_from(words).ok().map(|line| line.command)
    }

    fn added(words: &[&str], stdin: &str) -> Result<WindowRule, String> {
        let words: Vec<_> = ["add"].iter().chain(words).copied().collect();
        match parsed(&words) {
            Some(RulesCommand::Add(options)) => built(&options, stdin),
            _ => Err("usage".into()),
        }
    }

    #[test]
    fn every_command_parses() {
        for words in [
            &["list"][..],
            &["show", "a"],
            &["pick"],
            &["pick", "--list", "--no-open"],
            &["new"],
            &["add", "--app-id", "foot"],
            &["remove", "2"],
            &["enable", "a"],
            &["disable", "a"],
            &["move", "a", "1"],
        ] {
            assert!(parsed(words).is_some(), "{words:?}");
        }
        assert!(parsed(&["move", "a"]).is_none());
        assert!(parsed(&["add", "--app-id", "a", "--app-id-regex", "b"]).is_none());
    }

    #[test]
    fn a_rule_is_built_from_flags_and_a_fragment() {
        let rule = added(
            &[
                "--app-id",
                "foot",
                "--title-starts-with",
                "-x",
                "--set",
                "opacity=0.9",
                "--set",
                "open_floating=true",
                "--set",
                "open_on_workspace=2",
                "--set",
                "default_column_width=800px",
                "--set",
                "block_out_from=screencast",
                "--set",
                "border.active_color=#f00",
                "--set",
                "corner_radius=[1, 2, 3, 4]",
                "--toml",
            ],
            "name = \"t\"\nmin_width = 10\n[[exclude]]\nis_floating = true\n",
        )
        .unwrap();
        assert_eq!(rule.name, "t");
        assert_eq!(rule.matches.len(), 1);
        assert_eq!(
            rule.matches[0].title.as_ref().unwrap().kind,
            TextKind::StartsWith
        );
        assert_eq!(rule.excludes[0].is_floating, Some(true));
        assert_eq!((rule.opacity, rule.min_width), (Some(0.9), Some(10)));
        assert_eq!(rule.open_on_workspace.as_deref(), Some("2"));
        assert_eq!(rule.block_out_from, Some(BlockOutFrom::Screencast));
        assert_eq!(rule.border.unwrap().active_color.as_deref(), Some("#f00"));

        assert!(added(&["--set", "opacity=1"], "").is_err());
        assert!(added(&["--set", "opacity=1", "--all-windows"], "").is_ok());
        assert!(added(&["--app-id", "a", "--set", "opacity"], "").is_err());
        assert!(added(&["--app-id", "a", "--set", "nope=1"], "").is_err());
        assert!(added(&["--toml"], "nope = 1").is_err());
        assert!(added(&["--toml"], "= =").is_err());
    }

    #[test]
    fn a_rule_is_found_by_name_or_number() {
        let named = |name: &str| WindowRule {
            name: name.into(),
            ..WindowRule::default()
        };
        let rules = [named("2"), named("b"), named("c"), named("c")];
        assert_eq!(find(&rules, "2").unwrap().0, 0);
        assert_eq!(find(&rules, "b").unwrap().0, 1);
        assert_eq!(find(&rules, "3").unwrap().0, 2);
        for none in ["c", "0", "9", "zz"] {
            assert!(find(&rules, none).is_err(), "{none}");
        }
    }
}
