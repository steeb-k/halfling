//! The Bluetooth adapter and its devices.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use halfling_screen::prompt::{self, Question};
use halfling_services::bluetooth::{Adapter, Bluetooth, Device, Snapshot};

use super::View;
use super::rows::{self, Line, Lines, said};

/// How long the computer can be left findable, in seconds; 0 is for good.
const TIMEOUTS: [(u32, &str); 4] = [
    (60, "1 minute"),
    (180, "3 minutes"),
    (600, "10 minutes"),
    (0, "Until turned off"),
];

struct Page {
    service: Bluetooth,
    widget: adw::PreferencesPage,
    message: Lines,
    adapter: adw::PreferencesGroup,
    power: adw::SwitchRow,
    findable: adw::SwitchRow,
    timeout: adw::ComboRow,
    name: adw::EntryRow,
    paired: Lines,
    found: Lines,
    scan: gtk::Button,
    unnamed: Cell<bool>,
    syncing: Cell<bool>,
    snapshot: RefCell<Snapshot>,
}

fn icon(device: &Device) -> &'static str {
    match device.icon.as_str() {
        "input-mouse" => "input-mouse-symbolic",
        "input-keyboard" => "input-keyboard-symbolic",
        "input-gaming" => "input-gaming-symbolic",
        "audio-headset" | "audio-headphones" => "audio-headphones-symbolic",
        "audio-card" => "audio-speakers-symbolic",
        "phone" => "phone-symbolic",
        "computer" => "computer-symbolic",
        _ => "bluetooth-active-symbolic",
    }
}

impl Page {
    fn adapter_of(&self) -> Option<Adapter> {
        self.snapshot.borrow().adapters.first().cloned()
    }

    fn device(&self, path: &str) -> Option<Device> {
        self.snapshot
            .borrow()
            .devices
            .iter()
            .find(|d| d.path == path)
            .cloned()
    }

    fn show(&self, snapshot: &Snapshot) {
        self.snapshot.replace(snapshot.clone());
        let adapter = snapshot.adapters.first();
        let mut messages = Vec::new();
        if !snapshot.running {
            messages.push(said(
                "Bluetooth is not available",
                "The Bluetooth service is not running. It is off on computers without an adapter.",
            ));
        } else if adapter.is_none() {
            messages.push(said(
                "No Bluetooth adapter",
                "None was found. It may be switched off by a key, a switch or the firmware.",
            ));
        }
        if let Some(path) = &snapshot.pairing {
            messages.push(Line {
                title: format!("Pairing with {}…", self.service.device_name(path)),
                buttons: vec![("cancel", "Cancel")],
                ..Line::default()
            });
        }
        if let Some(error) = &snapshot.error {
            messages.push(Line {
                title: "That did not work".into(),
                subtitle: error.clone(),
                buttons: vec![("dismiss", "Dismiss")],
                ..Line::default()
            });
        }
        self.message.show(messages);

        self.syncing.set(true);
        self.adapter.set_visible(adapter.is_some());
        if let Some(adapter) = adapter {
            self.power.set_active(adapter.powered);
            self.findable.set_sensitive(adapter.powered);
            self.findable
                .set_active(adapter.powered && adapter.discoverable);
            self.findable.set_subtitle(if adapter.discoverable {
                "Other devices can find this computer"
            } else {
                ""
            });
            let at = TIMEOUTS
                .iter()
                .position(|t| t.0 == adapter.discoverable_timeout);
            self.timeout
                .set_selected(at.map_or(gtk::INVALID_LIST_POSITION, |at| at as u32));
            // Not while it is being typed in.
            if self.name.delegate().is_none_or(|d| !d.has_focus())
                && self.name.text() != adapter.name
            {
                self.name.set_show_apply_button(false);
                self.name.set_text(&adapter.name);
                self.name.set_show_apply_button(true);
            }
        }
        self.syncing.set(false);

        let on = adapter.is_some_and(|a| a.powered);
        let mine = |d: &&Device| adapter.is_some_and(|a| a.path == d.adapter);
        let busy = |d: &Device| snapshot.busy.contains(&d.path);
        self.paired.show(
            snapshot
                .devices
                .iter()
                .filter(mine)
                .filter(|d| d.paired)
                .map(|d| {
                    let mut about = vec![if d.connected {
                        "Connected".to_owned()
                    } else {
                        "Not connected".to_owned()
                    }];
                    if let Some(level) = d.battery {
                        about.push(format!("Battery {level}%"));
                    }
                    let mut buttons = Vec::new();
                    if on && !busy(d) {
                        buttons.push(if d.connected {
                            ("disconnect", "Disconnect")
                        } else {
                            ("connect", "Connect")
                        });
                    }
                    buttons.push(("details", "Details"));
                    Line {
                        key: d.path.clone(),
                        icon: icon(d),
                        title: d.alias.clone(),
                        subtitle: about.join(" · "),
                        buttons,
                    }
                })
                .collect(),
        );
        let scanning = adapter.is_some_and(|a| a.discovering);
        self.found.group.set_visible(on);
        self.scan.set_label(if scanning { "Stop" } else { "Scan" });
        self.found.group.set_description(Some(if scanning {
            "Looking. Put the other device into pairing mode."
        } else {
            "Press Scan, then put the other device into pairing mode."
        }));
        let (named, unnamed): (Vec<&Device>, Vec<&Device>) = snapshot
            .devices
            .iter()
            .filter(mine)
            .filter(|d| !d.paired)
            .partition(|d| d.named);
        let line = |d: &&Device| Line {
            key: d.path.clone(),
            icon: icon(d),
            title: d.alias.clone(),
            subtitle: if d.named {
                String::new()
            } else {
                "No name".into()
            },
            buttons: if snapshot.pairing.is_none() {
                vec![("pair", "Pair")]
            } else {
                Vec::new()
            },
        };
        let mut lines: Vec<Line> = named.iter().map(line).collect();
        if !unnamed.is_empty() {
            let open = self.unnamed.get();
            lines.push(Line {
                title: format!("Devices without a name: {}", unnamed.len()),
                buttons: vec![("unnamed", if open { "Hide" } else { "Show" })],
                ..Line::default()
            });
            if open {
                lines.extend(unnamed.iter().map(line));
            }
        }
        self.found.show(if on { lines } else { Vec::new() });
    }

    fn refresh(&self) {
        let snapshot = self.service.details();
        self.show(&snapshot);
    }

    fn press(self: &Rc<Self>, path: &str, id: &str) {
        match id {
            "connect" => self.service.connect_device(path, true),
            "disconnect" => self.service.connect_device(path, false),
            "pair" => self.service.pair(path),
            "cancel" => self.service.cancel_pairing(),
            "dismiss" => self.service.dismiss_error(),
            "unnamed" => self.unnamed.set(!self.unnamed.get()),
            "details" => {
                if let Some(device) = self.device(path) {
                    details_dialog(self, &device);
                }
                return;
            }
            _ => {}
        }
        self.refresh();
    }
}

fn details_dialog(page: &Rc<Page>, device: &Device) {
    let body = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::new();
    body.add(&group);
    let name = adw::EntryRow::new();
    name.set_title("Name");
    name.set_text(&device.alias);
    name.set_show_apply_button(true);
    group.add(&name);
    let trusted = adw::SwitchRow::new();
    trusted.set_title("Trusted");
    trusted.set_subtitle("May connect by itself without asking");
    trusted.set_active(device.trusted);
    group.add(&trusted);
    let address = adw::ActionRow::new();
    address.set_title("Address");
    address.set_subtitle(&device.address);
    address.add_css_class("property");
    group.add(&address);
    let actions = adw::PreferencesGroup::new();
    let forget = gtk::Button::with_label("Forget");
    forget.add_css_class("destructive-action");
    forget.add_css_class("pill");
    forget.set_halign(gtk::Align::Center);
    actions.add(&forget);
    body.add(&actions);
    let dialog = rows::sheet(&page.widget, &device.alias, &body);

    let (service, path) = (page.service.clone(), device.path.clone());
    name.connect_apply(move |row| service.rename(&path, &row.text()));
    let (service, path) = (page.service.clone(), device.path.clone());
    trusted.connect_active_notify(move |row| service.set_trusted(&path, row.is_active()));
    let (weak, device) = (Rc::downgrade(page), device.clone());
    forget.connect_clicked(move |_| {
        let Some(page) = weak.upgrade() else { return };
        let (service, device, dialog) = (page.service.clone(), device.clone(), dialog.clone());
        rows::confirm(
            &page.widget,
            &format!("Forget {}?", device.alias),
            "It has to be paired again before it can be used.",
            "Forget",
            move || {
                dialog.close();
                service.forget(&device.adapter, &device.path);
            },
        );
    });
}

pub fn build() -> View {
    let widget = adw::PreferencesPage::new();
    let service = Bluetooth::new();
    service.watch_details();
    let weak: Rc<RefCell<std::rc::Weak<Page>>> = Rc::default();
    let to = || {
        let weak = weak.clone();
        move |key: &str, id: &'static str| {
            let page = weak.borrow().upgrade();
            if let Some(page) = page {
                page.press(key, id);
            }
        }
    };
    let message = Lines::new(&widget, "", false, to());
    let adapter = adw::PreferencesGroup::new();
    widget.add(&adapter);
    let power = adw::SwitchRow::new();
    power.set_title("Bluetooth");
    adapter.add(&power);
    let findable = adw::SwitchRow::new();
    findable.set_title("Visible to other devices");
    adapter.add(&findable);
    let timeout = adw::ComboRow::new();
    timeout.set_title("Stay visible for");
    timeout.set_model(Some(&gtk::StringList::new(&TIMEOUTS.map(|t| t.1))));
    adapter.add(&timeout);
    let name = adw::EntryRow::new();
    name.set_title("This computer's Bluetooth name");
    name.set_show_apply_button(true);
    adapter.add(&name);
    let paired = Lines::new(&widget, "Paired devices", false, to());
    let found = Lines::new(&widget, "Add a device", true, to());
    let scan = gtk::Button::with_label("Scan");
    found.group.set_header_suffix(Some(&scan));

    let page = Rc::new(Page {
        service: service.clone(),
        widget: widget.clone(),
        message,
        adapter,
        power,
        findable,
        timeout,
        name,
        paired,
        found,
        scan,
        unnamed: Cell::default(),
        syncing: Cell::default(),
        snapshot: RefCell::default(),
    });
    weak.replace(Rc::downgrade(&page));

    // Each control tells the service; the page is redrawn when it answers.
    let change = |page: &Rc<Page>, run: &dyn Fn(&Page, &Adapter)| {
        if !page.syncing.get()
            && let Some(adapter) = page.adapter_of()
        {
            run(page, &adapter);
        }
    };
    let held = Rc::downgrade(&page);
    page.power.connect_active_notify(move |row| {
        if let Some(page) = held.upgrade() {
            change(&page, &|page, a| {
                page.service.set_adapter_powered(&a.path, row.is_active());
            });
        }
    });
    let held = Rc::downgrade(&page);
    page.findable.connect_active_notify(move |row| {
        if let Some(page) = held.upgrade() {
            change(&page, &|page, a| {
                page.service.set_discoverable(&a.path, row.is_active());
            });
        }
    });
    let held = Rc::downgrade(&page);
    page.timeout.connect_selected_notify(move |row| {
        if let (Some(page), Some(timeout)) = (held.upgrade(), TIMEOUTS.get(row.selected() as usize))
        {
            change(&page, &|page, a| {
                page.service.set_discoverable_timeout(&a.path, timeout.0);
            });
        }
    });
    let held = Rc::downgrade(&page);
    page.name.connect_apply(move |row| {
        if let Some(page) = held.upgrade() {
            change(&page, &|page, a| {
                page.service.set_adapter_name(&a.path, &row.text());
            });
        }
    });
    let held = Rc::downgrade(&page);
    page.scan.connect_clicked(move |_| {
        if let Some(page) = held.upgrade()
            && let Some(adapter) = page.adapter_of()
        {
            page.service.discover(&adapter.path, !adapter.discovering);
        }
    });
    // Looking costs power and air; not once the page is left.
    let held = Rc::downgrade(&page);
    widget.connect_unmap(move |_| {
        if let Some(page) = held.upgrade()
            && let Some(adapter) = page.adapter_of()
            && adapter.discovering
        {
            page.service.discover(&adapter.path, false);
        }
    });

    page.refresh();
    let held = page.clone();
    let subscription = service.subscribe_details(move |snapshot| held.show(snapshot));

    // What the pairings begun here ask. Those begun elsewhere are the shell's.
    let seen = widget.downgrade();
    service.serve_pairing(false, move || {
        seen.upgrade().is_some_and(|page| page.is_mapped())
    });
    let asking = rows::Asking::default();
    let (held, over) = (service.clone(), widget.downgrade());
    let pairing = service.subscribe_pairing(move |requests| {
        let Some(over) = over.upgrade() else { return };
        let Some(request) = requests.first().cloned() else {
            asking.show(&over, None, |_, _| {});
            return;
        };
        let question = Question::pairing(&request, &held.device_name(&request.device));
        let service = held.clone();
        asking.show(
            &over,
            Some(question),
            move |choice, typed| match prompt::pairing_answer(&request, choice, typed) {
                Some(answer) => {
                    if let Err(error) = service.answer_pairing(request.id, answer) {
                        log::warn!("pairing answer refused: {error}");
                    }
                }
                None => service.cancel_pairing(),
            },
        );
    });

    let mut view = View::new(&widget);
    view.reset = Some(rows::nothing_to_reset(&widget));
    view.keep((page, subscription, pairing));
    view
}
