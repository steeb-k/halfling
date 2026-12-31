//! Outputs: niri's account of them as plain data, and how halfling's settings
//! compare with it.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use halfling_config::niri::{Output, Vrr};
use halfling_ipc::display::{Display, DisplayMode, OutputChange};

/// niri rounds a scale to what the protocol can carry, in steps of 1/120.
const SCALE_TOLERANCE: f64 = 0.01;

pub(crate) fn from_niri(outputs: HashMap<String, niri_ipc::Output>) -> Vec<Display> {
    let mut displays: Vec<_> = outputs.into_values().map(display).collect();
    displays.sort_by(|a, b| a.name.cmp(&b.name));
    displays
}

fn display(output: niri_ipc::Output) -> Display {
    let logical = output.logical;
    Display {
        name: output.name,
        make: output.make,
        model: output.model,
        serial: output.serial,
        modes: output
            .modes
            .iter()
            .map(|mode| DisplayMode {
                width: mode.width,
                height: mode.height,
                refresh: mode.refresh_rate,
                preferred: mode.is_preferred,
            })
            .collect(),
        current_mode: output.current_mode,
        enabled: logical.is_some(),
        scale: logical.map(|logical| logical.scale),
        position: logical.map(|logical| (logical.x, logical.y)),
        transform: logical.map(|logical| transform_name(logical.transform).to_owned()),
        logical_size: logical.map(|logical| (logical.width, logical.height)),
        vrr_supported: output.vrr_supported,
        vrr_enabled: output.vrr_enabled,
    }
}

fn transform_name(transform: niri_ipc::Transform) -> &'static str {
    use niri_ipc::Transform as T;
    match transform {
        T::Normal => "normal",
        T::_90 => "90",
        T::_180 => "180",
        T::_270 => "270",
        T::Flipped => "flipped",
        T::Flipped90 => "flipped-90",
        T::Flipped180 => "flipped-180",
        T::Flipped270 => "flipped-270",
    }
}

/// Whether `name`, as written in a config, means this output. niri takes the
/// connector or `Make Model Serial`, in any case.
fn names(name: &str, display: &Display) -> bool {
    let serial = display.serial.as_deref().unwrap_or("Unknown");
    name.eq_ignore_ascii_case(&display.name)
        || name.eq_ignore_ascii_case(&format!("{} {} {serial}", display.make, display.model))
}

/// The key under `[niri.outputs]` that configures this output: the first one
/// naming it, which is the block niri uses, or else the connector.
pub fn config_key<'a>(outputs: &'a BTreeMap<String, Output>, display: &'a Display) -> &'a str {
    outputs
        .keys()
        .find(|name| names(name, display))
        .map_or(&display.name, String::as_str)
}

/// What niri shows that is not what `configured` asks for, by the name of the
/// setting. Values that are not set are left to niri, so never differ.
pub fn differences(configured: &Output, display: &Display) -> Vec<&'static str> {
    let mut differ = Vec::new();
    if configured.off == display.enabled {
        differ.push("enabled");
    }
    if configured.off || !display.enabled {
        return differ;
    }
    if let Some(scale) = configured.scale
        && display
            .scale
            .is_none_or(|shown| (shown - scale).abs() > SCALE_TOLERANCE)
    {
        differ.push("scale");
    }
    if let Some(mode) = &configured.mode
        && display
            .mode()
            .is_none_or(|shown| !mode_matches(mode, shown))
    {
        differ.push("mode");
    }
    if let Some(at) = configured.position
        && display.position != Some((at.x, at.y))
    {
        differ.push("position");
    }
    if let Some(transform) = configured.transform
        && display.transform.as_deref() != Some(transform.as_str())
    {
        differ.push("transform");
    }
    // On demand, it is on only while a window asks for it.
    let vrr = match configured.variable_refresh_rate {
        Some(Vrr::On) => Some(true),
        Some(Vrr::Off) => Some(false),
        Some(Vrr::OnDemand) | None => None,
    };
    if display.vrr_supported && vrr.is_some_and(|vrr| vrr != display.vrr_enabled) {
        differ.push("variable refresh rate");
    }
    differ
}

/// `"WxH"` or `"WxH@R"` with three decimals, as niri matches it.
fn mode_matches(configured: &str, shown: DisplayMode) -> bool {
    match configured.split_once('@') {
        Some(_) => configured == shown.to_config(),
        None => configured == format!("{}x{}", shown.width, shown.height),
    }
}

/// What became of a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// niri shows all of it.
    Applied,
    /// It shows some of it; these outputs are not as asked.
    Partial(Vec<String>),
    /// Nothing that was to change did.
    NotApplied,
}

/// Compares what niri showed `before` a change and shows `after` it with what
/// was asked for.
pub fn check_change(before: &[Display], after: &[Display], changes: &[OutputChange]) -> Verdict {
    let mut missed = Vec::new();
    let mut took = false;
    for change in changes {
        let find = |displays: &[Display]| {
            displays
                .iter()
                .find(|display| display.name == change.output)
                .cloned()
        };
        // Gone altogether: unplugged, and nothing to say about it.
        let Some(now) = find(after) else {
            missed.push(change.output.clone());
            continue;
        };
        let then = find(before).unwrap_or_default();
        let fields = fields(change, &then, &now);
        if fields.iter().any(|field| !field.as_asked) {
            missed.push(change.output.clone());
        }
        took |= fields.iter().any(|field| field.changed);
    }
    match (missed.is_empty(), took) {
        (true, _) => Verdict::Applied,
        (false, true) => Verdict::Partial(missed),
        (false, false) => Verdict::NotApplied,
    }
}

struct Field {
    as_asked: bool,
    changed: bool,
}

fn fields(change: &OutputChange, then: &Display, now: &Display) -> Vec<Field> {
    let mut fields = Vec::new();
    let mut add = |as_asked: bool, changed: bool| fields.push(Field { as_asked, changed });
    if let Some(enabled) = change.enabled {
        add(now.enabled == enabled, then.enabled != now.enabled);
        // An output that is off has nothing else to compare.
        if !enabled {
            return fields;
        }
    }
    if let Some(mode) = change.mode {
        let same = |a: DisplayMode, b: DisplayMode| {
            (a.width, a.height, a.refresh) == (b.width, b.height, b.refresh)
        };
        add(
            now.mode().is_some_and(|shown| same(shown, mode)),
            then.mode() != now.mode(),
        );
    }
    if let Some(scale) = change.scale {
        add(
            now.scale
                .is_some_and(|shown| (shown - scale).abs() <= SCALE_TOLERANCE),
            then.scale != now.scale,
        );
    }
    if let Some(transform) = &change.transform {
        add(
            now.transform.as_ref() == Some(transform),
            then.transform != now.transform,
        );
    }
    if let Some(position) = change.position {
        add(
            now.position == Some(position),
            then.position != now.position,
        );
    }
    if let Some(vrr) = change.variable_refresh_rate {
        add(now.vrr_enabled == vrr, then.vrr_enabled != now.vrr_enabled);
    }
    fields
}

/// How deep `include`s are followed.
pub(crate) const INCLUDE_DEPTH: u32 = 8;

/// The outputs that `file` (niri's `user.kdl`) and what it includes have an
/// `output` block for. niri uses a block there over halfling's. A file that
/// cannot be read or parsed names none; niri rejects it then, and halfling
/// leaves it out.
pub fn user_output_names(file: &Path) -> Vec<String> {
    let mut names = Vec::new();
    collect_outputs(file, INCLUDE_DEPTH, &mut names);
    names
}

fn collect_outputs(file: &Path, depth: u32, names: &mut Vec<String>) {
    let Ok(text) = fs::read_to_string(file) else {
        return;
    };
    let Ok(document) = knuffel::parse_ast::<knuffel::span::Span>("user.kdl", &text) else {
        return;
    };
    for node in &document.nodes {
        let argument = node
            .arguments
            .first()
            .and_then(|value| match &*value.literal {
                knuffel::ast::Literal::String(text) => Some(text.to_string()),
                _ => None,
            });
        match (&**node.node_name, argument) {
            ("output", Some(name)) => names.push(name),
            ("include", Some(path)) if depth > 0 => {
                collect_outputs(&included(file, &path), depth - 1, names);
            }
            _ => {}
        }
    }
}

/// As niri resolves it: `~` is the home directory, and a relative path is
/// beside the including file.
pub(crate) fn included(from: &Path, path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    from.parent().unwrap_or(Path::new("/")).join(path)
}

/// The `screenshot-path` that the user's own file sets, in it or in what it
/// includes, `None` inside for `null`. The last one counts, as to niri.
pub(crate) fn user_screenshot_path_in(file: &Path, depth: u32) -> Option<Option<String>> {
    let text = fs::read_to_string(file).ok()?;
    let document = knuffel::parse_ast::<knuffel::span::Span>("user.kdl", &text).ok()?;
    let mut found = None;
    for node in &document.nodes {
        let literal = node.arguments.first().map(|value| &*value.literal);
        let text = match literal {
            Some(knuffel::ast::Literal::String(text)) => Some(text.to_string()),
            _ => None,
        };
        match (&**node.node_name, text) {
            ("screenshot-path", text) if literal.is_some() => found = Some(text),
            ("include", Some(path)) if depth > 0 => {
                if let Some(inner) = user_screenshot_path_in(&included(file, &path), depth - 1) {
                    found = Some(inner);
                }
            }
            _ => {}
        }
    }
    found
}

/// Whether `user_output_names` covers this output.
pub fn named(list: &[String], display: &Display) -> bool {
    list.iter().any(|name| names(name, display))
}

#[cfg(test)]
pub(crate) mod tests {
    use halfling_config::niri::{Point, Transform};
    use niri_ipc::{LogicalOutput, Mode};

    use super::*;

    fn niri_output(name: &str, on: bool) -> niri_ipc::Output {
        let mode = |width, height, refresh_rate, is_preferred| Mode {
            width,
            height,
            refresh_rate,
            is_preferred,
        };
        niri_ipc::Output {
            name: name.into(),
            make: "Red Hat".into(),
            model: "Monitor".into(),
            serial: None,
            physical_size: None,
            modes: vec![mode(1920, 1200, 59950, true), mode(1280, 800, 74004, false)],
            current_mode: on.then_some(0),
            is_custom_mode: false,
            vrr_supported: false,
            vrr_enabled: false,
            logical: on.then_some(LogicalOutput {
                x: 0,
                y: 0,
                width: 960,
                height: 600,
                scale: 2.0,
                transform: niri_ipc::Transform::Normal,
            }),
            max_bpc: None,
        }
    }

    fn shown(name: &str) -> Display {
        display(niri_output(name, true))
    }

    #[test]
    fn niri_outputs_become_plain_data() {
        let outputs = HashMap::from([
            ("b".to_owned(), niri_output("b", false)),
            ("a".to_owned(), niri_output("a", true)),
        ]);
        let displays = from_niri(outputs);
        assert_eq!(displays.len(), 2);
        let on = &displays[0];
        assert_eq!(on.name, "a");
        assert!(on.enabled);
        assert_eq!(on.scale, Some(2.0));
        assert_eq!(on.transform.as_deref(), Some("normal"));
        assert_eq!(on.position, Some((0, 0)));
        assert_eq!(on.logical_size, Some((960, 600)));
        assert_eq!(
            on.mode().map(|mode| mode.to_config()).unwrap(),
            "1920x1200@59.950"
        );
        let off = &displays[1];
        assert!(!off.enabled);
        assert_eq!((off.scale, off.mode(), off.position), (None, None, None));
        assert_eq!(off.modes.len(), 2);
    }

    #[test]
    fn every_transform_has_niris_name() {
        for transform in [
            niri_ipc::Transform::Normal,
            niri_ipc::Transform::_90,
            niri_ipc::Transform::_180,
            niri_ipc::Transform::_270,
            niri_ipc::Transform::Flipped,
            niri_ipc::Transform::Flipped90,
            niri_ipc::Transform::Flipped180,
            niri_ipc::Transform::Flipped270,
        ] {
            let name = transform_name(transform);
            let json = serde_json::to_string(name).unwrap();
            // The config accepts each.
            let parsed: Transform = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed.as_str(), name);
        }
    }

    #[test]
    fn the_config_key_is_the_block_niri_would_use() {
        let output = Output::default();
        let outputs = |names: &[&str]| -> BTreeMap<String, Output> {
            names
                .iter()
                .map(|name| ((*name).to_owned(), output.clone()))
                .collect()
        };
        let display = shown("Virtual-1");
        assert_eq!(config_key(&outputs(&[]), &display), "Virtual-1");
        assert_eq!(config_key(&outputs(&["DP-1"]), &display), "Virtual-1");
        assert_eq!(config_key(&outputs(&["virtual-1"]), &display), "virtual-1");
        let both = outputs(&["Virtual-1", "Red Hat Monitor Unknown"]);
        assert_eq!(config_key(&both, &display), "Red Hat Monitor Unknown");
    }

    #[test]
    fn differences_name_only_what_is_set() {
        let display = shown("a");
        assert!(differences(&Output::default(), &display).is_empty());
        let same = Output {
            scale: Some(2.0),
            mode: Some("1920x1200@59.950".into()),
            position: Some(Point { x: 0, y: 0 }),
            transform: Some(Transform::Normal),
            variable_refresh_rate: Some(Vrr::On),
            ..Output::default()
        };
        // Variable refresh is not supported here, so it cannot differ.
        assert!(differences(&same, &display).is_empty());
        let other = Output {
            scale: Some(1.25),
            mode: Some("1280x800".into()),
            position: Some(Point { x: 5, y: 0 }),
            transform: Some(Transform::Rotate90),
            ..Output::default()
        };
        assert_eq!(
            differences(&other, &display),
            ["scale", "mode", "position", "transform"]
        );
        let off = Output {
            off: true,
            ..Output::default()
        };
        assert_eq!(differences(&off, &display), ["enabled"]);
    }

    #[test]
    fn a_change_is_judged_by_what_niri_then_shows() {
        let before = vec![shown("a"), shown("b")];
        let mut change = OutputChange::new("a");
        change.scale = Some(1.5);
        change.mode = Some(before[0].modes[1]);
        let changes = [change.clone()];

        assert_eq!(
            check_change(&before, &before, &changes),
            Verdict::NotApplied
        );
        let mut after = before.clone();
        after[0].scale = Some(1.5);
        assert_eq!(
            check_change(&before, &after, &changes),
            Verdict::Partial(vec!["a".into()])
        );
        after[0].current_mode = Some(1);
        assert_eq!(check_change(&before, &after, &changes), Verdict::Applied);

        // niri's rounding of a scale is not a refusal.
        change.scale = Some(1.333);
        change.mode = None;
        after[0].scale = Some(160.0 / 120.0);
        assert_eq!(check_change(&before, &after, &[change]), Verdict::Applied);

        let mut off = OutputChange::new("b");
        off.enabled = Some(false);
        after[1] = display(niri_output("b", false));
        assert_eq!(
            check_change(&before, &after, &[off.clone()]),
            Verdict::Applied
        );
        assert_eq!(check_change(&before, &[], &[off]), Verdict::NotApplied);
    }

    #[test]
    fn user_blocks_are_found_through_includes() {
        let dir = std::env::temp_dir().join(format!("halfling-outputs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let user = dir.join("user.kdl");
        assert!(user_output_names(&user).is_empty());
        fs::write(
            &user,
            "// output \"commented\"\noutput \"Virtual-1\" { scale 1.25; }\ninclude \"more.kdl\"\n",
        )
        .unwrap();
        fs::write(
            dir.join("more.kdl"),
            "/-output \"no\"\noutput \"DP-1\"\ninclude \"user.kdl\"\n",
        )
        .unwrap();
        let names = user_output_names(&user);
        assert!(
            names
                .iter()
                .all(|name| name == "Virtual-1" || name == "DP-1"),
            "{names:?}"
        );
        assert!(named(&names, &shown("virtual-1")));
        assert!(named(&names, &shown("DP-1")));
        assert!(!named(&names, &shown("HDMI-A-1")));
        fs::write(&user, "output {").unwrap();
        assert!(user_output_names(&user).is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
