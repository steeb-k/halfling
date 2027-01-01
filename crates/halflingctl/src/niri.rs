//! `halflingctl niri`: what the shell does to niri's files, by hand.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use halfling_config::{Loaded, Paths};
use halfling_niri::{
    ENTRY, Entry, Niri, Outcome, Report, Request, USER, Validation, apply, entry_owner, generate,
    last_record, user_skipped, validate_with_niri,
};

#[derive(Subcommand)]
pub enum NiriCommand {
    /// Write niri's config from halfling's.
    Generate {
        /// Say what would change and write nothing.
        #[arg(long)]
        dry_run: bool,
        /// Write into DIR as if it were niri's config directory, even if
        /// niri.manage is false.
        #[arg(long, value_name = "DIR")]
        out: Option<PathBuf>,
    },
    /// Show who manages niri's config and how the last generation went.
    Status,
    /// Move a config.kdl that halfling did not write aside, and take over.
    Adopt,
    /// Forget the sizes and positions that windows were given.
    ForgetSizes,
}

pub fn run(command: NiriCommand) -> ExitCode {
    let paths = Paths::from_env();
    let loaded = halfling_config::load(&paths);
    // Printed, but what it means for the files is the generator's business.
    let _ = crate::report(&loaded);
    match command {
        NiriCommand::Generate { dry_run, out } => {
            let request = Request {
                dry_run,
                ignore_manage: out.is_some(),
                ..Request::default()
            };
            let report = match &out {
                Some(dir) => {
                    let request = Request {
                        swipes: halfling_niri::gestures::supported(),
                        swipe_lock: halfling_niri::gestures::lock_supported(),
                        swipe_lock_only: halfling_niri::gestures::lock_only_supported(),
                        maximize_request: halfling_niri::maximize::supported(),
                        window_memory: halfling_niri::memory::supported(),
                        ..request
                    };
                    generate(
                        &loaded,
                        dir,
                        request,
                        &halfling_niri::computer_keyboard,
                        &validate_with_niri,
                    )
                }
                None => apply(&loaded, &paths, "halflingctl", request),
            };
            describe(&report, dry_run)
        }
        NiriCommand::Status => status(&paths, &loaded),
        NiriCommand::Adopt => adopt(&paths, &loaded),
        NiriCommand::ForgetSizes => forget_sizes(),
    }
}

fn forget_sizes() -> ExitCode {
    match Niri::from_env().forget_window_sizes() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("halflingctl: {error}");
            ExitCode::FAILURE
        }
    }
}

fn describe(report: &Report, dry_run: bool) -> ExitCode {
    let wrote = if dry_run { "would write" } else { "wrote" };
    let files = |changed: &[String]| {
        if changed.is_empty() {
            println!("niri's config is up to date");
        } else {
            println!("{wrote}: {}", changed.join(", "));
        }
    };
    match &report.outcome {
        Outcome::Installed { changed, validated } => {
            files(changed);
            if !validated {
                eprintln!("warning: niri is not on PATH, so the files were not checked");
            }
        }
        Outcome::UserError { changed, error } => {
            files(changed);
            eprintln!(
                "error: user.kdl has an error, so it is left out until it is fixed; \
                 halfling's own settings apply:\n{error}"
            );
        }
        Outcome::Failed { error, fallback } => {
            let kept = if *fallback {
                "the built-in defaults were installed instead"
            } else {
                "nothing was installed"
            };
            eprintln!("error: {kept}:\n{error}");
        }
        Outcome::RulesRejected {
            changed,
            rejected,
            user_error,
        } => {
            files(changed);
            for rule in rejected {
                eprintln!(
                    "error: the window rule \"{}\" is left out: {}",
                    rule.name, rule.error
                );
            }
            if let Some(error) = user_error {
                eprintln!("error: user.kdl has an error, so it is left out:\n{error}");
            }
        }
        Outcome::Unmanaged => eprintln!(
            "unmanaged: config.kdl is not halfling's and was left alone; \
             `halflingctl niri adopt` takes it over"
        ),
        Outcome::Disabled => println!("disabled: niri.manage is false, nothing was written"),
        Outcome::Kept { errors } => eprintln!(
            "error: niri's files are unchanged while a config file is rejected:\n{errors}"
        ),
    }
    if report.outcome.is_success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn status(paths: &Paths, loaded: &Loaded) -> ExitCode {
    let Some(dir) = &paths.niri else {
        eprintln!("halflingctl: neither XDG_CONFIG_HOME nor HOME is set");
        return ExitCode::FAILURE;
    };
    let owner = entry_owner(dir);
    let state = if !loaded.config.niri.manage {
        "disabled"
    } else if owner == Entry::Foreign {
        "unmanaged"
    } else {
        "managed"
    };
    let describe = |path: &Path| {
        if path.symlink_metadata().is_ok() {
            path.display().to_string()
        } else {
            format!("{} (missing)", path.display())
        }
    };
    println!("state:     {state}");
    println!("config:    {}", describe(&dir.join(ENTRY)));
    println!("generated: {}", describe(&dir.join("halfling")));
    println!("user:      {}", describe(&dir.join(USER)));

    match paths.state.as_deref().and_then(last_record) {
        None => println!("last:      nothing has been generated"),
        Some(record) => {
            let (summary, error) = summary(&record.outcome);
            println!("last:      {summary} ({}, {})", record.source, record.time);
            if let Some(error) = error {
                println!("{}", indent(error));
            }
        }
    }
    // The record is from then; user.kdl may have changed since.
    if state == "managed" && owner == Entry::Ours {
        match validate_with_niri(&dir.join(ENTRY)) {
            Validation::Valid if user_skipped(dir) => println!(
                "now:       niri accepts the config, which leaves out user.kdl because of an \
                 error\n           (once fixed, the running shell or `halflingctl niri generate` \
                 includes it again)"
            ),
            Validation::Valid => println!("now:       niri accepts the config"),
            Validation::Invalid(error) => {
                println!("now:       niri rejects the config\n{}", indent(&error));
            }
            Validation::Unavailable => println!("now:       niri is not on PATH to check it"),
            Validation::TimedOut => println!("now:       niri validate did not finish in time"),
        }
    }
    ExitCode::SUCCESS
}

/// One line, and the error if there was one.
fn summary(outcome: &Outcome) -> (String, Option<&str>) {
    match outcome {
        Outcome::Installed { changed, .. } if changed.is_empty() => ("up to date".into(), None),
        Outcome::Installed { changed, .. } => (format!("wrote {}", changed.join(", ")), None),
        Outcome::UserError { error, .. } => (
            "installed without user.kdl, which has an error".into(),
            Some(error),
        ),
        Outcome::Failed {
            error,
            fallback: false,
        } => ("failed, nothing installed".into(), Some(error)),
        Outcome::Failed { error, .. } => {
            ("failed, built-in defaults installed".into(), Some(error))
        }
        Outcome::Unmanaged => ("unmanaged, nothing written".into(), None),
        Outcome::Disabled => ("disabled, nothing written".into(), None),
        Outcome::Kept { errors } => ("config rejected, files kept".into(), Some(errors)),
        Outcome::RulesRejected { rejected, .. } => (
            format!(
                "installed without {} window rule(s) or swipe entries niri rejects",
                rejected.len()
            ),
            rejected.first().map(|rule| rule.error.as_str()),
        ),
    }
}

fn indent(text: &str) -> String {
    let lines: Vec<_> = text.lines().map(|line| format!("    {line}")).collect();
    lines.join("\n")
}

fn adopt(paths: &Paths, loaded: &Loaded) -> ExitCode {
    let Some(dir) = &paths.niri else {
        eprintln!("halflingctl: neither XDG_CONFIG_HOME nor HOME is set");
        return ExitCode::FAILURE;
    };
    if !loaded.config.niri.manage {
        eprintln!("halflingctl: niri.manage is false, so there is nothing to take over");
        return ExitCode::FAILURE;
    }
    if entry_owner(dir) != Entry::Foreign {
        println!("nothing to adopt: there is no foreign config.kdl");
        return ExitCode::SUCCESS;
    }
    let request = Request {
        adopt: true,
        ..Request::default()
    };
    let report = apply(loaded, paths, "halflingctl", request);
    if let Some(backup) = &report.backup {
        println!("the old config.kdl is now {}", backup.display());
    }
    describe(&report, false)
}
