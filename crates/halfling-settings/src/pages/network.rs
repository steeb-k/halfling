//! Wi-Fi, the cable and VPNs, as NetworkManager has them.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use halfling_screen::prompt::{self, Question};
use halfling_services::Secret;
use halfling_services::airplane::{self, Airplane};
use halfling_services::network::{
    Addressing, Attempt, Credentials, EapMethod, Family, Ip, Link, Mac, Metered, Network, Phase,
    Profile, Saved, SavedKind, Security, Snapshot, WifiNetwork, WiredState, channel,
    check_credentials, wireguard,
};

use super::View;
use super::hotspot;
use super::rows::{self, Line, Lines, said};

/// What the page holds for as long as it lives.
pub(super) struct Page {
    pub(super) network: Network,
    pub(super) widget: adw::PreferencesPage,
    message: Lines,
    radio: adw::SwitchRow,
    airplane: adw::SwitchRow,
    switch: Airplane,
    hotspot: Lines,
    hidden: adw::ActionRow,
    rescan: gtk::Button,
    wifi: Lines,
    connection: Lines,
    wired: Lines,
    vpn: Lines,
    syncing: std::cell::Cell<bool>,
    /// A title and what is said under it.
    said: RefCell<Option<(&'static str, String)>>,
    pub(super) snapshot: RefCell<Snapshot>,
}

fn signal(strength: Option<u8>) -> (&'static str, &'static str) {
    match strength {
        None => ("network-wireless-offline-symbolic", "Out of range"),
        Some(s) if s >= 70 => ("network-wireless-signal-excellent-symbolic", "Strong"),
        Some(s) if s >= 45 => ("network-wireless-signal-good-symbolic", "Good"),
        Some(s) if s >= 20 => ("network-wireless-signal-ok-symbolic", "Fair"),
        Some(_) => ("network-wireless-signal-weak-symbolic", "Weak"),
    }
}

const FAILED: &str = "That did not work";

/// Tells networks apart as the service does: an open one that goes by a
/// protected one's name is another network.
fn key(network: &WifiNetwork) -> String {
    use std::fmt::Write as _;
    let mut key = String::from(if network.security == Security::Open {
        "open "
    } else {
        "safe "
    });
    for byte in &network.ssid {
        let _ = write!(key, "{byte:02x}");
    }
    key
}

/// The name, or something to see where it has none.
fn title(network: &WifiNetwork) -> String {
    if network.name.trim().is_empty() {
        "Network with a blank name".into()
    } else {
        network.name.clone()
    }
}

fn wifi_line(network: &WifiNetwork) -> Line {
    let (icon, strength) = signal(network.strength);
    let mut about = vec![strength, network.security.describe()];
    let mut buttons = Vec::new();
    let supported = network.security != Security::Unsupported;
    match network.phase {
        Some(Phase::Connected) => {
            about.push("Connected");
            buttons.push(("disconnect", "Disconnect"));
        }
        Some(Phase::Connecting) => about.push("Connecting"),
        None => {
            if network.saved.is_some() {
                about.push("Saved");
            }
            // A saved network out of range cannot be joined.
            let reachable = if network.saved.is_some() {
                network.strength.is_some()
            } else {
                supported
            };
            if reachable {
                buttons.push(("connect", "Connect"));
            }
        }
    }
    if !supported && network.saved.is_none() {
        about.push("Not supported here yet");
    }
    if network.saved.is_some() {
        buttons.push(("details", "Details"));
    }
    Line {
        key: key(network),
        icon,
        title: title(network),
        subtitle: about.join(" · "),
        buttons,
    }
}

fn link_lines(link: &Link) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut say = |title: &str, value: String| {
        if !value.is_empty() {
            lines.push(said(title, value));
        }
    };
    say("IPv4 address", link.ip4.addresses.join(", "));
    say("IPv4 gateway", link.ip4.gateway.clone());
    say("IPv6 address", link.ip6.addresses.join(", "));
    say("IPv6 gateway", link.ip6.gateway.clone());
    let dns: Vec<_> = link.ip4.dns.iter().chain(&link.ip6.dns).cloned().collect();
    say("DNS", dns.join(", "));
    say(
        "Link speed",
        link.speed.map(|s| format!("{s} Mb/s")).unwrap_or_default(),
    );
    say(
        "Channel",
        link.frequency
            .and_then(channel)
            .map(|(number, band)| format!("{number} ({band})"))
            .unwrap_or_default(),
    );
    say("Hardware address", link.hardware.clone());
    lines
}

impl Page {
    fn show(&self, snapshot: &Snapshot) {
        self.snapshot.replace(snapshot.clone());
        let details = &snapshot.details;
        let mut messages = Vec::new();
        if !details.available {
            messages.push(said(
                "NetworkManager is not running",
                "Nothing about the network can be shown or changed until it is.",
            ));
        }
        match &snapshot.attempt {
            Attempt::None => {}
            Attempt::Connecting(name) => messages.push(Line {
                title: format!("Connecting to {name}…"),
                buttons: vec![("cancel", "Cancel")],
                ..Line::default()
            }),
            Attempt::Failed(name, why) => messages.push(Line {
                title: format!("Could not connect to {name}"),
                subtitle: why.clone(),
                buttons: vec![("dismiss", "Dismiss")],
                ..Line::default()
            }),
        }
        let error = snapshot.error.clone().map(|error| (FAILED, error));
        if let Some((title, text)) = error.or_else(|| self.said.borrow().clone()) {
            messages.push(Line {
                title: title.into(),
                subtitle: text,
                buttons: vec![("dismiss", "Dismiss")],
                ..Line::default()
            });
        }
        self.message.show(messages);

        self.syncing.set(true);
        self.radio.set_visible(details.available);
        self.radio
            .set_sensitive(details.wifi_present && details.wifi_allowed);
        self.radio
            .set_active(details.wifi_present && details.wifi_enabled);
        self.radio.set_subtitle(if !details.wifi_present {
            "No Wi-Fi hardware was found"
        } else if !details.wifi_allowed {
            "Blocked by a hardware switch or key. Release it to use Wi-Fi."
        } else {
            ""
        });
        self.syncing.set(false);
        let on = details.wifi_present && details.wifi_enabled && details.wifi_allowed;
        self.hidden.set_visible(on);
        self.rescan.set_visible(on);
        self.wifi.show(if on {
            details.networks.iter().map(wifi_line).collect()
        } else {
            Vec::new()
        });
        // Rescan is there also when nothing was found.
        self.wifi.group.set_visible(on);
        self.wifi
            .group
            .set_description((on && details.networks.is_empty()).then_some("No networks found"));
        self.connection
            .show(details.wifi_link.as_ref().map_or_else(Vec::new, link_lines));

        let mut wired = Vec::new();
        for one in &details.wired {
            let state = match one.state {
                WiredState::NoCable => "No cable",
                WiredState::Disconnected => "Not connected",
                WiredState::Connecting => "Connecting",
                WiredState::Connected => "Connected",
                WiredState::Unmanaged => "Not managed by NetworkManager",
            };
            let mut buttons = Vec::new();
            if let Some(connection) = &one.connection {
                if one.state == WiredState::Disconnected {
                    buttons.push(("up", "Connect"));
                }
                if details.saved.iter().any(|s| s.path == *connection) {
                    buttons.push(("details", "Details"));
                }
            }
            wired.push(Line {
                key: one.connection.clone().unwrap_or_default(),
                icon: "network-wired-symbolic",
                title: one.link.interface.clone(),
                subtitle: state.into(),
                buttons,
            });
            if one.state == WiredState::Connected {
                wired.extend(link_lines(&one.link));
            }
        }
        self.wired.show(wired);
        self.hotspot.show(hotspot::lines(details));

        self.vpn.show(
            details
                .saved
                .iter()
                .filter_map(|saved| {
                    let kind = match &saved.kind {
                        SavedKind::WireGuard => "WireGuard",
                        SavedKind::Vpn(_) => "VPN",
                        _ => return None,
                    };
                    let (state, toggle) = match &saved.active {
                        Some((_, Phase::Connected)) => ("Connected", ("down", "Disconnect")),
                        Some((_, Phase::Connecting)) => ("Connecting", ("down", "Cancel")),
                        None => ("Not connected", ("up", "Connect")),
                    };
                    Some(Line {
                        key: saved.path.clone(),
                        icon: "network-vpn-symbolic",
                        title: saved.id.clone(),
                        subtitle: format!("{kind} · {state}"),
                        buttons: vec![toggle, ("details", "Details")],
                    })
                })
                .collect(),
        );
    }

    fn show_airplane(&self, state: &airplane::State) {
        self.syncing.set(true);
        self.airplane.set_visible(state.available);
        self.airplane.set_active(state.on);
        let subtitle = match &state.error {
            Some(error) => format!("Not everything was switched: {error}"),
            None if state.left_off => airplane::LEFT_OFF.into(),
            None if state.blocked => "A hardware switch or key holds the radios off".into(),
            None => "Turns off Wi-Fi, Bluetooth and mobile broadband".into(),
        };
        self.airplane.set_subtitle(&subtitle);
        self.syncing.set(false);
    }

    fn refresh(&self) {
        let snapshot = self.network.details();
        self.show(&snapshot);
    }

    pub(super) fn report<T>(&self, result: Result<T, halfling_services::Error>) {
        self.said
            .replace(result.err().map(|error| (FAILED, error.to_string())));
        self.refresh();
    }

    fn saved(&self, path: &str) -> Option<Saved> {
        self.snapshot
            .borrow()
            .details
            .saved
            .iter()
            .find(|s| s.path == path)
            .cloned()
    }

    fn press_wifi(self: &Rc<Self>, pressed: &str, id: &str) {
        let found = self
            .snapshot
            .borrow()
            .details
            .networks
            .iter()
            .find(|n| key(n) == pressed)
            .cloned();
        let Some(network) = found else { return };
        match id {
            "connect"
                if network.saved.is_some()
                    || !(network.security.needs_password()
                        || network.security == Security::Enterprise) =>
            {
                let result = self.network.connect(&network, &Credentials::None);
                self.report(result);
            }
            "connect" => connect_dialog(self, Some(network)),
            "disconnect" => {
                let active = network.saved.as_deref().and_then(|c| self.saved(c));
                if let Some((active, _)) = active.and_then(|s| s.active) {
                    let result = self.network.deactivate(&active);
                    self.report(result);
                }
            }
            "details" => {
                if let Some(saved) = network.saved.as_deref().and_then(|c| self.saved(c)) {
                    details_dialog(self, &saved);
                }
            }
            _ => {}
        }
    }

    fn press_saved(self: &Rc<Self>, path: &str, id: &str) {
        let Some(saved) = self.saved(path) else {
            return;
        };
        match id {
            "up" => {
                let result = self.network.activate(path);
                self.report(result);
            }
            "down" => {
                if let Some((active, _)) = &saved.active {
                    let result = self.network.deactivate(active);
                    self.report(result);
                }
            }
            "details" => details_dialog(self, &saved),
            _ => {}
        }
    }
}

const SECURITIES: [(Security, &str); 4] = [
    (Security::Wpa, "WPA or WPA2 Personal"),
    (Security::Wpa3, "WPA3 Personal"),
    (Security::Open, "None"),
    (Security::Enterprise, "WPA Enterprise"),
];

/// Asks what is needed for a network not yet saved: `None` for a hidden one.
fn connect_dialog(page: &Rc<Page>, network: Option<WifiNetwork>) {
    let title = match &network {
        Some(network) => format!("Connect to {}", title(network)),
        None => "Hidden network".into(),
    };
    let dialog = adw::AlertDialog::new(Some(&title), None);
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    let name = adw::EntryRow::new();
    name.set_title("Network name");
    let security = adw::ComboRow::new();
    security.set_title("Security");
    security.set_model(Some(&gtk::StringList::new(&SECURITIES.map(|s| s.1))));
    let method = adw::ComboRow::new();
    method.set_title("Method");
    method.set_model(Some(&gtk::StringList::new(&[
        "PEAP (MSCHAPv2)",
        "TTLS (PAP)",
    ])));
    let identity = adw::EntryRow::new();
    identity.set_title("Identity");
    let password = adw::PasswordEntryRow::new();
    password.set_title("Password");
    let anonymous = adw::EntryRow::new();
    anonymous.set_title("Anonymous identity (optional)");
    let certificate = adw::ActionRow::new();
    certificate.set_title("CA certificate (optional)");
    certificate.set_use_markup(false);
    certificate.set_subtitle("Without one, another network of this name could learn the password");
    let choose = rows::button("Choose…", "Choose a CA certificate file");
    certificate.add_suffix(&choose);
    let file: Rc<RefCell<Option<String>>> = Rc::default();

    let fixed = network.as_ref().map(|n| n.security);
    if network.is_none() {
        list.append(&name);
        list.append(&security);
    }
    list.append(&method);
    list.append(&identity);
    list.append(&password);
    list.append(&anonymous);
    list.append(&certificate);
    dialog.set_extra_child(Some(&list));
    dialog.add_response("cancel", "Cancel");
    dialog.add_response("connect", "Connect");
    dialog.set_response_appearance("connect", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("connect"));
    dialog.set_close_response("cancel");

    let gather = {
        let (security, method, identity, password, anonymous, file) = (
            security.clone(),
            method.clone(),
            identity.clone(),
            password.clone(),
            anonymous.clone(),
            file.clone(),
        );
        Rc::new(move || {
            let kind = fixed.unwrap_or_else(|| {
                SECURITIES
                    .get(security.selected() as usize)
                    .map_or(Security::Wpa, |s| s.0)
            });
            let credentials = match kind {
                Security::Enterprise => Credentials::Enterprise {
                    method: if method.selected() == 0 {
                        EapMethod::Peap
                    } else {
                        EapMethod::Ttls
                    },
                    identity: identity.text().into(),
                    password: Secret::new(password.text().as_str()),
                    anonymous: anonymous.text().into(),
                    certificate: file.borrow().clone(),
                },
                kind if kind.needs_password() => {
                    Credentials::Password(Secret::new(password.text().as_str()))
                }
                _ => Credentials::None,
            };
            (kind, credentials)
        })
    };
    let check = {
        let (gather, name, dialog) = (gather.clone(), name.clone(), dialog.clone());
        let (method, identity, password, anonymous, certificate) = (
            method.clone(),
            identity.clone(),
            password.clone(),
            anonymous.clone(),
            certificate.clone(),
        );
        let hidden = network.is_none();
        Rc::new(move || {
            let (kind, credentials) = gather();
            let enterprise = kind == Security::Enterprise;
            for row in [
                method.upcast_ref::<gtk::Widget>(),
                identity.upcast_ref(),
                anonymous.upcast_ref(),
                certificate.upcast_ref(),
            ] {
                row.set_visible(enterprise);
            }
            password.set_visible(kind.needs_password() || enterprise);
            let ready = check_credentials(kind, &credentials).is_ok()
                && !(hidden && name.text().is_empty());
            dialog.set_response_enabled("connect", ready);
        })
    };
    for entry in [
        name.upcast_ref::<gtk::Editable>(),
        identity.upcast_ref(),
        password.upcast_ref(),
        anonymous.upcast_ref(),
    ] {
        let check = check.clone();
        entry.connect_changed(move |_| check());
    }
    for combo in [&security, &method] {
        let check = check.clone();
        combo.connect_selected_notify(move |_| check());
    }
    let (chosen, shown, over) = (file.clone(), certificate.clone(), page.widget.clone());
    choose.connect_clicked(move |_| {
        let (chosen, shown) = (chosen.clone(), shown.clone());
        let window = over.root().and_downcast::<gtk::Window>();
        gtk::FileDialog::new().open(
            window.as_ref(),
            gtk::gio::Cancellable::NONE,
            move |result| {
                if let Some(path) = result.ok().and_then(|f| f.path()) {
                    let path = path.to_string_lossy().into_owned();
                    shown.set_subtitle(&path);
                    chosen.replace(Some(path));
                }
            },
        );
    });
    check();
    for row in [&name, &identity, password.upcast_ref(), &anonymous] {
        row.set_activates_default(true);
    }

    let weak = Rc::downgrade(page);
    dialog.connect_response(Some("connect"), move |_, _| {
        let Some(page) = weak.upgrade() else { return };
        let (kind, credentials) = gather();
        let result = match &network {
            Some(network) => page.network.connect(network, &credentials),
            None => page
                .network
                .connect_hidden(&name.text(), kind, &credentials),
        };
        page.report(result);
    });
    dialog.present(Some(&page.widget));
}

fn list_of(text: &str) -> Vec<String> {
    text.split([',', ' '])
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The rows for one address family, and what they say.
fn family_rows(page: &adw::PreferencesPage, title: &str, ip: &Ip) -> impl Fn() -> Ip + use<> {
    let group = adw::PreferencesGroup::new();
    group.set_title(title);
    let how = adw::ComboRow::new();
    how.set_title("Address");
    const HOW: [Addressing; 3] = [
        Addressing::Automatic,
        Addressing::Manual,
        Addressing::Disabled,
    ];
    how.set_model(Some(&gtk::StringList::new(&[
        "Automatic",
        "Manual",
        "Disabled",
    ])));
    how.set_selected(HOW.iter().position(|h| *h == ip.how).unwrap_or(0) as u32);
    group.add(&how);
    let entry = |title: &str, text: &str| {
        let row = adw::EntryRow::new();
        row.set_title(title);
        row.set_text(text);
        group.add(&row);
        row
    };
    let addresses = entry("Addresses, as address/prefix", &ip.addresses.join(", "));
    let gateway = entry("Gateway", &ip.gateway);
    let dns = entry("DNS servers", &ip.dns.join(", "));
    let used = {
        let rows = [addresses.clone(), gateway.clone(), dns.clone()];
        let was_off = ip.how == Addressing::Disabled;
        move |how: &adw::ComboRow| {
            let off = how.selected() == 2;
            for row in &rows {
                row.set_visible(!off);
            }
            how.set_subtitle(if off && !was_off {
                "Apply removes its addresses, DNS servers and routes"
            } else {
                ""
            });
        }
    };
    used(&how);
    how.connect_selected_notify(used);
    page.add(&group);
    move || Ip {
        how: HOW[how.selected().min(2) as usize],
        addresses: list_of(&addresses.text()),
        gateway: gateway.text().trim().to_owned(),
        dns: list_of(&dns.text()),
    }
}

/// The settings of a saved connection.
fn details_dialog(page: &Rc<Page>, saved: &Saved) {
    let profile: &Profile = &saved.profile;
    let body = adw::PreferencesPage::new();
    let general = adw::PreferencesGroup::new();
    body.add(&general);
    let error = gtk::Label::new(None);
    error.set_wrap(true);
    error.add_css_class("error");
    error.set_visible(false);
    // A VPN's name is its own; a network's is the one in the air.
    let tunnel = matches!(saved.kind, SavedKind::WireGuard | SavedKind::Vpn(_));
    let name = adw::EntryRow::new();
    name.set_title("Name");
    name.set_text(&profile.id());
    name.set_visible(tunnel);
    general.add(&name);
    let auto = adw::SwitchRow::new();
    auto.set_title("Connect automatically");
    auto.set_active(profile.autoconnect());
    general.add(&auto);
    let metered = adw::ComboRow::new();
    metered.set_title("Metered");
    metered.set_model(Some(&gtk::StringList::new(&["Automatic", "Yes", "No"])));
    const METERED: [Metered; 3] = [Metered::Guess, Metered::Yes, Metered::No];
    metered.set_selected(
        METERED
            .iter()
            .position(|m| *m == profile.metered())
            .unwrap_or(0) as u32,
    );
    metered.set_visible(!tunnel);
    general.add(&metered);
    let has_mac = matches!(saved.kind, SavedKind::Wifi | SavedKind::Wired);
    let before = profile.mac();
    let mut macs: Vec<(Mac, &str)> = Mac::CHOICES.to_vec();
    if matches!(before, Mac::Other(_)) {
        macs.push((before.clone(), "Set by hand"));
    }
    let mac = adw::ComboRow::new();
    mac.set_title("Hardware address");
    super::whole_names(&mac);
    let labels: Vec<&str> = macs.iter().map(|m| m.1).collect();
    mac.set_model(Some(&gtk::StringList::new(&labels)));
    mac.set_selected(macs.iter().position(|m| m.0 == before).unwrap_or(0) as u32);
    mac.set_visible(has_mac);
    general.add(&mac);

    let addresses = (!matches!(saved.kind, SavedKind::Vpn(_))).then(|| {
        (
            family_rows(&body, "IPv4", &profile.ip(Family::V4)),
            family_rows(&body, "IPv6", &profile.ip(Family::V6)),
        )
    });
    // What the rows said at first: a family left alone keeps its method, which
    // may be one the rows cannot say.
    let before_ip = addresses.as_ref().map(|(v4, v6)| (v4(), v6()));
    let actions = adw::PreferencesGroup::new();
    // By the button, where it is seen.
    error.set_margin_bottom(12);
    actions.add(&error);
    let apply = gtk::Button::with_label("Apply");
    apply.add_css_class("suggested-action");
    apply.add_css_class("pill");
    let forget_word = if tunnel { "Delete" } else { "Forget" };
    let forget = gtk::Button::with_label(forget_word);
    forget.add_css_class("destructive-action");
    forget.add_css_class("pill");
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    buttons.set_halign(gtk::Align::Center);
    buttons.append(&forget);
    buttons.append(&apply);
    actions.add(&buttons);
    body.add(&actions);

    let dialog = rows::sheet(&page.widget, &saved.id, &body);
    let (active, was_metered) = (saved.active.is_some(), profile.metered());
    let before_name = profile.id();
    let (weak, path, sheet) = (Rc::downgrade(page), saved.path.clone(), dialog.clone());
    apply.connect_clicked(move |_| {
        let Some(page) = weak.upgrade() else { return };
        let (autoconnect, metered) = (
            auto.is_active(),
            METERED[metered.selected().min(2) as usize],
        );
        let mac = has_mac
            .then(|| macs.get(mac.selected() as usize).map(|m| m.0.clone()))
            .flatten();
        let ip = addresses
            .as_ref()
            .zip(before_ip.as_ref())
            .map(|((v4, v6), before)| {
                let (now4, now6) = (v4(), v6());
                (
                    (now4 != before.0).then_some(now4),
                    (now6 != before.1).then_some(now6),
                )
            });
        // Connecting by itself is about the next time only.
        let takes_connecting = metered != was_metered
            || mac.as_ref().is_some_and(|mac| *mac != before)
            || ip
                .as_ref()
                .is_some_and(|(v4, v6)| v4.is_some() || v6.is_some());
        let renamed = (tunnel && name.text() != before_name).then(|| name.text().to_string());
        let result = page
            .network
            .edit(&path, active && takes_connecting, move |profile| {
                if let Some(renamed) = &renamed {
                    profile.set_id(renamed)?;
                }
                profile.set_autoconnect(autoconnect);
                if !tunnel {
                    profile.set_metered(metered);
                }
                if let Some(mac) = &mac {
                    profile.set_mac(mac);
                }
                if let Some((v4, v6)) = &ip {
                    if let Some(v4) = v4 {
                        profile.set_ip(Family::V4, v4)?;
                    }
                    if let Some(v6) = v6 {
                        profile.set_ip(Family::V6, v6)?;
                    }
                    let off = |family| profile.ip(family).how == Addressing::Disabled;
                    if (v4.is_some() || v6.is_some()) && off(Family::V4) && off(Family::V6) {
                        return Err("With IPv4 and IPv6 both disabled nothing would connect".into());
                    }
                }
                Ok(())
            });
        match result {
            Ok(()) => {
                sheet.close();
            }
            Err(problem) => {
                error.set_label(&problem.to_string());
                error.set_visible(true);
            }
        }
    });
    let (weak, path, sheet, name) = (
        Rc::downgrade(page),
        saved.path.clone(),
        dialog,
        saved.id.clone(),
    );
    forget.connect_clicked(move |_| {
        let (weak, path, sheet) = (weak.clone(), path.clone(), sheet.clone());
        let Some(page) = weak.upgrade() else { return };
        rows::confirm(
            &page.widget,
            &format!("{forget_word} {name}?"),
            if tunnel {
                "Its settings and keys are removed from this computer."
            } else {
                "Its password and settings are removed from this computer."
            },
            forget_word,
            move || {
                if let Some(page) = weak.upgrade() {
                    sheet.close();
                    let result = page.network.forget(&path);
                    page.report(result);
                }
            },
        );
    });
}

/// Reads a WireGuard file the person chose.
fn read_wireguard(path: &std::path::Path) -> Result<wireguard::Import, String> {
    use std::io::Read as _;
    let failed = |error: std::io::Error| format!("The file could not be read: {error}");
    if !std::fs::metadata(path).map_err(failed)?.is_file() {
        return Err("That is not a file".into());
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .map_err(failed)?
        .take(wireguard::LARGEST as u64 + 1)
        .read_to_string(&mut text)
        .map_err(failed)?;
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    wireguard::parse(&name, &text)
}

fn import_dialog(page: &Rc<Page>) {
    let window = page.widget.root().and_downcast::<gtk::Window>();
    let weak = Rc::downgrade(page);
    gtk::FileDialog::new().open(
        window.as_ref(),
        gtk::gio::Cancellable::NONE,
        move |result| {
            let Some(page) = weak.upgrade() else { return };
            let Some(path) = result.ok().and_then(|f| f.path()) else {
                return;
            };
            match read_wireguard(&path) {
                Ok(import) => {
                    let result = page.network.import(&import);
                    page.report(result);
                    if !import.ignored.is_empty() {
                        page.said.replace(Some((
                            "Imported, but not everything in the file",
                            format!("Left out: {}", import.ignored.join(", ")),
                        )));
                        page.refresh();
                    }
                }
                Err(problem) => {
                    page.said.replace(Some((FAILED, problem)));
                    page.refresh();
                }
            }
        },
    );
}

/// Asks, over the page, for what NetworkManager needs while this window is
/// being looked at. Otherwise it goes on to the shell.
fn answer_secrets(
    network: &Network,
    over: &adw::PreferencesPage,
) -> halfling_services::Subscription {
    let (can_ask, seen) = (rows::can_ask(over), over.downgrade());
    network.serve_secrets("dev.halfling.Settings", move || {
        let window = seen
            .upgrade()
            .and_then(|page| page.root().and_downcast::<gtk::Window>());
        can_ask() && window.is_some_and(|window| window.is_active())
    });
    let (service, over) = (network.clone(), over.downgrade());
    let asking = rows::Asking::default();
    network.subscribe_secrets(move |requests| {
        let Some(over) = over.upgrade() else { return };
        let first = requests.first();
        let (service, id) = (service.clone(), first.map_or(0, |r| r.id));
        let question = first.map(|r| (id, Question::secret(r)));
        asking.show(&over, question, move |choice, typed| {
            let typed = typed.filter(|t| choice == prompt::YES && !t.is_empty());
            if choice == prompt::NO || typed.is_some() {
                service.answer_secret(id, typed);
            }
        });
    })
}

pub fn build() -> View {
    let widget = adw::PreferencesPage::new();
    let network = Network::new();
    network.watch_details();

    let weak: Rc<RefCell<std::rc::Weak<Page>>> = Rc::default();
    let to = |run: fn(&Rc<Page>, &str, &'static str)| {
        let weak = weak.clone();
        move |key: &str, id: &'static str| {
            let page = weak.borrow().upgrade();
            if let Some(page) = page {
                run(&page, key, id);
            }
        }
    };
    let message = Lines::new(
        &widget,
        "",
        false,
        to(|page, _, id| {
            if id == "cancel" {
                page.network.cancel_connect();
            } else {
                page.said.replace(None);
                page.network.dismiss_error();
            }
            page.refresh();
        }),
    );
    let top = adw::PreferencesGroup::new();
    widget.add(&top);
    let airplane = adw::SwitchRow::new();
    airplane.set_title("Airplane mode");
    airplane.set_use_markup(false);
    airplane.set_visible(false);
    top.add(&airplane);
    let radio = adw::SwitchRow::new();
    radio.set_title("Wi-Fi");
    top.add(&radio);
    let wifi = Lines::new(&widget, "Networks", false, to(Page::press_wifi));
    let rescan = gtk::Button::with_label("Rescan");
    wifi.group.set_header_suffix(Some(&rescan));
    let hidden = adw::ActionRow::new();
    hidden.set_title("Connect to a hidden network");
    let join = rows::button("Connect…", "Connect to a hidden network");
    hidden.add_suffix(&join);
    top.add(&hidden);
    let connection = Lines::new(&widget, "This Wi-Fi connection", false, |_, _| {});
    let hotspot = Lines::new(&widget, "Hotspot", false, to(hotspot::press));
    let wired = Lines::new(&widget, "Wired", false, to(Page::press_saved));
    let vpn = Lines::new(&widget, "VPN", false, to(Page::press_saved));
    let more = adw::PreferencesGroup::new();
    more.set_description(Some(
        "WireGuard connections can be imported from a file. Other kinds of VPN cannot be made \
         here yet; those made with other tools are listed above.",
    ));
    let import = adw::ActionRow::new();
    import.set_title("Import a WireGuard file");
    let pick = rows::button("Import…", "Import a WireGuard file");
    import.add_suffix(&pick);
    more.add(&import);
    widget.add(&more);

    let page = Rc::new(Page {
        network: network.clone(),
        widget: widget.clone(),
        message,
        radio,
        airplane,
        switch: Airplane::new(halfling_config::Paths::from_env().state.as_deref(), false),
        hotspot,
        hidden,
        rescan,
        wifi,
        connection,
        wired,
        vpn,
        syncing: Default::default(),
        said: RefCell::default(),
        snapshot: RefCell::default(),
    });
    weak.replace(Rc::downgrade(&page));

    let held = Rc::downgrade(&page);
    page.radio.connect_active_notify(move |row| {
        let Some(page) = held.upgrade() else { return };
        if !page.syncing.get() {
            let result = page.network.set_wifi_enabled(row.is_active());
            let held = Rc::downgrade(&page);
            gtk::glib::idle_add_local_once(move || {
                if let Some(page) = held.upgrade() {
                    page.report(result);
                }
            });
        }
    });
    let held = Rc::downgrade(&page);
    page.airplane.connect_active_notify(move |row| {
        let Some(page) = held.upgrade() else { return };
        if !page.syncing.get() {
            let (service, on) = (page.switch.clone(), row.is_active());
            // The state that comes of it sets the row again.
            gtk::glib::idle_add_local_once(move || service.set(on));
        }
    });
    let held = Rc::downgrade(&page);
    let flying = page.switch.subscribe(move |state| {
        if let Some(page) = held.upgrade() {
            page.show_airplane(state);
        }
    });
    page.show_airplane(&page.switch.state());
    let service = network.clone();
    page.rescan.connect_clicked(move |_| service.scan());
    let held = Rc::downgrade(&page);
    join.connect_clicked(move |_| {
        if let Some(page) = held.upgrade() {
            connect_dialog(&page, None);
        }
    });
    let held = Rc::downgrade(&page);
    pick.connect_clicked(move |_| {
        if let Some(page) = held.upgrade() {
            import_dialog(&page);
        }
    });
    // Look again whenever the page is come to.
    let service = network.clone();
    widget.connect_map(move |_| service.scan());
    // And from time to time while it is looked at.
    let (service, seen) = (network.clone(), widget.downgrade());
    gtk::glib::timeout_add_seconds_local(20, move || {
        let Some(page) = seen.upgrade() else {
            return gtk::glib::ControlFlow::Break;
        };
        if page.is_mapped() && service.details().attempt == Attempt::None {
            service.scan();
        }
        gtk::glib::ControlFlow::Continue
    });

    page.refresh();
    let held = page.clone();
    let subscription = network.subscribe_details(move |snapshot| held.show(snapshot));
    let secrets = answer_secrets(&network, &widget);
    let mut view = View::new(&widget);
    view.no_reset = true;
    view.keep((page, subscription, secrets, flying));
    view
}
