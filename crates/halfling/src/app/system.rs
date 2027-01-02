//! What a person is asked (a network's password, a Bluetooth pairing, what to
//! do about the power button), and the power button, suspend key and lid where
//! `[power]` has halfling act on them.

use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use gtk::glib;
use gtk::prelude::*;
use halfling_config::{Power as PowerConfig, PowerAction};
use halfling_ipc::{PowerKey, Response, SettingsPage};
use halfling_lockinfo::logind;
use halfling_screen::prompt::{self, Look, Question, choice};
use halfling_services::bluetooth::{Ask, PairingRequest};
use halfling_services::inhibit::{self, Portal, Summary};
use halfling_services::network::hotspot::{self, Plan, Settings};
use halfling_services::network::{Attempt, Credentials, WifiNetwork};
use halfling_services::notifications::{DEFAULT, Post, Slot};
use halfling_services::power::{Logind, Snapshot};
use halfling_services::{Secret, Subscription};
use relm4::gtk;

use super::{Msg, Shell};
use crate::power_mode::{self, Decision};
use crate::quick_settings::{
    List, NetworkPick, Rescan, double_press, pick_network, rescan, still_there,
};
use crate::session::{self, SessionAction};

/// How often networks are looked for while their list is open.
const RESCAN: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub enum SystemMsg {
    /// Requests for passwords or pairings came or went.
    Asked,
    /// A choice on the question in quick settings.
    Chosen(u64, &'static str, Option<Secret>),
    /// An action of the question's notification.
    Notified(u64, String),
    /// Batteries, the lid and the rest.
    Power(Box<Snapshot>),
    /// Airplane mode, a network or a Bluetooth device changed.
    Radios,
    /// Time to look for networks again, while the list of them is open.
    Rescan,
    /// logind handed over the keys and the lid, or would not.
    Inhibitor(String, Option<OwnedFd>),
    /// What programs hold back changed.
    Programs(Box<Summary>),
}

/// What the question on screen is about.
#[derive(Debug, Clone, PartialEq)]
pub enum About {
    Secret(u64),
    Pairing(PairingRequest),
    /// The password of a network picked in quick settings.
    Joining(u64),
    Power,
    /// Logging out, restarting or powering off, with programs that asked for
    /// the session to stay.
    Blocked,
}

impl About {
    /// Tells one question from the next, so that an answer never goes to one
    /// that took its place. A number typed in step keeps its own.
    fn key(&self) -> u64 {
        match self {
            Self::Power => 0,
            // Between the small numbers and those counted down from the top.
            Self::Blocked => u64::MAX / 2,
            Self::Secret(id) => id * 2 + 1,
            Self::Pairing(request) => request.id * 2 + 2,
            // Counted down from the top, where no request gets to.
            Self::Joining(id) => u64::MAX - id,
        }
    }
}

/// A network that waits for its password to be typed.
struct Joining {
    id: u64,
    network: WifiNetwork,
    /// What was wrong with the last one typed.
    problem: Option<String>,
}

#[derive(Default)]
pub struct State {
    /// The power button was pressed and nothing is chosen yet.
    pub asking_power: bool,
    /// Ending the session was asked for while programs wanted it kept.
    blocked: Option<SessionAction>,
    /// What sandboxed programs asked to hold back, through the portal.
    programs: Summary,
    portal: Option<(Portal, Subscription)>,
    /// Looks for networks every so often.
    rescan: Option<glib::SourceId>,
    joining: Option<Joining>,
    /// How many have been asked, so that no two questions are taken for one.
    joined: u64,
    /// When a network was last pressed.
    picked: Option<Instant>,
    /// Whether the open list has said what went wrong with networks, and with
    /// Bluetooth.
    told: (bool, bool),
    pub lid_closed: Option<bool>,
    pub logind: Logind,
    pub on_battery: bool,
    pub has_battery: bool,
    /// The power mode for the power source is yet to be set.
    pub mode_pending: bool,
    /// What is held, or has been asked for.
    inhibited: String,
    inhibitor: Option<OwnedFd>,
    /// What the notification was last about.
    notified: Option<About>,
}

/// What is to be done about a key or the lid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Nothing,
    Ask,
    Lock,
    Session(SessionAction),
    /// A method of logind's manager.
    Logind(&'static str),
}

fn act(action: PowerAction) -> Act {
    match action {
        // It is logind's to do, and it is doing it.
        PowerAction::System | PowerAction::Nothing => Act::Nothing,
        PowerAction::Ask => Act::Ask,
        PowerAction::Lock => Act::Lock,
        PowerAction::Suspend => Act::Session(SessionAction::Suspend),
        PowerAction::Hibernate => Act::Logind("Hibernate"),
        PowerAction::HybridSleep => Act::Logind("HybridSleep"),
        PowerAction::SuspendThenHibernate => Act::Logind("SuspendThenHibernate"),
    }
}

/// What a key does. Behind the lock nobody is asked.
pub fn key_act(config: &PowerConfig, key: PowerKey, locked: bool) -> Act {
    let action = match key {
        PowerKey::Power => config.button,
        PowerKey::Suspend => config.suspend_key,
    };
    match act(action) {
        Act::Ask if locked => Act::Session(SessionAction::Suspend),
        other => other,
    }
}

/// What logind would have done by itself, from its own settings.
fn as_logind(setting: &str) -> Act {
    match setting {
        "suspend" | "sleep" => Act::Session(SessionAction::Suspend),
        "hibernate" => Act::Logind("Hibernate"),
        "hybrid-sleep" => Act::Logind("HybridSleep"),
        "suspend-then-hibernate" => Act::Logind("SuspendThenHibernate"),
        "poweroff" => Act::Session(SessionAction::PowerOff),
        "reboot" => Act::Session(SessionAction::Restart),
        "lock" => Act::Lock,
        _ => Act::Nothing,
    }
}

/// What closing the lid does, once halfling holds the lid: all three cases are
/// then its to carry out, also those left to the system.
pub fn lid_act(config: &PowerConfig, logind: &Logind, external: bool, on_battery: bool) -> Act {
    let (chosen, system) = if external {
        (config.lid_external_display, &logind.lid_docked)
    } else if !on_battery {
        let system = if logind.lid_on_power.is_empty() {
            &logind.lid
        } else {
            &logind.lid_on_power
        };
        (config.lid_on_power, system)
    } else {
        (config.lid, &logind.lid)
    };
    if chosen == PowerAction::System {
        as_logind(system)
    } else {
        act(chosen)
    }
}

/// Whether a display is on besides the laptop's own.
fn external_display() -> bool {
    let Some(display) = gtk::gdk::Display::default() else {
        return false;
    };
    let monitors = display.monitors();
    (0..monitors.n_items())
        .filter_map(|at| monitors.item(at).and_downcast::<gtk::gdk::Monitor>())
        .filter_map(|monitor| monitor.connector())
        .any(|name| {
            !["eDP", "LVDS", "DSI"]
                .iter()
                .any(|internal| name.starts_with(internal))
        })
}

/// What is asked of a person who ends the session while programs want it kept.
fn blocked_question(action: SessionAction, programs: &Summary) -> Question {
    let (title, go) = match action {
        SessionAction::Restart => ("Restart?", "Restart Anyway"),
        SessionAction::PowerOff => ("Power off?", "Power Off Anyway"),
        _ => ("Log out?", "Log Out Anyway"),
    };
    Question {
        title: title.into(),
        body: inhibit::describe(&programs.logout),
        code: None,
        input: prompt::Input::None,
        choices: vec![
            choice("cancel", "Cancel", Look::Plain),
            choice("go", go, Look::Destructive),
        ],
    }
}

fn power_question() -> Question {
    Question {
        title: "Power off?".into(),
        body: String::new(),
        code: None,
        input: prompt::Input::None,
        choices: vec![
            choice("cancel", "Cancel", Look::Plain),
            choice("suspend", "Suspend", Look::Plain),
            choice("restart", "Restart", Look::Plain),
            choice("poweroff", "Power Off", Look::Destructive),
        ],
    }
}

impl Shell {
    /// Becomes the secret agent and the pairing agent, and follows the lid.
    pub(super) fn start_system(&mut self) {
        let locked = self.session_lock.look();
        self.services
            .network
            .serve_secrets("dev.halfling.Shell", move || !locked());
        let locked = self.session_lock.look();
        self.services
            .bluetooth
            .serve_pairing(true, move || !locked());
        let input = self.input.clone();
        let secrets = self.services.network.subscribe_secrets(move |_| {
            let _ = input.send(Msg::System(SystemMsg::Asked));
        });
        let input = self.input.clone();
        let pairing = self.services.bluetooth.subscribe_pairing(move |_| {
            let _ = input.send(Msg::System(SystemMsg::Asked));
        });
        let input = self.input.clone();
        let power = self.power.subscribe(move |snapshot| {
            let _ = input.send(Msg::System(SystemMsg::Power(Box::new(snapshot.clone()))));
        });
        self.system_subscriptions = Some((secrets, pairing, power));
        let portal = Portal::new();
        let input = self.input.clone();
        let held = portal.subscribe(move |summary| {
            let _ = input.send(Msg::System(SystemMsg::Programs(Box::new(summary.clone()))));
        });
        self.system_state.portal = Some((portal, held));
        // For the hotspot's switch.
        self.services.network.watch_details();
        let input = self.input.clone();
        let airplane = self.services.airplane.subscribe(move |_| {
            let _ = input.send(Msg::System(SystemMsg::Radios));
        });
        let input = self.input.clone();
        let hotspot = self.services.network.subscribe_details(move |_| {
            let _ = input.send(Msg::System(SystemMsg::Radios));
        });
        // For the list of devices.
        self.services.bluetooth.watch_details();
        let input = self.input.clone();
        let devices = self.services.bluetooth.subscribe_details(move |_| {
            let _ = input.send(Msg::System(SystemMsg::Radios));
        });
        self.radio_subscriptions = Some((airplane, hotspot, devices));
    }

    /// The question that is waiting, the oldest of the most pressing kind.
    fn waiting(&self) -> Option<(About, Question)> {
        if self.system_state.asking_power {
            return Some((About::Power, power_question()));
        }
        if let Some(action) = self.system_state.blocked {
            let question = blocked_question(action, &self.system_state.programs);
            return Some((About::Blocked, question));
        }
        // Before what NetworkManager asks by itself, which would else take the
        // place of a password half typed, and the rest of it.
        if let Some(joining) = &self.system_state.joining {
            return Some((
                About::Joining(joining.id),
                Question::password(&joining.network.name, joining.problem.as_deref()),
            ));
        }
        if let Some(request) = self.services.network.secret_requests().first() {
            return Some((About::Secret(request.id), Question::secret(request)));
        }
        let request = self
            .services
            .bluetooth
            .pairing_requests()
            .first()
            .cloned()?;
        let name = self.services.bluetooth.device_name(&request.device);
        let question = Question::pairing(&request, &name);
        Some((About::Pairing(request), question))
    }

    /// Puts the waiting question into quick settings, or says in a
    /// notification that there is one.
    pub(super) fn show_question(&mut self) {
        if !self.panel.visible() {
            // Closed without a choice: it is not asked about later.
            self.system_state.asking_power = false;
            self.system_state.blocked = None;
            self.system_state.joining = None;
            // What went wrong has been read, and is not said again next time.
            let (network, bluetooth) = std::mem::take(&mut self.system_state.told);
            if network {
                self.services.network.dismiss_error();
            }
            if bluetooth {
                self.services.bluetooth.dismiss_error();
            }
        }
        let waiting = self.waiting();
        let key = waiting.as_ref().map_or(0, |(about, _)| about.key());
        let input = self.input.clone();
        self.panel
            .ask(key, waiting.as_ref().map(|(_, q)| q), move |id, typed| {
                let _ = input.send(Msg::System(SystemMsg::Chosen(key, id, typed)));
            });
        let notifications = self.services.notifications.clone();
        let Some((about, question)) = waiting else {
            self.system_state.notified = None;
            notifications.dismiss_own(Slot::Prompt);
            return;
        };
        if self.panel.visible() {
            self.system_state.notified = None;
            notifications.dismiss_own(Slot::Prompt);
            return;
        }
        if self.system_state.notified.as_ref() == Some(&about) {
            return;
        }
        self.system_state.notified = Some(about.clone());
        // No code or number goes into a notification, which stays in the list
        // and is seen by whoever looks at the screen.
        let body = if question.code.is_some() {
            "Open to see the number.".to_owned()
        } else {
            question.body.clone()
        };
        // What needs no typing and no comparing can be answered on it.
        let actions = match &about {
            About::Pairing(r) if matches!(r.ask, Ask::Authorize | Ask::Service(_)) => {
                vec![(prompt::YES, "Allow"), (prompt::NO, "Reject")]
            }
            _ => vec![(DEFAULT, "Answer"), ("answer", "Answer…")],
        };
        let input = self.input.clone();
        let shown = about.key();
        notifications.post(
            Slot::Prompt,
            Post {
                app_name: "Settings",
                icon: match about {
                    About::Secret(_) => "network-wireless-symbolic",
                    _ => "bluetooth-active-symbolic",
                },
                summary: question.title,
                body,
                actions,
                ..Post::default()
            },
            move |key| {
                let _ = input.send(Msg::System(SystemMsg::Notified(shown, key.to_owned())));
            },
        );
    }

    fn chosen(&mut self, key: u64, id: &'static str, typed: Option<Secret>) {
        let Some((about, _)) = self.waiting().filter(|(about, _)| about.key() == key) else {
            // That question is gone; the one there now is not what was answered.
            self.show_question();
            return;
        };
        match about {
            About::Power => {
                self.system_state.asking_power = false;
                let action = match id {
                    "suspend" => Some(SessionAction::Suspend),
                    "restart" => Some(SessionAction::Restart),
                    "poweroff" => Some(SessionAction::PowerOff),
                    _ => None,
                };
                match action {
                    Some(action) => self.session(action),
                    None => self.panel.hide(),
                }
            }
            About::Blocked => {
                let action = self.system_state.blocked.take();
                match action {
                    Some(action) if id == "go" => self.perform_session(action),
                    _ => self.panel.hide(),
                }
            }
            About::Secret(request) => {
                let typed = typed.filter(|t| id == prompt::YES && !t.is_empty());
                // An empty box is not an answer; declining is its own button.
                if id == prompt::NO || typed.is_some() {
                    self.services.network.answer_secret(request, typed);
                }
            }
            About::Joining(_) => self.join(id == prompt::YES, typed),
            About::Pairing(request) => {
                let bluetooth = &self.services.bluetooth;
                match prompt::pairing_answer(&request, id, typed) {
                    Some(answer) => {
                        if let Err(error) = bluetooth.answer_pairing(request.id, answer) {
                            self.panel.show_message(&error.to_string());
                        }
                    }
                    None => bluetooth.cancel_pairing(),
                }
            }
        }
        self.show_question();
    }

    pub(super) fn show_radios(&mut self) {
        let snapshot = self.services.network.details();
        self.panel.show_radios(
            &self.services.airplane.state(),
            snapshot.details.hotspot.as_ref(),
        );
        match self.panel.list() {
            Some(List::Networks) => {
                self.system_state.told.0 =
                    snapshot.error.is_some() || matches!(snapshot.attempt, Attempt::Failed(..));
                self.panel.show_networks(&snapshot);
            }
            Some(List::Devices) => {
                let snapshot = self.services.bluetooth.details();
                self.system_state.told.1 = snapshot.error.is_some();
                self.panel.show_devices(&snapshot);
            }
            Some(List::PowerModes) | None => {}
        }
    }

    /// Opens or closes a list of the panel.
    pub(super) fn toggle_list(&mut self, list: List) {
        self.panel.toggle_list(list);
        match self.panel.list() {
            Some(List::Networks) => {
                self.services.network.scan();
                if self.system_state.rescan.is_none() {
                    let input = self.input.clone();
                    let timer = glib::timeout_add_local(RESCAN, move || {
                        let _ = input.send(Msg::System(SystemMsg::Rescan));
                        glib::ControlFlow::Continue
                    });
                    self.system_state.rescan = Some(timer);
                }
            }
            Some(_) => {}
            // What went wrong has been read.
            None if list == List::Networks => self.services.network.dismiss_error(),
            None => self.services.bluetooth.dismiss_error(),
        }
        self.show_radios();
    }

    /// Carries out a press on a network in the panel's list.
    pub(super) fn pick_network(&mut self, key: &str) {
        let now = Instant::now();
        if double_press(self.system_state.picked, now) {
            return;
        }
        self.system_state.picked = Some(now);
        let network = &self.services.network;
        self.system_state.joining = None;
        let result = match pick_network(&network.details(), key) {
            NetworkPick::Nothing => Ok(()),
            NetworkPick::Connect(picked) => network.connect(&picked, &Credentials::None),
            NetworkPick::Cancel => {
                network.cancel_connect();
                Ok(())
            }
            NetworkPick::Deactivate(active) => network.deactivate(&active),
            NetworkPick::AskPassword(picked) => {
                self.system_state.joined += 1;
                self.system_state.joining = Some(Joining {
                    id: self.system_state.joined,
                    network: picked,
                    problem: None,
                });
                Ok(())
            }
            NetworkPick::Settings => {
                self.panel.hide();
                if let Response::Error { message } | Response::Unavailable { message } =
                    self.open_settings(Some(SettingsPage::Network), &[])
                {
                    log::warn!("{message}");
                }
                Ok(())
            }
        };
        if let Err(error) = result {
            log::warn!("{error}");
            self.panel.show_message(&error.to_string());
        }
        self.show_question();
    }

    /// Connects with the password typed, or gives up.
    fn join(&mut self, go_on: bool, typed: Option<Secret>) {
        let Some(mut joining) = self.system_state.joining.take().filter(|_| go_on) else {
            return;
        };
        let credentials = typed.map_or(Credentials::None, Credentials::Password);
        let network = &self.services.network;
        let result = still_there(&network.details(), &joining.network)
            .map_err(str::to_owned)
            .and_then(|there| {
                let sent = network.connect(&there, &credentials);
                sent.map_err(|error| error.to_string())
            });
        if let Err(problem) = result {
            joining.problem = Some(problem);
            self.system_state.joining = Some(joining);
        }
    }

    /// The panel's hotspot switch: stops it, or starts it where that leaves
    /// no network. Where it would, the Network page asks.
    pub(super) fn toggle_hotspot(&mut self) {
        let details = self.services.network.details().details;
        let Some(saved) = details.hotspot else { return };
        let result = match (&saved.active, hotspot::plan(&details.radios)) {
            (Some(active), _) => self.services.network.deactivate(active),
            (
                None,
                Plan::Start {
                    device,
                    disconnects: None,
                },
            ) => self.services.network.start_hotspot(
                &device,
                &Settings {
                    name: saved.name,
                    password: None,
                    band: saved.band,
                },
            ),
            (None, Plan::Start { .. }) => {
                self.panel.hide();
                if let Response::Error { message } | Response::Unavailable { message } =
                    self.open_settings(Some(SettingsPage::Network), &[])
                {
                    log::warn!("{message}");
                }
                Ok(())
            }
            (None, Plan::Impossible(why)) => Err(halfling_services::Error::Unavailable(why)),
        };
        if let Err(error) = result {
            log::warn!("{error}");
            self.panel.show_message(&error.to_string());
        }
    }

    pub(super) fn system_asked(&mut self, message: SystemMsg) {
        match message {
            SystemMsg::Asked => self.show_question(),
            SystemMsg::Radios => self.show_radios(),
            SystemMsg::Rescan => {
                match rescan(self.panel.list(), &self.services.network.details()) {
                    Rescan::Scan => self.services.network.scan(),
                    Rescan::Wait => {}
                    Rescan::Stop => {
                        if let Some(timer) = self.system_state.rescan.take() {
                            timer.remove();
                        }
                    }
                }
            }
            SystemMsg::Chosen(key, id, typed) => self.chosen(key, id, typed),
            SystemMsg::Notified(shown, key) => {
                if key == prompt::YES || key == prompt::NO {
                    let id = if key == prompt::YES {
                        prompt::YES
                    } else {
                        prompt::NO
                    };
                    self.chosen(shown, id, None);
                } else {
                    self.show_panel(false);
                    self.show_question();
                }
            }
            SystemMsg::Power(snapshot) => self.power_changed(*snapshot),
            SystemMsg::Programs(summary) => {
                let todo = self
                    .session_lock
                    .set_programs(summary.idle, summary.suspend);
                self.system_state.programs = *summary;
                self.idle_asked(todo);
            }
            SystemMsg::Inhibitor(what, fd) => {
                // The config may have changed while logind was asked.
                if what != self.system_state.inhibited {
                    return;
                }
                if fd.is_none() {
                    self.power_trouble(
                        "logind would not leave the power button or lid to halfling, \
                         and does what the system says instead.",
                    );
                }
                self.system_state.inhibitor = fd;
            }
        }
    }

    /// Whether ending the session waits for an answer, because programs asked
    /// for it to stay.
    pub(super) fn logout_blocked(&mut self, action: SessionAction) -> bool {
        if !action.needs_confirmation() || self.system_state.programs.logout.is_empty() {
            return false;
        }
        self.system_state.blocked = Some(action);
        self.show_panel(false);
        self.show_question();
        true
    }

    /// Tells programs that watch the session about the lock.
    pub(super) fn tell_programs_locked(&self, locked: bool) {
        if let Some((portal, _)) = &self.system_state.portal {
            portal.set_screensaver_active(locked);
        }
    }

    /// Tells programs that watch the session that it is ending.
    pub(super) fn tell_programs_ending(&self) {
        if let Some((portal, _)) = &self.system_state.portal {
            portal.set_ending();
        }
    }

    fn power_trouble(&self, body: &str) {
        self.services.notifications.post(
            Slot::Power,
            Post {
                app_name: "Settings",
                icon: "dialog-warning-symbolic",
                summary: "Power settings".into(),
                body: body.into(),
                ..Post::default()
            },
            |_| {},
        );
    }

    /// Takes over what `[power]` wants from logind, or gives it back.
    pub(super) fn sync_inhibitor(&mut self) {
        let what = self
            .config
            .power
            .inhibits(self.system_state.lid_closed.is_some());
        if what == self.system_state.inhibited {
            return;
        }
        let Some(bus) = self.session_lock.bus() else {
            return;
        };
        self.system_state.inhibitor = None;
        self.system_state.inhibited.clone_from(&what);
        if what.is_empty() {
            return;
        }
        let input = self.input.clone();
        logind::block(
            &bus,
            &what.clone(),
            "halfling",
            "halfling acts on it, as its settings say",
            move |fd| {
                let _ = input.send(Msg::System(SystemMsg::Inhibitor(what, fd)));
            },
        );
    }

    fn carry_out(&mut self, act: Act) {
        match act {
            Act::Nothing => {}
            Act::Ask => {
                self.system_state.asking_power = true;
                self.show_panel(false);
                self.show_question();
            }
            Act::Lock => self.lock(),
            Act::Session(action) => self.session(action),
            Act::Logind(method) => {
                // Locked before sleep, as with a suspend of halfling's own.
                session::System::logind(&self.system, method);
            }
        }
    }

    pub(super) fn power_key(&mut self, key: PowerKey) {
        let locked = self.session_lock.is_locked();
        let act = key_act(&self.config.power, key, locked);
        self.carry_out(act);
    }

    /// Sets the power mode chosen for the power source, if one is due: after
    /// the source or the choice changed, once the daemon is there. Never
    /// otherwise, so that a mode picked by hand stays until the next change.
    pub(super) fn apply_power_mode(&mut self) {
        if !self.system_state.mode_pending {
            return;
        }
        let state = self.services.power_profile.state();
        let decision = power_mode::decide(
            self.system_state.has_battery,
            self.system_state.on_battery,
            &self.config.power,
            state.available,
            &state.profiles,
            state.active.as_deref(),
        );
        match decision {
            Decision::Wait => {}
            Decision::Skip | Decision::Keep => self.system_state.mode_pending = false,
            Decision::Set(name) => {
                self.system_state.mode_pending = false;
                if let Err(error) = self.services.power_profile.set(&name) {
                    log::debug!("cannot set the power mode: {error}");
                }
            }
        }
    }

    fn power_changed(&mut self, snapshot: Snapshot) {
        self.system_state.logind = snapshot.logind.clone();
        let on_battery = std::mem::replace(&mut self.system_state.on_battery, snapshot.on_battery);
        if on_battery != snapshot.on_battery {
            // The other waits apply from now, with no input needed first.
            self.configure_idle();
        }
        let has_battery =
            std::mem::replace(&mut self.system_state.has_battery, snapshot.has_battery());
        if on_battery != snapshot.on_battery || has_battery != snapshot.has_battery() {
            self.system_state.mode_pending = true;
            self.apply_power_mode();
        }
        let was = std::mem::replace(&mut self.system_state.lid_closed, snapshot.lid_closed);
        // The lid is only taken over while UPower tells of it.
        if was.is_some() != snapshot.lid_closed.is_some() {
            self.sync_inhibitor();
        }
        // Only a closing seen: not a lid found shut at the start.
        if was == Some(false)
            && snapshot.lid_closed == Some(true)
            && self.config.power.handles_lid()
            && self.system_state.inhibitor.is_some()
        {
            let act = lid_act(
                &self.config.power,
                &self.system_state.logind,
                external_display(),
                self.system_state.on_battery,
            );
            self.carry_out(act);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_do_what_was_chosen_and_nobody_is_asked_behind_the_lock() {
        let config = PowerConfig {
            button: PowerAction::Ask,
            suspend_key: PowerAction::Hibernate,
            ..PowerConfig::default()
        };
        assert_eq!(key_act(&config, PowerKey::Power, false), Act::Ask);
        assert_eq!(
            key_act(&config, PowerKey::Power, true),
            Act::Session(SessionAction::Suspend)
        );
        assert_eq!(
            key_act(&config, PowerKey::Suspend, false),
            Act::Logind("Hibernate")
        );
        let none = PowerConfig::default();
        assert_eq!(key_act(&none, PowerKey::Power, false), Act::Nothing);
    }

    #[test]
    fn the_lid_has_three_cases_and_what_is_left_to_logind_is_done_as_it_would() {
        let logind = Logind {
            lid: "suspend".into(),
            lid_on_power: "lock".into(),
            lid_docked: "ignore".into(),
            ..Logind::default()
        };
        let mut config = PowerConfig {
            lid: PowerAction::Hibernate,
            ..PowerConfig::default()
        };
        assert_eq!(
            lid_act(&config, &logind, false, true),
            Act::Logind("Hibernate")
        );
        assert_eq!(lid_act(&config, &logind, false, false), Act::Lock);
        assert_eq!(lid_act(&config, &logind, true, true), Act::Nothing);
        config.lid_external_display = PowerAction::Suspend;
        config.lid_on_power = PowerAction::Nothing;
        assert_eq!(
            lid_act(&config, &logind, true, false),
            Act::Session(SessionAction::Suspend)
        );
        assert_eq!(lid_act(&config, &logind, false, false), Act::Nothing);
        // logind leaves it unsaid when it is the same as on battery.
        let logind = Logind {
            lid: "suspend".into(),
            ..Logind::default()
        };
        assert_eq!(
            lid_act(&PowerConfig::default(), &logind, false, false),
            Act::Session(SessionAction::Suspend)
        );
    }
}
