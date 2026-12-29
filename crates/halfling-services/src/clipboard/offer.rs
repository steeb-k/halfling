//! Which formats of an offer are worth keeping, and what becomes of their
//! bytes.

use super::model::{Format, HTML, IMAGES, TEXT, URIS, uris};

/// The type password managers mark secrets with: KeePassXC, Bitwarden (through
/// arboard) and `wl-copy --sensitive`.
pub const SECRET_HINT: &str = "x-kde-passwordManagerHint";

/// The names plain text goes by, the best first. The X11 ones come through
/// Xwayland.
pub const TEXT_NAMES: [&str; 5] = [TEXT, "UTF8_STRING", "text/plain", "TEXT", "STRING"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Text,
    Html,
    Uris,
    Image,
}

/// A format to ask the source for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Want {
    pub role: Role,
    /// What it is stored as.
    pub mime: &'static str,
    /// What the offer calls it.
    pub offered: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// Marked as a password. Nothing of it is even asked for.
    Secret,
    /// Nothing in it is kept.
    Nothing,
}

/// What to read of an offer of these types. Text, with HTML and a file list
/// beside it, wins over an image; an image is taken when there is no text.
pub fn choose(mimes: &[String], images: bool) -> Result<Vec<Want>, Skip> {
    // Whatever its value: `wl-copy --sensitive` answers it with the secret
    // itself, so reading it would tell nothing.
    if mimes.iter().any(|m| m.eq_ignore_ascii_case(SECRET_HINT)) {
        return Err(Skip::Secret);
    }
    let find = |role, mime: &'static str| {
        mimes
            .iter()
            .find(|offered| offered.eq_ignore_ascii_case(mime))
            .map(|offered| Want {
                role,
                mime,
                offered: offered.clone(),
            })
    };
    let text = TEXT_NAMES
        .iter()
        .find_map(|name| find(Role::Text, name))
        .map(|want| Want { mime: TEXT, ..want });
    let image = images
        .then(|| IMAGES.iter().find_map(|mime| find(Role::Image, mime)))
        .flatten();
    let uris = find(Role::Uris, URIS);
    let wanted: Vec<Want> = match (text, image) {
        (Some(text), _) => [Some(text), find(Role::Html, HTML), uris]
            .into_iter()
            .flatten()
            .collect(),
        (None, Some(image)) => vec![image],
        (None, None) => uris.into_iter().collect(),
    };
    if wanted.is_empty() {
        Err(Skip::Nothing)
    } else {
        Ok(wanted)
    }
}

/// The formats of an entry made of what was read, or `None` if that is not
/// worth one. A format that could not be read is simply not among the parts.
pub fn build(parts: Vec<(Want, Vec<u8>)>) -> Option<Vec<Format>> {
    let mut formats = Vec::new();
    for (want, mut data) in parts {
        if want.role == Role::Text {
            // Some X11 programs end their strings in a zero.
            while data.last() == Some(&0) {
                data.pop();
            }
            match std::str::from_utf8(&data) {
                Ok(text) if !text.trim().is_empty() => {}
                _ => continue,
            }
        }
        if want.role == Role::Uris && uris(&data).next().is_none() {
            continue;
        }
        if !data.is_empty() {
            formats.push(Format {
                mime: want.mime,
                data: data.into(),
            });
        }
    }
    // HTML alone, or beside empty text, is not an entry.
    let has = |mime: &str| formats.iter().any(|format| format.mime == mime);
    if has(HTML) && !has(TEXT) {
        formats.retain(|format| format.mime != HTML);
    }
    (!formats.is_empty()).then_some(formats)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mimes(list: &[&str]) -> Vec<String> {
        list.iter().map(|mime| (*mime).to_owned()).collect()
    }

    fn chosen(list: &[&str]) -> Vec<String> {
        choose(&mimes(list), true)
            .unwrap()
            .into_iter()
            .map(|want| want.offered)
            .collect()
    }

    #[test]
    fn the_hint_means_nothing_is_read() {
        for hint in [SECRET_HINT, "x-kde-passwordmanagerhint"] {
            assert_eq!(
                choose(&mimes(&[TEXT, hint, "image/png"]), true),
                Err(Skip::Secret)
            );
        }
    }

    #[test]
    fn the_best_formats_are_asked_for() {
        assert_eq!(
            chosen(&["STRING", "text/plain", "text/plain;charset=UTF-8"]),
            ["text/plain;charset=UTF-8"]
        );
        assert_eq!(
            chosen(&["image/bmp", "image/png", "text/html"]),
            ["image/png"]
        );
        assert_eq!(chosen(&["image/png", "text/plain"]), ["text/plain"]);
        assert_eq!(chosen(&["text/uri-list"]), ["text/uri-list"]);
        for none in [&[][..], &["text/html"], &["application/pdf"]] {
            assert_eq!(choose(&mimes(none), true), Err(Skip::Nothing));
        }
        assert_eq!(choose(&mimes(&["image/png"]), false), Err(Skip::Nothing));
    }

    #[test]
    fn an_entry_is_built_from_what_could_be_read() {
        let parts = |list: &[(&str, &[u8])]| {
            let offered = mimes(&list.iter().map(|(m, _)| *m).collect::<Vec<_>>());
            choose(&offered, true)
                .unwrap()
                .into_iter()
                .map(|want| {
                    let data = list.iter().find(|(m, _)| *m == want.offered).unwrap().1;
                    (want, data.to_vec())
                })
                .collect()
        };
        let built = build(parts(&[(TEXT, b"a\0\0"), (HTML, b"<a>")])).unwrap();
        assert_eq!(built.len(), 2);
        assert_eq!(&*built[0].data.0, b"a");
        assert_eq!(build(parts(&[(TEXT, b"  "), (HTML, b"<p>")])), None);
        assert_eq!(build(parts(&[("image/png", b"")])), None);
        assert_eq!(build(parts(&[(URIS, b"# nothing\r\n\r\n")])), None);
    }
}
