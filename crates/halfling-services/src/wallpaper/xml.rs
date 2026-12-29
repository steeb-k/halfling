//! `gnome-background-properties`: XML files naming backgrounds, some as a light
//! and dark pair. Only the few elements wanted are read; no entity but XML's
//! own is ever expanded, and no DTD is looked at.

use std::path::PathBuf;

use quick_xml::Reader;
use quick_xml::events::Event;

/// Entries taken from one file, and the longest text in one.
const MOST_ENTRIES: usize = 500;
const MOST_TEXT: usize = 4096;
const MOST_DEPTH: usize = 8;

/// One `<wallpaper>`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub file: PathBuf,
    pub dark: Option<PathBuf>,
}

/// The entries of one file. What cannot be read ends the reading; what came
/// before stays.
pub fn parse(text: &str) -> Vec<Listed> {
    let mut reader = Reader::from_str(text);
    let mut found = Vec::new();
    let mut path: Vec<String> = Vec::new();
    let mut entry: Option<Listed> = None;
    let mut deleted = false;
    let mut value = String::new();
    loop {
        let event = match reader.read_event() {
            Ok(Event::Eof) | Err(_) => break,
            Ok(event) => event,
        };
        match event {
            Event::Start(start) => {
                if path.len() >= MOST_DEPTH {
                    break;
                }
                let name = String::from_utf8_lossy(start.local_name().as_ref()).into_owned();
                if name == "wallpaper" {
                    entry = Some(Listed::default());
                    deleted = start.attributes().flatten().any(|attribute| {
                        attribute.key.as_ref() == b"deleted" && attribute.value.as_ref() == b"true"
                    });
                }
                path.push(name);
                value.clear();
            }
            Event::Text(text) => {
                if let Ok(text) = text.decode() {
                    push(&mut value, &text);
                }
            }
            Event::CData(data) => {
                if let Ok(data) = data.decode() {
                    push(&mut value, &data);
                }
            }
            Event::GeneralRef(reference) => {
                let character = match reference.resolve_char_ref() {
                    Ok(Some(character)) => Some(character),
                    _ => match reference.decode().as_deref() {
                        Ok("amp") => Some('&'),
                        Ok("lt") => Some('<'),
                        Ok("gt") => Some('>'),
                        Ok("quot") => Some('"'),
                        Ok("apos") => Some('\''),
                        // Whatever a DTD may say it is.
                        _ => None,
                    },
                };
                if let Some(character) = character {
                    push(&mut value, character.encode_utf8(&mut [0; 4]));
                }
            }
            Event::End(_) => {
                let Some(name) = path.pop() else { break };
                let in_entry = path.last().is_some_and(|parent| parent == "wallpaper");
                if let Some(listed) = entry.as_mut().filter(|_| in_entry) {
                    let text = value.trim();
                    match name.as_str() {
                        // The first is the untranslated one.
                        "name" if listed.name.is_empty() => listed.name = text.to_owned(),
                        "filename" => listed.file = text.into(),
                        "filename-dark" if text.starts_with('/') => {
                            listed.dark = Some(text.into());
                        }
                        _ => {}
                    }
                } else if name == "wallpaper"
                    && let Some(listed) = entry.take()
                    && !deleted
                    && listed.file.is_absolute()
                {
                    found.push(listed);
                    if found.len() >= MOST_ENTRIES {
                        break;
                    }
                }
                value.clear();
            }
            _ => {}
        }
    }
    found
}

fn push(value: &mut String, more: &str) {
    if value.len() + more.len() <= MOST_TEXT {
        value.push_str(more);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_and_single_pictures_are_read() {
        let found = parse(
            r#"<?xml version="1.0"?>
            <!DOCTYPE wallpapers SYSTEM "gnome-wp-list.dtd">
            <wallpapers>
              <wallpaper deleted="false">
                <name>Hills &amp; Sky &#x2013; one</name>
                <name xml:lang="de">Berge</name>
                <filename>/b/day.png</filename>
                <filename-dark>/b/night.png</filename-dark>
                <options>zoom</options>
              </wallpaper>
              <wallpaper><name>Plain</name><filename><![CDATA[/b/p.png]]></filename></wallpaper>
              <wallpaper deleted="true"><name>Gone</name><filename>/b/g.png</filename></wallpaper>
              <wallpaper><name>Relative</name><filename>../x.png</filename></wallpaper>
            </wallpapers>"#,
        );
        assert_eq!(
            found,
            [
                Listed {
                    name: "Hills & Sky \u{2013} one".into(),
                    file: "/b/day.png".into(),
                    dark: Some("/b/night.png".into()),
                },
                Listed {
                    name: "Plain".into(),
                    file: "/b/p.png".into(),
                    dark: None,
                },
            ]
        );
    }

    #[test]
    fn hostile_input_neither_grows_nor_hangs() {
        // Entities that would expand a billion times are left out.
        let bomb = r#"<!DOCTYPE l [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;&a;&a;">]>
            <wallpapers><wallpaper><name>&b;x</name><filename>/f</filename></wallpaper></wallpapers>"#;
        assert!(parse(bomb).iter().all(|listed| listed.name.len() < 16));
        for text in [
            "",
            "<",
            "<wallpapers><wallpaper><filename>/a",
            "</wallpaper></wallpaper>",
            "\0\0\0",
            "<wallpaper></name></wallpaper>",
        ] {
            assert!(parse(text).is_empty(), "{text:?}");
        }
        assert!(parse(&"<a>".repeat(100_000)).is_empty());
        let long = format!(
            "<wallpapers><wallpaper><name>{}</name><filename>/f</filename></wallpaper></wallpapers>",
            "n".repeat(100_000)
        );
        assert!(parse(&long)[0].name.is_empty());
        let many = "<wallpaper><filename>/f</filename></wallpaper>".repeat(2000);
        assert_eq!(parse(&format!("<w>{many}</w>")).len(), MOST_ENTRIES);
    }
}
