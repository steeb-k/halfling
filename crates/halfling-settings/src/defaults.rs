//! Default applications: which roles there are and what to offer for each.
//!
//! Plain data only. The page asks GIO for the applications and turns them
//! into [`App`]s, so the decisions here are tested without it.

/// One line of the page: a kind of thing to open and the types it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Role {
    pub name: &'static str,
    /// The first is the primary type: the applications offered are the ones
    /// that handle it.
    pub types: &'static [&'static str],
}

impl Role {
    pub fn primary(&self) -> &'static str {
        self.types[0]
    }
}

pub const ROLES: &[Role] = &[
    Role {
        name: "Web",
        types: &[
            "x-scheme-handler/http",
            "x-scheme-handler/https",
            "text/html",
            "application/xhtml+xml",
        ],
    },
    Role {
        name: "Mail",
        types: &["x-scheme-handler/mailto"],
    },
    Role {
        name: "Calendar",
        types: &["text/calendar"],
    },
    Role {
        name: "Files",
        types: &["inode/directory"],
    },
    Role {
        name: "Text",
        types: &["text/plain"],
    },
    Role {
        name: "Photos",
        types: &[
            "image/jpeg",
            "image/png",
            "image/gif",
            "image/webp",
            "image/bmp",
            "image/tiff",
            "image/svg+xml",
            "image/avif",
            "image/heic",
            "image/jxl",
        ],
    },
    Role {
        name: "Music",
        types: &[
            "audio/mpeg",
            "audio/flac",
            "audio/ogg",
            "audio/x-vorbis+ogg",
            "audio/opus",
            "audio/mp4",
            "audio/x-wav",
            "audio/aac",
        ],
    },
    Role {
        name: "Video",
        types: &[
            "video/mp4",
            "video/x-matroska",
            "video/webm",
            "video/quicktime",
            "video/x-msvideo",
            "video/mpeg",
            "video/ogg",
        ],
    },
    Role {
        name: "Documents",
        types: &["application/pdf"],
    },
    Role {
        name: "Archives",
        types: &[
            "application/zip",
            "application/x-tar",
            "application/x-compressed-tar",
            "application/x-7z-compressed",
            "application/x-xz-compressed-tar",
            "application/x-bzip2-compressed-tar",
            "application/zstd",
            "application/x-zstd-compressed-tar",
        ],
    },
];

/// An installed application, as far as this page cares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    /// The desktop file's name, such as `org.gnome.Loupe.desktop`.
    pub id: String,
    pub name: String,
    /// The types it says it opens.
    pub types: Vec<String>,
    /// False for helper entries that are not meant to be picked.
    pub shown: bool,
}

/// Which of `found` to list, as indexes into it, by name. `found` comes
/// recommended ones first; an application that turns up twice is listed once.
/// Entries that are not meant to be shown are left out, unless nothing else
/// handles the type.
pub fn offered(found: &[App]) -> Vec<usize> {
    let mut seen: Vec<&str> = Vec::new();
    let mut unique = Vec::new();
    for (at, app) in found.iter().enumerate() {
        if !seen.contains(&app.id.as_str()) {
            seen.push(&app.id);
            unique.push(at);
        }
    }
    let visible: Vec<usize> = unique
        .iter()
        .copied()
        .filter(|&at| found[at].shown)
        .collect();
    let mut list = if visible.is_empty() { unique } else { visible };
    list.sort_by_key(|&at| found[at].name.to_lowercase());
    list
}

/// The position in `list` (from [`offered`]) of the current default, or none
/// when the default is not among them, for one that is not installed.
pub fn selected(found: &[App], list: &[usize], current: Option<&str>) -> Option<usize> {
    let current = current?;
    list.iter().position(|&at| found[at].id == current)
}

/// The types of `role` to make `app`'s default: the primary one, and each of
/// the others the application says it opens.
pub fn types_to_set(role: &Role, app: &App) -> Vec<&'static str> {
    role.types
        .iter()
        .enumerate()
        .filter(|(at, kind)| *at == 0 || app.types.iter().any(|t| t == **kind))
        .map(|(_, kind)| *kind)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str, types: &[&str], shown: bool) -> App {
        App {
            id: id.into(),
            name: name.into(),
            types: types.iter().map(|t| (*t).into()).collect(),
            shown,
        }
    }

    #[test]
    fn every_role_has_a_primary_type_and_no_repeats() {
        for role in ROLES {
            assert!(!role.types.is_empty(), "{}", role.name);
            for (at, kind) in role.types.iter().enumerate() {
                assert!(kind.contains('/'), "{kind}");
                assert!(!role.types[..at].contains(kind), "{kind} twice");
            }
        }
        let names: Vec<_> = ROLES.iter().map(|r| r.name).collect();
        assert_eq!(names[0], "Web");
        assert!(!names.contains(&"Terminal"));
        assert_eq!(ROLES[0].primary(), "x-scheme-handler/http");
    }

    #[test]
    fn offers_by_name_once_and_without_helpers() {
        let found = vec![
            app("b.desktop", "beta", &[], true),
            app("helper.desktop", "Aardvark helper", &[], false),
            app("a.desktop", "Alpha", &[], true),
            app("b.desktop", "beta", &[], true),
        ];
        assert_eq!(offered(&found), vec![2, 0]);
    }

    #[test]
    fn helpers_are_offered_when_nothing_else_is() {
        let found = vec![
            app("kitty-open.desktop", "Kitty", &[], false),
            app("kitty-open.desktop", "Kitty", &[], false),
        ];
        assert_eq!(offered(&found), vec![0]);
        assert!(offered(&[]).is_empty());
    }

    #[test]
    fn selects_the_current_default_only_when_offered() {
        let found = vec![
            app("a.desktop", "Alpha", &[], true),
            app("b.desktop", "Beta", &[], true),
        ];
        let list = offered(&found);
        assert_eq!(selected(&found, &list, Some("b.desktop")), Some(1));
        // An application that is not installed shows as nothing.
        assert_eq!(selected(&found, &list, Some("epiphany.desktop")), None);
        assert_eq!(selected(&found, &list, None), None);
    }

    #[test]
    fn sets_the_types_the_application_opens() {
        let web = &ROLES[0];
        let both = app(
            "f.desktop",
            "Browser",
            &[
                "x-scheme-handler/http",
                "x-scheme-handler/https",
                "text/html",
                "text/plain",
            ],
            true,
        );
        assert_eq!(
            types_to_set(web, &both),
            [
                "x-scheme-handler/http",
                "x-scheme-handler/https",
                "text/html"
            ]
        );
        // The primary type is always set: it is why the application is listed.
        let bare = app("g.desktop", "Other", &[], true);
        assert_eq!(types_to_set(web, &bare), ["x-scheme-handler/http"]);
    }
}
