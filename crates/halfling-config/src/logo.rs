//! The logo: the supplied files in `data/logo`, their orange part drawn in the
//! user's accent, and the application icon written for a user whose accent is
//! not the default. Plain text in and out; nothing here draws.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::Accent;

/// The application icon's name in the icon theme.
pub const ICON_NAME: &str = "dev.halfling.Halfling";

const DARK_ORANGE: &str = "#F5A524";
const LIGHT_ORANGE: &str = "#B86E00";
const DARK_INK: &str = "#ECEAE4";
const LIGHT_INK: &str = "#111317";

/// Which lockup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lockup {
    Horizontal,
    Stacked,
}

/// Which background the logo stands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    /// `on-dark`: light ink.
    OnDark,
    /// `on-light`: dark ink.
    OnLight,
}

impl Scheme {
    pub fn of_style(dark: bool) -> Self {
        if dark { Self::OnDark } else { Self::OnLight }
    }

    fn orange(self) -> &'static str {
        match self {
            Self::OnDark => DARK_ORANGE,
            Self::OnLight => LIGHT_ORANGE,
        }
    }

    fn ink(self) -> &'static str {
        match self {
            Self::OnDark => DARK_INK,
            Self::OnLight => LIGHT_INK,
        }
    }

    /// The accent as this scheme has it: as it is on dark, the graphic shade on
    /// light.
    pub fn accent(self, accent: Accent) -> [u8; 3] {
        match self {
            Self::OnDark => accent.rgb(),
            Self::OnLight => accent.graphic_color(),
        }
    }
}

/// The supplied file, as it is.
pub fn source(lockup: Lockup, scheme: Scheme) -> &'static str {
    macro_rules! file {
        ($name:literal) => {
            include_str!(concat!("../../../data/logo/halfling-", $name, ".svg"))
        };
    }
    match (lockup, scheme) {
        (Lockup::Horizontal, Scheme::OnDark) => file!("horizontal-on-dark"),
        (Lockup::Horizontal, Scheme::OnLight) => file!("horizontal-on-light"),
        (Lockup::Stacked, Scheme::OnDark) => file!("stacked-on-dark"),
        (Lockup::Stacked, Scheme::OnLight) => file!("stacked-on-light"),
    }
}

/// The width and height of the file's `viewBox`.
pub fn size(svg: &str) -> Option<(f64, f64)> {
    let from = svg.find("viewBox=\"")? + "viewBox=\"".len();
    let text = &svg[from..from + svg[from..].find('"')?];
    let mut numbers = text.split_whitespace().skip(2).map(str::parse::<f64>);
    Some((numbers.next()?.ok()?, numbers.next()?.ok()?))
}

/// A fill that is neither the logo's ink nor its orange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownFill(pub String);

/// Replaces the scheme's orange with `orange`, and nothing else. With the
/// orange the file has, the file comes back byte for byte.
fn replace_orange(svg: &str, scheme: Scheme, orange: [u8; 3]) -> Result<String, UnknownFill> {
    const FILL: &str = "fill=\"";
    let replacement = format!("#{:02X}{:02X}{:02X}", orange[0], orange[1], orange[2]);
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(at) = rest.find(FILL) {
        let from = at + FILL.len();
        let length = rest[from..].find('"').unwrap_or(rest.len() - from);
        let fill = &rest[from..from + length];
        out.push_str(&rest[..from]);
        if fill.eq_ignore_ascii_case(scheme.orange()) {
            out.push_str(&replacement);
        } else if fill.eq_ignore_ascii_case(scheme.ink()) {
            out.push_str(fill);
        } else {
            return Err(UnknownFill(fill.to_owned()));
        }
        rest = &rest[from + length..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The file for `scheme` with its orange part in `accent`.
pub fn recolor(svg: &str, scheme: Scheme, accent: Accent) -> Result<String, UnknownFill> {
    replace_orange(svg, scheme, scheme.accent(accent))
}

/// The application icon's files: where each goes below `icons/hicolor`, and the
/// packaged, amber content.
const ICONS: [(&str, &str); 2] = [
    (
        "scalable/apps",
        include_str!("../../../data/icons/hicolor/scalable/apps/dev.halfling.Halfling.svg"),
    ),
    (
        "16x16/apps",
        include_str!("../../../data/icons/hicolor/16x16/apps/dev.halfling.Halfling.svg"),
    ),
];

/// A packaged icon with its orange part in the accent's tile color.
fn tile_icon(svg: &str, accent: Accent) -> String {
    let [r, g, b] = accent.tile_color();
    svg.replace(DARK_ORANGE, &format!("#{r:02X}{g:02X}{b:02X}"))
}

/// `$XDG_DATA_HOME`, or `~/.local/share`.
pub fn data_home(xdg_data_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    xdg_data_home
        .filter(|path| path.is_absolute())
        .or_else(|| Some(home.filter(|path| path.is_absolute())?.join(".local/share")))
}

/// Writes the icon in the user's accent below `data_home`, or with the default
/// accent removes what was written. Nothing else there is touched. Whether
/// anything changed; if so, the theme's directory is marked as changed, which
/// is how the icon theme specification has running programs look again.
pub fn sync_user_icons(data_home: &Path, accent: Accent) -> io::Result<bool> {
    let theme = data_home.join("icons/hicolor");
    let default = accent.rgb() == Accent::default().rgb();
    let mut changed = false;
    for (directory, packaged) in ICONS {
        let directory = theme.join(directory);
        let file = directory.join(format!("{ICON_NAME}.svg"));
        if default {
            match fs::remove_file(&file) {
                Ok(()) => changed = true,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            continue;
        }
        let wanted = tile_icon(packaged, accent);
        if fs::read_to_string(&file).is_ok_and(|known| known == wanted) {
            continue;
        }
        fs::create_dir_all(&directory)?;
        let temporary = directory.join(format!(".{ICON_NAME}.{}", std::process::id()));
        let written = fs::write(&temporary, wanted).and_then(|()| fs::rename(&temporary, &file));
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        written?;
        changed = true;
    }
    if changed {
        fs::File::open(&theme)?.set_modified(SystemTime::now())?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accent::contrast;

    const LOCKUPS: [Lockup; 2] = [Lockup::Horizontal, Lockup::Stacked];
    const SCHEMES: [Scheme; 2] = [Scheme::OnDark, Scheme::OnLight];

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("halfling-logo-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_scheme_follows_the_style() {
        assert_eq!(Scheme::of_style(true), Scheme::OnDark);
        assert_eq!(Scheme::of_style(false), Scheme::OnLight);
    }

    /// The default accent gives the owner's files byte for byte, hence pixel
    /// for pixel.
    #[test]
    fn the_default_accent_changes_nothing() {
        for lockup in LOCKUPS {
            for scheme in SCHEMES {
                let svg = source(lockup, scheme);
                assert_eq!(recolor(svg, scheme, Accent::default()).unwrap(), svg);
                assert!(size(svg).is_some());
            }
        }
        for (_, packaged) in ICONS {
            assert_eq!(tile_icon(packaged, Accent::default()), packaged);
        }
    }

    #[test]
    fn only_the_orange_changes() {
        let blue = Accent::parse("blue").unwrap();
        for lockup in LOCKUPS {
            for scheme in SCHEMES {
                let svg = source(lockup, scheme);
                let drawn = recolor(svg, scheme, blue).unwrap();
                let [r, g, b] = scheme.accent(blue);
                let new = format!("#{r:02X}{g:02X}{b:02X}");
                assert_eq!(svg.matches(scheme.orange()).count(), 2);
                assert_eq!(drawn, svg.replace(scheme.orange(), &new));
            }
        }
    }

    #[test]
    fn a_file_with_another_fill_is_refused() {
        let bad = "<svg><rect fill=\"#ff0000\"/></svg>";
        let error = recolor(bad, Scheme::OnDark, Accent::default());
        assert_eq!(error, Err(UnknownFill("#ff0000".into())));
        // Every file that is used has ink and orange alone.
        for lockup in LOCKUPS {
            for scheme in SCHEMES {
                assert!(recolor(source(lockup, scheme), scheme, Accent::default()).is_ok());
            }
        }
        let icon = include_str!("../../../data/logo/halfling-icon-on-dark.svg");
        assert!(recolor(icon, Scheme::OnDark, Accent::default()).is_ok());
    }

    #[test]
    fn a_dark_accent_is_lightened_on_the_tile_alone() {
        let tile = [0x11, 0x13, 0x17];
        for (_, packaged) in ICONS {
            assert!(packaged.contains("fill=\"#111317\""));
        }
        for rgb in [[0, 0, 0], [0x11, 0x13, 0x17], [0x20, 0, 0x30]] {
            let accent = Accent::Custom(rgb);
            assert!(contrast(rgb, tile) < 1.5);
            assert!(contrast(accent.tile_color(), tile) >= 3.0, "{rgb:?}");
            // In the logo it stays as it is.
            assert_eq!(Scheme::OnDark.accent(accent), rgb);
        }
        let purple = Accent::parse("purple").unwrap();
        assert_eq!(purple.tile_color(), purple.rgb());
    }

    #[test]
    fn the_users_icon_is_written_replaced_and_removed() {
        let data = Temp::new("icons");
        let other = data.0.join("icons/hicolor/scalable/apps/other.svg");
        let ours = data
            .0
            .join("icons/hicolor/scalable/apps/dev.halfling.Halfling.svg");
        let small = data
            .0
            .join("icons/hicolor/16x16/apps/dev.halfling.Halfling.svg");
        // Nothing to do with the default, and nothing is made.
        assert!(!sync_user_icons(&data.0, Accent::default()).unwrap());
        assert!(!data.0.join("icons").exists());

        let blue = Accent::parse("blue").unwrap();
        assert!(sync_user_icons(&data.0, blue).unwrap());
        fs::write(&other, "theirs").unwrap();
        let text = fs::read_to_string(&ours).unwrap();
        assert!(text.contains("#3584E4") && !text.contains(DARK_ORANGE));
        assert!(fs::read_to_string(&small).unwrap().contains("#3584E4"));
        assert!(!sync_user_icons(&data.0, blue).unwrap());

        assert!(sync_user_icons(&data.0, Accent::parse("red").unwrap()).unwrap());
        assert!(fs::read_to_string(&ours).unwrap().contains("#E62D42"));

        assert!(sync_user_icons(&data.0, Accent::default()).unwrap());
        assert!(!ours.exists() && !small.exists());
        assert_eq!(fs::read_to_string(&other).unwrap(), "theirs");
        // No temporary file is left.
        let left = fs::read_dir(ours.parent().unwrap()).unwrap().count();
        assert_eq!(left, 1);
    }

    #[test]
    fn the_data_directory() {
        let path = |text: &str| Some(PathBuf::from(text));
        assert_eq!(data_home(path("/d"), path("/h")), path("/d"));
        assert_eq!(data_home(path("rel"), path("/h")), path("/h/.local/share"));
        assert_eq!(data_home(None, None), None);
    }

    /// Both packages install the icons and the logo files. The package's own
    /// build has neither of the two to read.
    #[test]
    fn the_packages_install_the_files() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for file in [
            "data/icons/hicolor/scalable/apps/dev.halfling.Halfling.svg",
            "data/icons/hicolor/16x16/apps/dev.halfling.Halfling.svg",
            "data/icons/hicolor/symbolic/apps/dev.halfling.Halfling-symbolic.svg",
            "data/logo/halfling-icon-black.svg",
        ] {
            assert!(root.join(file).is_file(), "{file}");
        }
        for package in ["nix/package.nix", "packaging/arch/halfling/PKGBUILD"] {
            let Ok(text) = fs::read_to_string(root.join(package)) else {
                continue;
            };
            for installed in ["data/icons/hicolor", "data/logo/*.svg"] {
                assert!(text.contains(installed), "{package}: {installed}");
            }
        }
    }
}
