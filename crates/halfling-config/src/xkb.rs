//! The names of keyboard layouts, variants, options and models, read from the
//! rules file that comes with xkeyboard-config (`rules/evdev.lst`). The file
//! is data: whatever is in it, this only ever makes a bounded list of names.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// Overrides where the rules file is looked for.
pub const RULES_ENV: &str = "HALFLING_XKB_RULES";

/// Far more than the real file, which is under 100 KiB.
const MAX_BYTES: u64 = 4 << 20;
const MAX_ENTRIES: usize = 20_000;
const MAX_NAME: usize = 64;
const MAX_LABEL: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    pub layout: String,
    pub name: String,
    pub label: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    pub models: Vec<Entry>,
    pub layouts: Vec<Entry>,
    pub variants: Vec<Variant>,
    /// Such as `caps`, under which `caps:escape` belongs.
    pub groups: Vec<Entry>,
    pub options: Vec<Entry>,
}

/// Where the file is: said by the environment, else where the package was
/// built to find it, else the usual place.
pub fn rules_path() -> PathBuf {
    std::env::var_os(RULES_ENV)
        .filter(|path| !path.is_empty())
        .map_or_else(
            || {
                option_env!("HALFLING_XKB_RULES")
                    .unwrap_or("/usr/share/X11/xkb/rules/evdev.lst")
                    .into()
            },
            PathBuf::from,
        )
}

pub fn read(path: &Path) -> io::Result<Rules> {
    let mut bytes = Vec::new();
    File::open(path)?.take(MAX_BYTES).read_to_end(&mut bytes)?;
    Ok(parse(&String::from_utf8_lossy(&bytes)))
}

/// A name ends up in a comma-separated list in niri's config.
fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-:.()+".contains(c))
}

fn label(text: &str) -> String {
    // Some releases of the list carry the XML's escapes, as in `"&lt; &gt;"`.
    text.trim()
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_LABEL)
        .collect()
}

pub fn parse(text: &str) -> Rules {
    let mut rules = Rules::default();
    let mut section = "";
    let mut entries = 0;
    for line in text.lines() {
        if let Some(name) = line.strip_prefix('!') {
            section = name.trim();
            continue;
        }
        let Some((name, rest)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        if !is_name(name) || entries >= MAX_ENTRIES {
            continue;
        }
        let rest = label(rest);
        if rest.is_empty() {
            continue;
        }
        let entry = |label: String| Entry {
            name: name.to_owned(),
            label,
        };
        match section {
            "model" => rules.models.push(entry(rest)),
            "layout" if name != "custom" => rules.layouts.push(entry(rest)),
            "variant" => {
                let Some((layout, text)) = rest.split_once(':') else {
                    continue;
                };
                if !is_name(layout) {
                    continue;
                }
                rules.variants.push(Variant {
                    layout: layout.to_owned(),
                    name: name.to_owned(),
                    label: label(text),
                });
            }
            "option" if name.contains(':') => rules.options.push(entry(rest)),
            "option" => rules.groups.push(entry(rest)),
            _ => continue,
        }
        entries += 1;
    }
    rules
        .layouts
        .sort_by_key(|entry| entry.label.to_lowercase());
    rules
}

impl Rules {
    pub fn layout_label(&self, name: &str) -> Option<&str> {
        self.layouts
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.label.as_str())
    }

    pub fn variants_of<'a>(&'a self, layout: &'a str) -> impl Iterator<Item = &'a Variant> {
        self.variants.iter().filter(move |v| v.layout == layout)
    }

    pub fn options_of<'a>(&'a self, group: &'a str) -> impl Iterator<Item = &'a Entry> {
        self.options.iter().filter(move |option| {
            option
                .name
                .split_once(':')
                .is_some_and(|(own, _)| own == group)
        })
    }
}

/// A layout and its variant, which is empty for the plain one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen {
    pub layout: String,
    pub variant: String,
}

/// The `layout` and `variant` of the config, side by side.
pub fn chosen(layout: &str, variant: &str) -> Vec<Chosen> {
    if layout.trim().is_empty() {
        return Vec::new();
    }
    let mut variants = variant.split(',');
    layout
        .split(',')
        .map(|layout| Chosen {
            layout: layout.trim().to_owned(),
            variant: variants.next().unwrap_or_default().trim().to_owned(),
        })
        .collect()
}

/// And back: `(layout, variant)`.
pub fn joined(chosen: &[Chosen]) -> (String, String) {
    let join = |part: fn(&Chosen) -> &str| chosen.iter().map(part).collect::<Vec<_>>().join(",");
    let variant = join(|c| &c.variant);
    let variant = if variant.chars().all(|c| c == ',') {
        String::new()
    } else {
        variant
    };
    (join(|c| &c.layout), variant)
}

pub fn split_options(options: &str) -> Vec<String> {
    options
        .split(',')
        .map(str::trim)
        .filter(|option| !option.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `options` with `group` saying `choice` alone, or nothing.
pub fn with_choice(options: &str, group: &str, choice: Option<&str>) -> String {
    let prefix = format!("{group}:");
    let mut kept: Vec<String> = split_options(options)
        .into_iter()
        .filter(|option| !option.starts_with(&prefix))
        .collect();
    kept.extend(choice.map(str::to_owned));
    kept.join(",")
}

/// `options` with one of them on or off, the others as they were.
pub fn with_option(options: &str, option: &str, on: bool) -> String {
    let mut kept = split_options(options);
    let had = kept.iter().any(|known| known == option);
    if on && !had {
        kept.push(option.to_owned());
    } else if !on {
        kept.retain(|known| known != option);
    }
    kept.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
! model
  pc105           Generic 105-key PC
! layout
  us              English (US)
  de              German
  custom          A user-defined custom Layout
! variant
  dvorak          us: English (Dvorak)
  nodeadkeys      de: German (no dead keys)
  broken          no colon here
! option
  caps            Caps Lock behavior
  caps:escape     Make Caps Lock an additional Esc
  grp             Switching to another layout
  grp:win_space_toggle Win+Space
";

    #[test]
    fn the_sections_are_read() {
        let rules = parse(SAMPLE);
        assert_eq!(rules.models.len(), 1);
        assert_eq!(rules.layout_label("de"), Some("German"));
        assert_eq!(rules.layouts.len(), 2);
        assert_eq!(rules.variants_of("us").count(), 1);
        assert_eq!(rules.variants.len(), 2);
        assert_eq!(rules.groups.len(), 2);
        assert_eq!(rules.options_of("caps").next().unwrap().name, "caps:escape");
    }

    #[test]
    fn escapes_in_labels_are_undone() {
        let rules = parse("! option\n  lv3:lsgt_switch      The \"&lt; &gt;\" key\n");
        assert_eq!(rules.options[0].label, "The \"< >\" key");
        assert_eq!(label("a &amp;lt; b"), "a &lt; b");
    }

    #[test]
    fn hostile_input_stays_bounded() {
        let long = "x".repeat(10_000);
        let mut text = format!("! layout\n  {long} {long}\n  a,b  Comma\n  \"q\" Quote\n");
        text.push_str(&format!(
            "  ok {long}\n  ok2 \u{1b}[31mred\u{0}\n\n \n!\n!!!\n  z z\n"
        ));
        let rules = parse(&text);
        let names: Vec<_> = rules.layouts.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names.len(), 2);
        assert!(
            rules
                .layouts
                .iter()
                .all(|e| e.label.len() <= MAX_LABEL && !e.label.chars().any(char::is_control))
        );

        let mut huge = String::from("! layout\n");
        for n in 0..100_000 {
            huge.push_str(&format!("  l{n} Layout {n}\n"));
        }
        assert_eq!(parse(&huge).layouts.len(), MAX_ENTRIES);
        assert_eq!(parse(&"\0\u{fffd}".repeat(100_000)), Rules::default());
    }

    #[test]
    fn a_huge_or_missing_file_is_no_trouble() {
        let file = std::env::temp_dir().join(format!("halfling-xkb-{}", std::process::id()));
        std::fs::write(&file, vec![b'a'; 6 << 20]).unwrap();
        assert_eq!(read(&file).unwrap(), Rules::default());
        std::fs::remove_file(&file).unwrap();
        assert!(read(&file).is_err());
    }

    #[test]
    fn layouts_and_variants_stay_side_by_side() {
        let list = chosen("us,de", ",nodeadkeys");
        assert_eq!(list[1].variant, "nodeadkeys");
        assert_eq!(joined(&list), ("us,de".into(), ",nodeadkeys".into()));
        assert_eq!(
            joined(&chosen("us,fr", "")),
            ("us,fr".into(), String::new())
        );
        assert!(chosen("", "x").is_empty());
    }

    #[test]
    fn options_are_changed_one_group_at_a_time() {
        let options = "caps:escape,compose:ralt";
        assert_eq!(
            with_choice(options, "caps", Some("caps:ctrl_modifier")),
            "compose:ralt,caps:ctrl_modifier"
        );
        assert_eq!(with_choice(options, "compose", None), "caps:escape");
        assert_eq!(
            with_option(options, "shift:both_capslock", true),
            format!("{options},shift:both_capslock")
        );
        assert_eq!(with_option(options, "compose:ralt", false), "caps:escape");
    }

    #[test]
    fn an_option_no_row_knows_survives_other_changes() {
        let options = "made:up,caps:escape,foo";
        assert_eq!(
            with_choice(options, "caps", Some("caps:menu")),
            "made:up,foo,caps:menu"
        );
        assert_eq!(
            with_choice(options, "grp", Some("grp:alt_shift_toggle")),
            "made:up,caps:escape,foo,grp:alt_shift_toggle"
        );
        assert_eq!(with_option(options, "caps:escape", false), "made:up,foo");
        assert_eq!(
            with_option(options, "x:y", true),
            "made:up,caps:escape,foo,x:y"
        );
    }
}
