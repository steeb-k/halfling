//! Reading one desktop file, after the Desktop Entry Specification, and
//! deciding whether it is to be shown.

use std::collections::HashMap;
use std::path::Path;

use super::search::SearchText;
use super::{Action, App, DESKTOPS};

const MAIN: &str = "Desktop Entry";
/// The most characters of a text that is shown or searched, and the most
/// keywords and actions. Real ones are far from it.
const TEXT: usize = 500;
const MOST_KEYWORDS: usize = 200;
const MOST_ACTIONS: usize = 50;

/// The groups of a desktop file, with values as written.
struct Groups<'a>(HashMap<&'a str, HashMap<&'a str, &'a str>>);

fn groups(text: &str) -> Groups<'_> {
    let mut groups: HashMap<&str, HashMap<&str, &str>> = HashMap::new();
    let mut current = None;
    for line in text.lines() {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            current = rest.trim_end().strip_suffix(']');
            if let Some(name) = current {
                groups.entry(name).or_default();
            }
        } else if let Some((key, value)) = line.split_once('=')
            && let Some(group) = current.and_then(|name| groups.get_mut(name))
        {
            group.insert(key.trim_end(), value.trim_start());
        }
    }
    Groups(groups)
}

/// The general escapes of string values. Others are left for whoever reads the
/// value next (`Exec` has quoting of its own).
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}

/// A `;` separated value, in which `\;` is a semicolon.
fn list(value: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut item = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            ';' => items.push(std::mem::take(&mut item)),
            '\\' => match chars.next() {
                Some(';') => item.push(';'),
                Some(other) => item.extend(['\\', other]),
                None => item.push('\\'),
            },
            c => item.push(c),
        }
    }
    items.push(item);
    items
        .iter()
        .map(|item| unescape(item))
        .filter(|item| !item.is_empty())
        .collect()
}

/// The locale suffixes to try for a key, the most exact first.
fn locales(locale: Option<&str>) -> Vec<String> {
    let Some(locale) = locale else {
        return Vec::new();
    };
    let (rest, modifier) = match locale.split_once('@') {
        Some((rest, modifier)) => (rest, Some(modifier)),
        None => (locale, None),
    };
    // The encoding does not count.
    let rest = rest.split('.').next().unwrap_or_default();
    let (language, country) = match rest.split_once('_') {
        Some((language, country)) => (language, Some(country)),
        None => (rest, None),
    };
    if language.is_empty() || language == "C" || language == "POSIX" {
        return Vec::new();
    }
    let mut suffixes = Vec::new();
    if let (Some(country), Some(modifier)) = (country, modifier) {
        suffixes.push(format!("{language}_{country}@{modifier}"));
    }
    if let Some(country) = country {
        suffixes.push(format!("{language}_{country}"));
    }
    if let Some(modifier) = modifier {
        suffixes.push(format!("{language}@{modifier}"));
    }
    suffixes.push(language.to_owned());
    suffixes
}

/// A text as it is shown: one line, of a sensible length.
fn line(value: &str) -> String {
    let line: String = value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(TEXT)
        .collect();
    line.trim().to_owned()
}

struct Group<'a, 'b> {
    keys: &'b HashMap<&'a str, &'a str>,
    locales: &'b [String],
}

impl Group<'_, '_> {
    fn raw(&self, key: &str) -> Option<&str> {
        self.keys.get(key).copied()
    }

    fn string(&self, key: &str) -> Option<String> {
        self.raw(key)
            .map(unescape)
            .filter(|value| !value.is_empty())
    }

    fn localized_raw(&self, key: &str) -> Option<&str> {
        self.locales
            .iter()
            .find_map(|locale| self.raw(&format!("{key}[{locale}]")))
            .or_else(|| self.raw(key))
    }

    fn localized(&self, key: &str) -> Option<String> {
        self.localized_raw(key)
            .map(unescape)
            .filter(|value| !value.is_empty())
    }

    /// A text to be shown.
    fn text(&self, key: &str) -> Option<String> {
        self.localized(key)
            .map(|value| line(&value))
            .filter(|value| !value.is_empty())
    }

    fn flag(&self, key: &str) -> bool {
        self.raw(key)
            .is_some_and(|value| value.trim_end() == "true")
    }
}

/// Whether `OnlyShowIn` and `NotShowIn` let an entry be shown: the first of our
/// desktop names that either of them mentions decides.
fn shown_here(only: Option<Vec<String>>, not: Option<Vec<String>>) -> bool {
    let names = |list: &Option<Vec<String>>, name: &str| {
        list.as_ref()
            .is_some_and(|list| list.iter().any(|item| item == name))
    };
    for desktop in DESKTOPS {
        if names(&only, desktop) {
            return true;
        }
        if names(&not, desktop) {
            return false;
        }
    }
    only.is_none()
}

/// The application `text` describes, or `None` if it is not to be shown.
/// `installed` answers for `TryExec`.
pub(super) fn parse(
    id: &str,
    file: &Path,
    text: &str,
    locale: Option<&str>,
    installed: &dyn Fn(&str) -> bool,
) -> Option<App> {
    let groups = groups(text);
    let locales = locales(locale);
    let group = |name: &str| {
        groups.0.get(name).map(|keys| Group {
            keys,
            locales: &locales,
        })
    };
    let main = group(MAIN)?;
    if main.raw("Type").map(str::trim_end) != Some("Application")
        || main.flag("Hidden")
        || main.flag("NoDisplay")
        || !shown_here(
            main.raw("OnlyShowIn").map(list),
            main.raw("NotShowIn").map(list),
        )
        || main
            .string("TryExec")
            .is_some_and(|program| !installed(&program))
    {
        return None;
    }
    let name = main.text("Name")?;
    let exec = main.string("Exec");
    let dbus_activatable = main.flag("DBusActivatable");
    if exec.is_none() && !dbus_activatable {
        return None;
    }
    let actions = main
        .raw("Actions")
        .map(list)
        .unwrap_or_default()
        .into_iter()
        .take(MOST_ACTIONS)
        .filter_map(|id| {
            let action = group(&format!("Desktop Action {id}"))?;
            let name = action.text("Name")?;
            let exec = action.string("Exec");
            (exec.is_some() || dbus_activatable).then(|| Action {
                name,
                icon: action.localized("Icon"),
                exec,
                id,
            })
        })
        .collect();
    let mut app = App {
        id: id.to_owned(),
        file: file.to_owned(),
        generic_name: main.text("GenericName"),
        comment: main.text("Comment"),
        keywords: main
            .localized_raw("Keywords")
            .map(list)
            .unwrap_or_default()
            .iter()
            .take(MOST_KEYWORDS)
            .map(|keyword| line(keyword))
            .collect(),
        icon: main.localized("Icon"),
        directory: main.string("Path"),
        terminal: main.flag("Terminal"),
        categories: main.raw("Categories").map(list).unwrap_or_default(),
        terminal_arg_exec: main.string("X-TerminalArgExec"),
        dbus_activatable,
        actions,
        exec,
        name,
        search: SearchText::default(),
    };
    app.search = SearchText::of(&app);
    Some(app)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str, locale: Option<&str>) -> Option<App> {
        parse("x.desktop", Path::new("/x.desktop"), text, locale, &|p| {
            p == "there"
        })
    }

    fn entry(more: &str) -> Option<App> {
        read(
            &format!("[Desktop Entry]\nType=Application\nName=X\nExec=x\n{more}"),
            None,
        )
    }

    #[test]
    fn the_keys_are_read() {
        let app = read(
            "# comment\n\n[Desktop Entry]\nType = Application\nName=Files\n\
             Name[de]=Dateien\nName[de_AT]=Akten\nGenericName=File Manager\n\
             Comment=Look\\sat\\tfiles\nKeywords=folder;a\\;b;\nIcon=org.x\n\
             Exec=files %U\nPath=/tmp\nTerminal=true\nDBusActivatable=true\n\
             Actions=new;gone;\n\n[Desktop Action new]\nName=New Window\nExec=files --new\n",
            None,
        )
        .unwrap();
        assert_eq!(app.name, "Files");
        assert_eq!(app.comment.as_deref(), Some("Look at files"));
        assert_eq!(app.keywords, ["folder", "a;b"]);
        assert_eq!(app.exec.as_deref(), Some("files %U"));
        assert_eq!(app.directory.as_deref(), Some("/tmp"));
        assert!(app.terminal && app.dbus_activatable);
        assert_eq!(app.actions.len(), 1);
        assert_eq!(app.actions[0].name, "New Window");
    }

    #[test]
    fn the_closest_language_is_taken() {
        let text = "[Desktop Entry]\nType=Application\nExec=x\nName=Files\n\
                    Name[de]=Dateien\nName[de_AT]=Akten\n";
        for (locale, name) in [
            (Some("de_AT.UTF-8"), "Akten"),
            (Some("de_DE@euro"), "Dateien"),
            (Some("fr_FR"), "Files"),
            (Some("C"), "Files"),
            (None, "Files"),
        ] {
            assert_eq!(read(text, locale).unwrap().name, name, "{locale:?}");
        }
    }

    #[test]
    fn what_is_not_to_be_shown_is_not() {
        assert!(entry("").is_some());
        for hidden in [
            "NoDisplay=true",
            "Hidden=true",
            "OnlyShowIn=KDE;",
            "NotShowIn=GNOME;",
            "NotShowIn=halfling;",
            "TryExec=missing",
        ] {
            assert!(entry(hidden).is_none(), "{hidden}");
        }
        for shown in [
            "NoDisplay=false",
            "OnlyShowIn=GNOME;",
            "OnlyShowIn=KDE;halfling;",
            "NotShowIn=KDE;",
            // halfling's own name is asked first.
            "OnlyShowIn=halfling;\nNotShowIn=GNOME;",
            "TryExec=there",
        ] {
            assert!(entry(shown).is_some(), "{shown}");
        }
    }

    #[test]
    fn incomplete_entries_are_left_out() {
        for text in [
            "",
            "not a desktop file",
            "[Desktop Entry]\nType=Link\nName=X\nExec=x",
            "[Desktop Entry]\nType=Application\nExec=x",
            "[Desktop Entry]\nType=Application\nName=X",
            "[Other]\nType=Application\nName=X\nExec=x",
        ] {
            assert!(read(text, None).is_none(), "{text:?}");
        }
        let activatable = "[Desktop Entry]\nType=Application\nName=X\nDBusActivatable=true";
        assert!(read(activatable, None).is_some());
    }

    #[test]
    fn long_and_odd_texts_are_cut_to_a_line() {
        let long = "aB".repeat(100_000);
        let app = read(
            &format!(
                "[Desktop Entry]\nType=Application\nName=Two\\nLines\0 {long}\nExec=x {long}\n\
                 Keywords={}\nActions={}\n[Desktop Action a]\nName=A\nExec=x\n",
                "k;".repeat(50_000),
                "a;".repeat(50_000)
            ),
            None,
        )
        .unwrap();
        assert!(app.name.starts_with("Two Lines  aB"));
        assert_eq!(app.name.chars().count(), TEXT);
        assert_eq!(app.keywords.len(), MOST_KEYWORDS);
        assert_eq!(app.actions.len(), MOST_ACTIONS);
        // Not something with nothing to click on.
        assert!(
            read(
                "[Desktop Entry]\nType=Application\nName=\\s\\n\nExec=x",
                None
            )
            .is_none()
        );
    }
}
