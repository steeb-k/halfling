//! What the user's own niri file sets, so that the settings application can
//! say which of its rows lose to it; and asking niri about settings before
//! they are saved.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use halfling_config::niri::Niri;
use knuffel::ast::{Document, Literal, SpannedNode};
use knuffel::span::Span;

use crate::displays::{INCLUDE_DEPTH, included};
use crate::install::{Validation, validate_with_niri};

/// Nodes are remembered this deep: `layout/focus-ring/width`.
const DEPTH: usize = 3;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UserKdl {
    /// Path to what the last node there says.
    nodes: BTreeMap<String, String>,
    /// Key combination, as written, to what it runs.
    pub binds: BTreeMap<String, String>,
}

impl UserKdl {
    /// Reads `user.kdl` in niri's directory `dir`, and what it includes. A
    /// file niri would not take says nothing: halfling leaves it out.
    pub fn read(dir: &Path) -> Self {
        let mut found = Self::default();
        found.file(&dir.join(crate::USER), INCLUDE_DEPTH);
        found
    }

    /// What it says at `path`, such as `["layout", "gaps"]`, if anything.
    pub fn says(&self, path: &[&str]) -> Option<&str> {
        self.nodes.get(&path.join("/")).map(String::as_str)
    }

    fn file(&mut self, file: &Path, depth: u32) {
        let Ok(text) = fs::read_to_string(file) else {
            return;
        };
        let Ok(document) = knuffel::parse_ast::<Span>("user.kdl", &text) else {
            return;
        };
        self.document(&document, file, &text, depth);
    }

    fn document(&mut self, document: &Document<Span>, file: &Path, text: &str, depth: u32) {
        for node in &document.nodes {
            let name = &**node.node_name;
            if name == "include" {
                if depth > 0
                    && let Some(value) = node.arguments.first()
                    && let Literal::String(path) = &*value.literal
                {
                    self.file(&included(file, path), depth - 1);
                }
                continue;
            }
            if name == "binds" {
                for bind in node.children() {
                    let what: Vec<_> = bind.children().map(|a| line(a, text)).collect();
                    self.binds
                        .insert(bind.node_name.to_string(), what.join("; "));
                }
                continue;
            }
            self.node(node, name.to_owned(), 1, text);
        }
    }

    fn node(&mut self, node: &SpannedNode<Span>, path: String, depth: usize, text: &str) {
        self.nodes.insert(path.clone(), line(node, text));
        if depth < DEPTH {
            for child in node.children() {
                let path = format!("{path}/{}", &**child.node_name);
                self.node(child, path, depth + 1, text);
            }
        }
    }
}

/// A node on one line, its children in braces.
fn line(node: &SpannedNode<Span>, text: &str) -> String {
    let written = |value: &knuffel::ast::Value<Span>| match &*value.literal {
        Literal::String(string) => format!("\"{string}\""),
        Literal::Bool(on) => on.to_string(),
        _ => {
            let span = value.literal.span();
            text.get(span.0..span.1).unwrap_or("?").to_owned()
        }
    };
    let mut out = node.node_name.to_string();
    for argument in &node.arguments {
        out.push(' ');
        out.push_str(&written(argument));
    }
    for (name, value) in &node.properties {
        out.push_str(&format!(" {}={}", &***name, written(value)));
    }
    let children: Vec<_> = node.children().map(|child| line(child, text)).collect();
    if !children.is_empty() {
        out.push_str(&format!(" {{ {} }}", children.join("; ")));
    }
    out.chars().take(200).collect()
}

/// A directory that goes away with its contents.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> std::io::Result<Self> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("halfling-check-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path)?;
        fs::create_dir(path.join("halfling"))?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Why niri would not take the files made of `niri`, asked before the config
/// is saved. `Ok` where there is no niri to ask: generation asks again. The
/// window rules and `user.kdl` are left out, which have checks of their own.
pub fn check_config(niri: &Niri, validate: &dyn Fn(&Path) -> Validation) -> Result<(), String> {
    let mut niri = niri.clone();
    niri.window_rules.clear();
    let files = crate::render(&niri, None, false).map_err(|error| error.0)?;
    let scratch = Scratch::new().map_err(unchecked)?;
    for (name, text) in &files {
        let text = if *name == crate::ENTRY {
            crate::render::entry(None)
        } else {
            text.clone()
        };
        fs::write(scratch.0.join(name), text).map_err(unchecked)?;
    }
    match validate(&scratch.0.join(crate::ENTRY)) {
        Validation::Invalid(error) => {
            Err(format!("niri refuses it: {}", crate::rules::plain(&error)))
        }
        _ => Ok(()),
    }
}

/// Without room for a copy nothing can be said of the change, and it waits.
fn unchecked(error: std::io::Error) -> String {
    format!(
        "it could not be checked with niri: {}: {error}",
        std::env::temp_dir().display()
    )
}

/// [`check_config`] with the niri on `PATH`.
pub fn check_config_with_niri(niri: &Niri) -> Result<(), String> {
    check_config(niri, &validate_with_niri)
}

#[cfg(test)]
mod tests {
    use halfling_config::niri::Bind;
    use halfling_config::shortcuts;

    use super::*;

    #[test]
    fn what_user_kdl_sets_is_found_through_includes() {
        let scratch = Scratch::new().unwrap();
        let dir = &scratch.0;
        assert_eq!(UserKdl::read(dir), UserKdl::default());
        let text = r#"
            input {
                keyboard {
                    xkb {
                        layout "de"
                    }
                    repeat-rate 40
                }
                mouse {
                    accel-speed 0.5
                }
            }
            layout {
                gaps 9
                focus-ring {
                    width 2
                }
            }
            binds {
                Mod+T repeat=false { spawn "foot" "-e"; }
            }
            include "more.kdl"
        "#;
        fs::write(dir.join("user.kdl"), text).unwrap();
        fs::write(dir.join("more.kdl"), "animations { off; }\nprefer-no-csd\n").unwrap();
        let user = UserKdl::read(dir);
        assert_eq!(user.says(&["layout", "gaps"]), Some("gaps 9"));
        assert!(
            user.says(&["input", "keyboard", "xkb"])
                .unwrap()
                .contains("de")
        );
        assert!(user.says(&["input", "mouse"]).is_some());
        assert!(user.says(&["layout", "focus-ring", "width"]).is_some());
        assert!(user.says(&["animations", "off"]).is_some());
        assert!(user.says(&["prefer-no-csd"]).is_some());
        assert_eq!(user.says(&["layout", "border"]), None);
        assert_eq!(user.binds["Mod+T"], "spawn \"foot\" \"-e\"");

        fs::write(dir.join("user.kdl"), "layout {").unwrap();
        assert_eq!(UserKdl::read(dir), UserKdl::default());
    }

    #[test]
    fn niri_judges_shortcuts_before_they_are_saved() {
        if !crate::gestures::patched_niri_on_path() {
            eprintln!("skipped: no patched niri on PATH");
            return;
        }
        let mut niri = Niri::default();
        assert_eq!(check_config_with_niri(&niri), Ok(()));
        niri.binds = shortcuts::added(
            &niri.binds,
            "Mod+Alt+M",
            shortcuts::command_bind("A \"b\"\n{", "sh -c 'echo \"x\"' \\ {}", true).unwrap(),
        );
        niri.binds = shortcuts::added(
            &niri.binds,
            "Mod+Alt+N",
            shortcuts::command_bind("N", "a \"$(id) \n\\\\ '\" '\"#' '' /-", false).unwrap(),
        );
        assert_eq!(check_config_with_niri(&niri), Ok(()));
        niri.binds.insert(
            "Mod+NoSuchKeyAtAll".into(),
            Bind {
                action: "close-window".into(),
                ..Bind::default()
            },
        );
        assert!(check_config_with_niri(&niri).is_err());
        niri.binds.remove("Mod+NoSuchKeyAtAll");
        niri.layout.focused_color = "no such color".into();
        assert!(check_config_with_niri(&niri).is_err());
        assert_eq!(check_config(&niri, &|_| Validation::Unavailable), Ok(()));
    }
}
