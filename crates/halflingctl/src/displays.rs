//! `halflingctl displays`: what niri reports about the outputs.

use std::process::ExitCode;

use halfling_ipc::display::Display;
use halfling_niri::Niri;

pub fn run(json: bool) -> ExitCode {
    let displays = match Niri::from_env().displays() {
        Ok(displays) => displays,
        Err(error) => {
            eprintln!("halflingctl: cannot ask niri: {error}");
            return ExitCode::from(crate::UNAVAILABLE);
        }
    };
    if json {
        match serde_json::to_string(&displays) {
            Ok(text) => println!("{text}"),
            Err(error) => {
                eprintln!("halflingctl: {error}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        print!("{}", describe(&displays));
    }
    ExitCode::SUCCESS
}

fn describe(displays: &[Display]) -> String {
    let mut text = String::new();
    for display in displays {
        text += &format!("{} ({} {})\n", display.name, display.make, display.model);
        if !display.enabled {
            text += "  off\n";
        }
        if let Some(mode) = display.mode() {
            text += &format!("  mode:        {}\n", mode.to_config());
        }
        if let Some(scale) = display.scale {
            text += &format!("  scale:       {scale}\n");
        }
        if let Some(transform) = &display.transform {
            text += &format!("  orientation: {transform}\n");
        }
        if let Some((x, y)) = display.position {
            text += &format!("  position:    {x}, {y}\n");
        }
        if display.vrr_supported {
            let state = if display.vrr_enabled { "on" } else { "off" };
            text += &format!("  variable refresh rate: {state}\n");
        }
        text += "  modes:\n";
        for mode in &display.modes {
            let preferred = if mode.preferred { " (preferred)" } else { "" };
            text += &format!("    {}{preferred}\n", mode.to_config());
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use halfling_ipc::display::DisplayMode;

    use super::*;

    #[test]
    fn displays_are_described() {
        let mode = DisplayMode {
            width: 1920,
            height: 1200,
            refresh: 60000,
            preferred: true,
        };
        let display = Display {
            name: "eDP-1".into(),
            make: "A".into(),
            model: "B".into(),
            modes: vec![mode],
            current_mode: Some(0),
            enabled: true,
            scale: Some(1.25),
            ..Display::default()
        };
        let off = Display {
            name: "DP-1".into(),
            ..Display::default()
        };
        let text = describe(&[display, off]);
        assert!(
            text.starts_with("eDP-1 (A B)\n  mode:        1920x1200@60.000\n"),
            "{text}"
        );
        assert!(text.contains("  scale:       1.25\n"), "{text}");
        assert!(
            text.contains("    1920x1200@60.000 (preferred)\n"),
            "{text}"
        );
        assert!(text.contains("DP-1 ( )\n  off\n"), "{text}");
    }
}
