//! What the shell does for window rules: having a window chosen, and opening
//! the settings application at a new rule for it.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use gtk::glib;
use halfling_ipc::rules::RulesAction;
use halfling_ipc::{Response, SettingsPage};
use halfling_niri::Desktop;

use super::capture::{answer, refusal};
use super::{LOCKED, Msg, Shell};
use crate::panels::Panel;
use crate::rule_picker::ListMsg;

/// After a pick that found no window, how long niri has to give the note the
/// pointer, which says the note was what was clicked.
const SETTLE: Duration = Duration::from_millis(250);

/// A choice that is being made.
#[derive(Debug)]
pub struct Pick {
    /// Tells its answers from those of an earlier one.
    number: u64,
    reply: Option<mpsc::Sender<Response>>,
    open: bool,
}

/// What comes back from niri, and from waiting.
#[derive(Debug)]
pub enum RulesMsg {
    Picked(u64, Result<Option<u64>, String>),
    Settled(u64),
    Windows(u64, Result<Desktop, String>),
}

/// Runs `work` on a thread of its own and sends what it says to the shell.
fn ask_niri(input: &relm4::Sender<Msg>, work: impl FnOnce() -> RulesMsg + Send + 'static) {
    let input = input.clone();
    let spawned = thread::Builder::new()
        .name("rule-pick".into())
        .spawn(move || {
            // Fails only during shutdown.
            let _ = input.send(Msg::Rules(work()));
        });
    if let Err(error) = spawned {
        log::error!("cannot ask niri about windows: {error}");
    }
}

impl Shell {
    pub(super) fn rules_requested(&mut self, action: RulesAction, reply: mpsc::Sender<Response>) {
        if self.session_lock.is_locked() {
            answer(Some(reply), refusal(LOCKED));
            return;
        }
        match action {
            RulesAction::New => {
                let response = match self.focused().1 {
                    Some(window) => self.open_rule_for(window),
                    None => refusal("no window has the focus"),
                };
                answer(Some(reply), response);
            }
            RulesAction::Pick { list, open } => {
                self.finish_pick(None);
                self.close_others(Panel::RulePicker);
                self.rule_picks += 1;
                let number = self.rule_picks;
                self.rule_pick = Some(Pick {
                    number,
                    reply: Some(reply),
                    open,
                });
                if list {
                    self.list_windows(number);
                } else {
                    self.rule_picker.show_note();
                    let niri = self.niri.clone();
                    ask_niri(&self.input, move || {
                        let picked = niri.pick_window().map_err(|error| error.to_string());
                        RulesMsg::Picked(number, picked)
                    });
                }
                // Critical popups stay clear.
                self.popups.raise();
            }
        }
    }

    fn list_windows(&self, number: u64) {
        let niri = self.niri.clone();
        ask_niri(&self.input, move || {
            let desktop = niri.desktop().map_err(|error| error.to_string());
            RulesMsg::Windows(number, desktop)
        });
    }

    fn picking(&self, number: u64) -> bool {
        self.rule_pick
            .as_ref()
            .is_some_and(|pick| pick.number == number)
    }

    pub(super) fn rules_answered(&mut self, message: RulesMsg) {
        match message {
            RulesMsg::Picked(number, _) | RulesMsg::Settled(number) if !self.picking(number) => {}
            RulesMsg::Picked(_, Ok(Some(window))) => self.finish_pick(Some(window)),
            RulesMsg::Picked(number, Ok(None)) => {
                let input = self.input.clone();
                glib::timeout_add_local_once(SETTLE, move || {
                    let _ = input.send(Msg::Rules(RulesMsg::Settled(number)));
                });
            }
            RulesMsg::Picked(number, Err(error)) => {
                log::warn!("niri cannot pick a window, showing the list: {error}");
                self.list_windows(number);
            }
            RulesMsg::Settled(number) => {
                if self.rule_picker.note_has_pointer() {
                    self.list_windows(number);
                } else {
                    self.finish_pick(None);
                }
            }
            RulesMsg::Windows(number, desktop) => {
                if !self.picking(number) {
                    return;
                }
                let apps = self.apps.clone().unwrap_or_default();
                let windows = desktop.as_ref().map(|desktop| &desktop.windows[..]);
                self.rule_picker
                    .show_list(windows.map_err(String::as_str), &apps);
            }
        }
    }

    pub(super) fn rule_list_asked(&mut self, message: ListMsg) {
        // A second click may still arrive once it has closed.
        if !self.rule_picker.visible() {
            return;
        }
        match message {
            ListMsg::Choose(window) => self.finish_pick(Some(window)),
            ListMsg::Cancel => self.finish_pick(None),
        }
    }

    /// Ends the choosing, if any, with this window or none. niri's crosshair,
    /// if still up, stays until a click or Escape, which then change nothing.
    pub(super) fn finish_pick(&mut self, window: Option<u64>) {
        self.rule_picker.hide();
        let Some(pick) = self.rule_pick.take() else {
            return;
        };
        answer(pick.reply, Response::Picked { window });
        if let Some(window) = window
            && pick.open
        {
            let opened = self.open_rule_for(window);
            if let Response::Unavailable { message } = opened {
                log::warn!("{message}");
            }
        }
        self.sync_panels();
    }

    fn open_rule_for(&mut self, window: u64) -> Response {
        self.open_settings(
            Some(SettingsPage::Rules),
            &["--window", &window.to_string()],
        )
    }
}
