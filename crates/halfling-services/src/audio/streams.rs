//! What programs are playing and recording, and the order the rows for it keep.

use super::mix;

/// Playing into a sink, or recording from a source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Playback,
    Recording,
}

/// Names one stream for as long as it lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StreamId {
    pub direction: Direction,
    /// The server's number for it.
    pub index: u32,
}

/// One program's stream, as it is shown.
#[derive(Debug, Clone, PartialEq)]
pub struct Stream {
    pub id: StreamId,
    /// The program's name.
    pub app: String,
    /// What the stream is, such as a song's name; may be empty.
    pub title: String,
    /// Icon names to try, best first.
    pub icons: Vec<String>,
    /// The number of the sink or source it uses.
    pub device: u32,
    /// The loudest channel; 1.0 is 100%.
    pub volume: f64,
    pub muted: bool,
    /// The volume can be set.
    pub adjustable: bool,
    /// Per channel.
    pub(super) volumes: Vec<u32>,
}

/// A stream as the server says it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Raw {
    pub index: u32,
    pub recording: bool,
    pub name: String,
    pub device: u32,
    pub volumes: Vec<u32>,
    pub muted: bool,
    pub adjustable: bool,
    pub owner_module: Option<u32>,
    pub app_name: String,
    pub app_icon: String,
    pub app_id: String,
    pub binary: String,
    pub media_name: String,
    pub media_role: String,
    pub link_group: String,
}

/// Whether a stream is left out: halfling's own mix for recording, the screen
/// recorder's capture, level meters and event sounds.
fn hidden(raw: &Raw, mix_modules: &[u32], mix_groups: &[&str]) -> bool {
    // The loopbacks into halfling's mix have two ends each; one end is told
    // apart by where it plays, the other by what it shares with that one.
    raw.owner_module
        .is_some_and(|module| mix_modules.contains(&module))
        || (!raw.link_group.is_empty() && mix_groups.contains(&raw.link_group.as_str()))
        // Changing the recorder's input while it records would spoil the take.
        || (raw.recording
            && (raw.binary.starts_with("wf-recorder") || raw.app_name.starts_with("wf-recorder")))
        || (raw.recording && raw.media_name == "Peak detect")
        || raw.media_role == "event"
}

/// The longest name or title kept, in characters: any program can send any
/// length.
const LONGEST: usize = 100;

fn text_or<'a>(choices: impl IntoIterator<Item = &'a str>) -> String {
    choices
        .into_iter()
        .find(|text| !text.trim().is_empty())
        .map(|text| {
            let text = crate::plain(text);
            match text.char_indices().nth(LONGEST) {
                Some((end, _)) => format!("{}…", &text[..end]),
                None => text,
            }
        })
        .unwrap_or_default()
}

fn stream(raw: Raw) -> Stream {
    let app = text_or([
        raw.app_name.as_str(),
        raw.binary.as_str(),
        raw.name.as_str(),
        "Unknown application",
    ]);
    let media = text_or([raw.media_name.as_str(), raw.name.as_str()]);
    // Words that say nothing beyond the program's name.
    let title = if media == app || ["Playback", "Capture", "playStream"].contains(&media.as_str()) {
        String::new()
    } else {
        media
    };
    let mut icons: Vec<String> = [&raw.app_icon, &raw.app_id, &raw.binary]
        .into_iter()
        .filter(|name| !name.is_empty() && !name.contains('/'))
        .map(|name| name.to_owned())
        .collect();
    for lower in icons.clone().iter().map(|name| name.to_lowercase()) {
        if !icons.contains(&lower) {
            icons.push(lower);
        }
    }
    let loudest = raw.volumes.iter().copied().max().unwrap_or(0);
    Stream {
        id: StreamId {
            direction: if raw.recording {
                Direction::Recording
            } else {
                Direction::Playback
            },
            index: raw.index,
        },
        app,
        title,
        icons,
        device: raw.device,
        volume: f64::from(loudest) / f64::from(super::pulse::NORM),
        muted: raw.muted,
        adjustable: raw.adjustable && !raw.volumes.is_empty(),
        volumes: raw.volumes,
    }
}

/// The streams to show, in the order of their numbers, playback first.
/// `mix_sink` is the number of halfling's recording mix, if it is loaded.
pub(super) fn shown(mut raw: Vec<Raw>, mix_sink: Option<u32>) -> Vec<Stream> {
    let into_mix = |one: &&Raw| !one.recording && Some(one.device) == mix_sink;
    let modules: Vec<u32> = raw
        .iter()
        .filter(into_mix)
        .filter_map(|one| one.owner_module)
        .collect();
    let groups: Vec<String> = raw
        .iter()
        .filter(into_mix)
        .map(|one| one.link_group.clone())
        .filter(|group| !group.is_empty())
        .collect();
    let groups: Vec<&str> = groups.iter().map(String::as_str).collect();
    raw.retain(|one| !hidden(one, &modules, &groups));
    raw.retain(|one| !one.name.contains(mix::SINK) && !one.media_name.contains(mix::SINK));
    raw.sort_by_key(|one| (one.recording, one.index));
    raw.into_iter().map(stream).collect()
}

/// One row of a list of streams.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub stream: Stream,
    /// It has ended, and stays only until no finger is on the list.
    pub gone: bool,
}

/// Keeps rows where they first appeared. While something is held, none is
/// taken away, so that nothing moves under a finger; new ones go to the end.
#[derive(Debug, Default)]
pub struct Order(Vec<Row>);

impl Order {
    pub fn update(&mut self, now: &[Stream], held: bool) -> &[Row] {
        for row in &mut self.0 {
            match now.iter().find(|stream| stream.id == row.stream.id) {
                Some(stream) => {
                    row.stream = stream.clone();
                    row.gone = false;
                }
                None => row.gone = true,
            }
        }
        if !held {
            self.0.retain(|row| !row.gone);
        }
        for stream in now {
            if !self.0.iter().any(|row| row.stream.id == stream.id) {
                self.0.push(Row {
                    stream: stream.clone(),
                    gone: false,
                });
            }
        }
        &self.0
    }

    pub fn rows(&self) -> &[Row] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(index: u32, app: &str) -> Raw {
        Raw {
            index,
            app_name: app.into(),
            media_name: "Song".into(),
            volumes: vec![super::super::pulse::NORM / 2],
            adjustable: true,
            device: 1,
            ..Raw::default()
        }
    }

    fn ids(rows: &[Row]) -> Vec<(u32, bool)> {
        rows.iter()
            .map(|row| (row.stream.id.index, row.gone))
            .collect()
    }

    #[test]
    fn rows_keep_their_places_through_churn() {
        let mut order = Order::default();
        let list = |indexes: &[u32]| shown(indexes.iter().map(|&i| raw(i, "a")).collect(), None);
        assert_eq!(
            ids(order.update(&list(&[5, 3]), false)),
            [(3, false), (5, false)]
        );
        // A lower number that comes later goes to the end.
        assert_eq!(
            ids(order.update(&list(&[1, 3, 5]), false)),
            [(3, false), (5, false), (1, false)]
        );
        // Held: an ended one stays where it is, a new one is appended.
        assert_eq!(
            ids(order.update(&list(&[1, 5, 9]), true)),
            [(3, true), (5, false), (1, false), (9, false)]
        );
        // Released: it goes.
        assert_eq!(
            ids(order.update(&list(&[1, 5, 9]), false)),
            [(5, false), (1, false), (9, false)]
        );
        assert!(order.update(&[], false).is_empty());
    }

    #[test]
    fn a_name_without_end_is_cut() {
        let mut long = raw(1, &"ä".repeat(20_000));
        long.media_name = "b".repeat(LONGEST);
        let found = shown(vec![long], None);
        assert_eq!(found[0].app.chars().count(), LONGEST + 1);
        assert_eq!(found[0].title, "b".repeat(LONGEST));
    }

    #[test]
    fn playback_and_recording_with_the_same_number_are_two_rows() {
        let mut one = raw(4, "a");
        one.recording = true;
        let found = shown(vec![one, raw(4, "b")], None);
        assert_eq!(found[0].id.direction, Direction::Playback);
        assert_eq!(found[1].id.direction, Direction::Recording);
        assert_ne!(found[0].id, found[1].id);
    }

    #[test]
    fn a_move_changes_the_device_and_not_the_place() {
        let mut order = Order::default();
        order.update(&shown(vec![raw(1, "a"), raw(2, "b")], None), false);
        let mut moved = raw(1, "a");
        moved.device = 8;
        let rows = order.update(&shown(vec![moved, raw(2, "b")], None), true);
        assert_eq!((rows[0].stream.device, rows[1].stream.device), (8, 1));
        assert_eq!(rows[0].stream.id.index, 1);
    }

    #[test]
    fn halflings_own_and_the_recorders_streams_are_left_out() {
        let mut into_mix = raw(1, "");
        into_mix.device = 7;
        into_mix.link_group = "loopback-1".into();
        into_mix.owner_module = Some(40);
        let mut from_source = raw(2, "");
        from_source.recording = true;
        from_source.link_group = "loopback-1".into();
        let mut by_module = raw(3, "");
        by_module.recording = true;
        by_module.owner_module = Some(40);
        let mut recorder = raw(4, "wf-recorder3");
        recorder.recording = true;
        let mut meter = raw(5, "Volume Control");
        meter.recording = true;
        meter.media_name = "Peak detect".into();
        let mut beep = raw(6, "a");
        beep.media_role = "event".into();
        let mut call = raw(8, "Phone");
        call.recording = true;
        let found = shown(
            vec![
                into_mix,
                from_source,
                by_module,
                recorder,
                meter,
                beep,
                call,
            ],
            Some(7),
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].app, "Phone");
        // Without the mix nothing is taken for part of it.
        let mut other = raw(1, "a");
        other.device = 7;
        assert_eq!(shown(vec![other], None).len(), 1);
    }

    #[test]
    fn names_fall_back_and_repeats_are_not_shown() {
        let mut one = raw(1, "");
        one.binary = "mpv".into();
        one.media_name = "mpv".into();
        one.app_icon = "/tmp/x.png".into();
        let found = &shown(vec![one], None)[0];
        assert_eq!((found.app.as_str(), found.title.as_str()), ("mpv", ""));
        assert_eq!(found.icons, ["mpv"]);
        assert_eq!(found.volume, 0.5);
        let mut nameless = raw(2, "");
        nameless.media_name = String::new();
        assert_eq!(shown(vec![nameless], None)[0].app, "Unknown application");
    }
}
