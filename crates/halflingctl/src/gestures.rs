//! `halflingctl gestures`: what a sideways swipe does in each application,
//! listed and edited without a shell.

use std::process::ExitCode;

use clap::{Args, Subcommand};
use halfling_config::edit::change_gesture_apps;
use halfling_config::gestures::{
    DISTANCE_RANGE, GestureApp, SwipeAction, Trigger, bound_chord, unique_name,
};
use halfling_config::rules::{TextKind, TextMatch, shorten};
use halfling_config::{Config, Paths};
use halfling_niri::{Outcome, apply};

#[derive(Subcommand)]
pub enum GesturesCommand {
    /// Print the layout and the entries; the first that matches a window decides.
    List,
    /// Print one entry, by name or number.
    Show { entry: String },
    /// Add an entry at the top.
    Add(Box<AddOptions>),
    /// Remove an entry.
    Remove { entry: String },
    /// Switch an entry on.
    Enable { entry: String },
    /// Switch an entry off, keeping it.
    Disable { entry: String },
}

#[derive(Args, Default)]
pub struct AddOptions {
    /// What to call it.
    #[arg(long)]
    name: Option<String>,
    /// The app id is exactly this.
    #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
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
    /// Match every window.
    #[arg(long)]
    all_apps: bool,
    /// What swiping left does: keys such as Ctrl+Page_Down, forward or none.
    #[arg(long, value_name = "ACTION")]
    left: Option<String>,
    /// What swiping right does.
    #[arg(long, value_name = "ACTION")]
    right: Option<String>,
    /// Trigger again every this much further travel.
    #[arg(long, value_name = "DISTANCE", num_args = 0..=1, default_missing_value = "100")]
    repeat: Option<u32>,
    /// Travel before the first trigger.
    #[arg(long)]
    distance: Option<u32>,
}

fn action(config: &Config, said: Option<&str>) -> Result<SwipeAction, String> {
    let action = SwipeAction::parse(said.unwrap_or("forward"))?;
    if let SwipeAction::Keys(chord) = &action
        && let Some(why) = bound_chord(&config.niri, chord)
    {
        return Err(format!("{chord} cannot be used: {why}"));
    }
    Ok(action)
}

fn built(config: &Config, options: &AddOptions) -> Result<GestureApp, String> {
    let app_id = [
        (TextKind::Is, &options.app_id),
        (TextKind::Contains, &options.app_id_contains),
        (TextKind::StartsWith, &options.app_id_starts_with),
        (TextKind::Regex, &options.app_id_regex),
    ]
    .into_iter()
    .find_map(|(kind, text)| text.as_ref().map(|text| TextMatch::new(kind, text)));
    if app_id.is_some() == options.all_apps {
        return Err("give either something the app id is, or --all-apps".into());
    }
    if options.left.is_none() && options.right.is_none() {
        return Err("say what --left or --right does".into());
    }
    let distance = |value: u32| {
        if DISTANCE_RANGE.contains(&value) {
            Ok(value)
        } else {
            Err(format!(
                "a distance is {} to {}",
                DISTANCE_RANGE.start(),
                DISTANCE_RANGE.end()
            ))
        }
    };
    let apps = &config.gestures.apps;
    let name = match &options.name {
        Some(name) if apps.iter().any(|app| app.name == *name) => {
            return Err(format!("there is already an entry called {name:?}"));
        }
        Some(name) => name.clone(),
        None => unique_name(
            apps,
            app_id.as_ref().map_or("Every App", |id| id.text.as_str()),
        ),
    };
    Ok(GestureApp {
        name,
        app_id,
        left: action(config, options.left.as_deref())?,
        right: action(config, options.right.as_deref())?,
        trigger: if options.repeat.is_some() {
            Trigger::Repeat
        } else {
            Trigger::Once
        },
        distance: options.distance.map(distance).transpose()?,
        repeat_distance: distance(options.repeat.unwrap_or(100))?,
        ..GestureApp::default()
    })
}

/// An entry by its name, or else by the number `list` shows.
fn find(apps: &[GestureApp], said: &str) -> Result<usize, String> {
    if let Some(at) = apps.iter().position(|app| app.name == said) {
        return Ok(at);
    }
    said.parse::<usize>()
        .ok()
        .and_then(|number| number.checked_sub(1))
        .filter(|&at| at < apps.len())
        .ok_or_else(|| format!("there is no entry {said:?}"))
}

fn fail(error: impl std::fmt::Display) -> ExitCode {
    eprintln!("halflingctl: {error}");
    ExitCode::FAILURE
}

fn line(number: usize, app: &GestureApp) -> String {
    let state = if app.enabled { "on " } else { "off" };
    let said = shorten(&app.describe().replace('\n', "; "), 160);
    format!("{number}\t{state}\t{}: {said}", shorten(&app.title(), 60))
}

fn list(config: &Config, json: bool) -> ExitCode {
    let gestures = &config.gestures;
    if json {
        return match serde_json::to_string(gestures) {
            Ok(text) => {
                println!("{text}");
                ExitCode::SUCCESS
            }
            Err(error) => fail(error),
        };
    }
    let off = if gestures.enabled {
        ""
    } else {
        " (switched off)"
    };
    println!(
        "{} fingers: columns and workspaces; {} fingers: overview and app{off}",
        gestures.layout.window_fingers(),
        gestures.layout.app_fingers()
    );
    for (at, app) in gestures.apps.iter().enumerate() {
        println!("{}", line(at + 1, app));
    }
    if !halfling_niri::gestures::supported() {
        eprintln!("note: this niri has no gesture patches, so none of this applies");
    }
    ExitCode::SUCCESS
}

/// Writes the list and brings niri's files up to it.
fn save(paths: &Paths, old: &[GestureApp], new: &[GestureApp]) -> ExitCode {
    if let Err(error) = change_gesture_apps(paths, old, new) {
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
            eprintln!("note: niri's config is not halfling's, so this is only saved");
            ExitCode::SUCCESS
        }
        Outcome::RulesRejected { rejected, .. } => {
            for rule in rejected {
                eprintln!("\"{}\" is left out: {}", rule.name, rule.error);
            }
            ExitCode::FAILURE
        }
        Outcome::Failed { error, .. } => fail(format!("saved, but niri's files were not: {error}")),
        Outcome::Kept { errors } => fail(format!("saved, but niri's files were not: {errors}")),
    }
}

pub fn run(command: GesturesCommand, json: bool) -> ExitCode {
    let paths = Paths::from_env();
    let loaded = halfling_config::load(&paths);
    let status = crate::report(&loaded);
    let config = &loaded.config;
    let apps = &config.gestures.apps;
    let mut new = apps.clone();
    match command {
        GesturesCommand::List => {
            list(config, json);
            return status;
        }
        GesturesCommand::Show { entry } => {
            return match find(apps, &entry) {
                Ok(at) => {
                    let mut table = toml::Table::new();
                    match toml::Value::try_from(&apps[at]) {
                        Ok(app) => table.insert("apps".into(), vec![app].into()),
                        Err(error) => return fail(error),
                    };
                    let mut gestures = toml::Table::new();
                    gestures.insert("gestures".into(), table.into());
                    print!("{gestures}");
                    status
                }
                Err(error) => fail(error),
            };
        }
        GesturesCommand::Add(options) => {
            let app = match built(config, &options) {
                Ok(app) => app,
                Err(error) => return fail(error),
            };
            if let Err(error) = halfling_niri::gestures::check_with_niri(&app) {
                return fail(format!("not added: {error}"));
            }
            // At the top, so that it wins over the entries there are.
            new.insert(0, app);
        }
        GesturesCommand::Remove { entry } => match find(apps, &entry) {
            Ok(at) => {
                new.remove(at);
            }
            Err(error) => return fail(error),
        },
        GesturesCommand::Enable { entry } => match find(apps, &entry) {
            Ok(at) => new[at].enabled = true,
            Err(error) => return fail(error),
        },
        GesturesCommand::Disable { entry } => match find(apps, &entry) {
            Ok(at) => new[at].enabled = false,
            Err(error) => return fail(error),
        },
    }
    save(&paths, apps, &new)
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser)]
    struct Line {
        #[command(subcommand)]
        command: GesturesCommand,
    }

    fn parsed(words: &[&str]) -> Option<GesturesCommand> {
        let words = ["gestures"].iter().chain(words);
        Line::try_parse_from(words).ok().map(|line| line.command)
    }

    fn added(words: &[&str]) -> Result<GestureApp, String> {
        let words: Vec<_> = ["add"].iter().chain(words).copied().collect();
        match parsed(&words) {
            Some(GesturesCommand::Add(options)) => built(&Config::default(), &options),
            _ => Err("usage".into()),
        }
    }

    #[test]
    fn every_command_parses() {
        for words in [
            &["list"][..],
            &["show", "1"],
            &["add", "--app-id", "foot", "--left", "forward"],
            &["remove", "Files"],
            &["enable", "2"],
            &["disable", "Web Browsers"],
        ] {
            assert!(parsed(words).is_some(), "{words:?}");
        }
        for words in [
            &["add", "--app-id", "a", "--app-id-regex", "b"][..],
            &["remove"],
        ] {
            assert!(parsed(words).is_none(), "{words:?}");
        }
    }

    #[test]
    fn an_entry_is_built_from_options() {
        let app = added(&["--app-id", "foot", "--left", "ctrl+shift+Tab", "--repeat"]).unwrap();
        assert_eq!(app.name, "foot");
        assert_eq!(app.left, SwipeAction::Keys("Ctrl+Shift+Tab".into()));
        assert_eq!(app.right, SwipeAction::Forward);
        assert_eq!((app.trigger, app.repeat_distance), (Trigger::Repeat, 100));
        let app = added(&["--all-apps", "--right", "none", "--distance", "60"]).unwrap();
        assert_eq!((app.name.as_str(), app.distance), ("Every App", Some(60)));
        assert_eq!(app.trigger, Trigger::Once);

        for (words, why) in [
            (&["--left", "none"][..], "--all-apps"),
            (&["--app-id", "a"], "--left or --right"),
            (&["--app-id", "a", "--left", "Super+T"], "halfling's"),
            (&["--app-id", "a", "--left", "Mod+T"], "niri's own"),
            (
                &["--app-id", "a", "--left", "none", "--distance", "3"],
                "20 to",
            ),
            (
                &["--app-id", "a", "--left", "none", "--name", "Files"],
                "already",
            ),
        ] {
            let error = added(words).unwrap_err();
            assert!(error.contains(why), "{words:?}: {error}");
        }
    }

    #[test]
    fn entries_are_found_by_name_or_number() {
        let apps = Config::default().gestures.apps;
        assert_eq!(find(&apps, "Files"), Ok(1));
        assert_eq!(find(&apps, "1"), Ok(0));
        for none in ["0", "3", "files"] {
            assert!(find(&apps, none).is_err(), "{none}");
        }
    }
}
