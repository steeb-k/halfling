//! What the shell does for the clipboard history: its settings, the picker and
//! `halflingctl clipboard`.

use halfling_ipc::Response;
use halfling_ipc::clipboard::{ClipboardAction, ClipboardContent, ClipboardEntry};
use halfling_services::clipboard::{self, Entry, Kind, Settings, URIS, dimensions};

use super::{Shell, answer};
use crate::clipboard::PickerMsg;
use crate::panels::Panel;

/// The most of a preview that `list` carries, and of a text that `show` does.
const LISTED: usize = 80;
const SHOWN: usize = 1024 * 1024;

fn listed(entry: &Entry) -> ClipboardEntry {
    let preview = entry.preview(1, LISTED);
    ClipboardEntry {
        id: entry.id,
        pinned: entry.pinned,
        kind: preview.kind.name().to_owned(),
        preview: preview.text,
        bytes: entry.bytes() as u64,
        dimensions: entry.image().and_then(|image| dimensions(&image.data.0)),
    }
}

fn content(entry: &Entry) -> ClipboardContent {
    let text = entry.text().or_else(|| {
        let list = entry.format(URIS)?;
        std::str::from_utf8(&list.data.0).ok()
    });
    let cut = text.map(|text| &text[..text.floor_char_boundary(SHOWN)]);
    ClipboardContent {
        id: entry.id,
        kind: entry.kind().name().to_owned(),
        types: entry.formats.iter().map(|f| f.mime.to_owned()).collect(),
        truncated: cut.map(str::len) != text.map(str::len),
        text: cut
            .filter(|_| entry.kind() != Kind::Image)
            .map(str::to_owned),
        bytes: entry.bytes() as u64,
        dimensions: entry.image().and_then(|image| dimensions(&image.data.0)),
    }
}

impl Shell {
    pub(super) fn configure_clipboard(&self) {
        let config = &self.config.clipboard;
        self.services.clipboard.configure(Settings {
            enabled: config.enabled,
            persist: config.persist,
            max_entries: config.max_entries,
            max_text_bytes: config.max_text_bytes,
            max_image_bytes: config.max_image_bytes,
            images: config.images,
            keep_alive: config.keep_alive,
        });
    }

    fn show_picker(&mut self) {
        if self.session_lock.is_locked() {
            return;
        }
        self.close_others(Panel::Clipboard);
        self.picker.show(&self.services.clipboard.state());
        // Critical popups stay above it.
        self.popups.raise();
    }

    pub(super) fn clipboard_request(&mut self, action: ClipboardAction) -> Response {
        if action == ClipboardAction::Toggle {
            if self.picker.visible() {
                self.picker.hide();
            } else {
                self.show_picker();
            }
            return Response::Ok;
        }
        let history = &self.services.clipboard;
        let state = history.state();
        if !state.ready {
            return Response::Unavailable {
                message: "the clipboard history has not been read yet".into(),
            };
        }
        let done = |result: Result<(), _>| answer(result.map(|()| Response::Ok));
        match action {
            ClipboardAction::Toggle => Response::Ok,
            ClipboardAction::List => Response::Clipboard {
                enabled: state.enabled,
                entries: clipboard::listed(&state.entries, "")
                    .iter()
                    .map(|entry| listed(entry))
                    .collect(),
            },
            ClipboardAction::Show(id) => match state.get(id) {
                Some(entry) => Response::ClipboardEntry(content(entry)),
                None => Response::Error {
                    message: format!("there is no clipboard entry {id}"),
                },
            },
            ClipboardAction::Copy(id) => done(history.choose(id)),
            ClipboardAction::Delete(id) => done(history.delete(id)),
            ClipboardAction::Pin(id) => done(history.set_pinned(id, true)),
            ClipboardAction::Unpin(id) => done(history.set_pinned(id, false)),
            ClipboardAction::Clear => {
                history.clear();
                Response::Ok
            }
        }
    }

    /// Carries out what was asked for in the picker.
    pub(super) fn picker_asked(&mut self, message: PickerMsg) {
        // A second click may still arrive once it has closed.
        if !self.picker.visible() {
            return;
        }
        let history = &self.services.clipboard;
        let result = match message {
            PickerMsg::Choose(id) => {
                let chosen = history.choose(id);
                if chosen.is_ok() {
                    self.picker.hide();
                }
                chosen
            }
            PickerMsg::Delete(id) => history.delete(id),
            PickerMsg::Pin(id, pinned) => history.set_pinned(id, pinned),
            PickerMsg::Clear => {
                history.clear();
                Ok(())
            }
            PickerMsg::Close | PickerMsg::FocusLost => {
                self.picker.hide();
                Ok(())
            }
        };
        if let Err(error) = result {
            log::warn!("{error}");
        }
    }
}
