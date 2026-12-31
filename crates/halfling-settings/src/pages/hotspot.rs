//! The Network page's hotspot: its rows, its settings, and how to join it.

use std::rc::Rc;

use adw::prelude::*;
use halfling_services::Secret;
use halfling_services::network::Details;
use halfling_services::network::hotspot::{self, Band, Plan, Settings};

use super::network::Page;
use super::rows::{self, Line};

/// The hotspot's rows.
pub fn lines(details: &Details) -> Vec<Line> {
    if !details.available || !details.wifi_present {
        return Vec::new();
    }
    let on = details.wifi_enabled && details.wifi_allowed;
    let saved = details.hotspot.as_ref();
    let running = saved.is_some_and(|saved| saved.active.is_some());
    let mut buttons = Vec::new();
    let subtitle = match (saved, hotspot::plan(&details.radios)) {
        (Some(saved), _) if running => {
            buttons.push(("hotspot-stop", "Stop"));
            format!("On, as {}", saved.name)
        }
        (_, Plan::Impossible(why)) => why.to_owned(),
        _ if !on => "Turn Wi-Fi on to use it".to_owned(),
        (Some(saved), _) => {
            buttons.push(("hotspot-start", "Start"));
            buttons.push(("hotspot-edit", "Set up…"));
            format!("Off · {}", saved.name)
        }
        (None, _) => {
            buttons.push(("hotspot-edit", "Set up…"));
            "Share this computer's connection over Wi-Fi".to_owned()
        }
    };
    let mut lines = vec![Line {
        key: "hotspot".into(),
        title: "Wi-Fi hotspot".into(),
        subtitle,
        buttons,
        ..Line::default()
    }];
    if saved.is_some() {
        lines.push(Line {
            key: "password".into(),
            title: "Password and QR code".into(),
            subtitle: "For joining with another device".into(),
            buttons: vec![("hotspot-show", "Show")],
            ..Line::default()
        });
    }
    if let Some(interface) = hotspot::firewalled(&details.radios) {
        lines.push(Line {
            key: "firewall".into(),
            title: "The firewall stops those who join".into(),
            subtitle: format!(
                "They get no address, as DHCP and DNS are closed on {interface}. To open them, \
                 add this to the NixOS configuration: \
                 programs.halfling.hotspot.interfaces = [ \"{interface}\" ];"
            ),
            ..Line::default()
        });
    }
    lines
}

/// Starts it, after asking where that leaves a network.
fn start(page: &Rc<Page>, settings: Settings) {
    let radios = page.snapshot.borrow().details.radios.clone();
    match hotspot::plan(&radios) {
        Plan::Impossible(why) => page.report::<()>(Err(halfling_services::Error::Unavailable(why))),
        Plan::Start {
            device,
            disconnects: None,
        } => {
            let result = page.network.start_hotspot(&device, &settings);
            page.report(result);
        }
        Plan::Start {
            device,
            disconnects: Some(network),
        } => {
            let weak = Rc::downgrade(page);
            rows::confirm(
                &page.widget,
                "Start the hotspot?",
                &format!("This computer's Wi-Fi leaves {network} while the hotspot runs."),
                "Start",
                move || {
                    if let Some(page) = weak.upgrade() {
                        let result = page.network.start_hotspot(&device, &settings);
                        page.report(result);
                    }
                },
            );
        }
    }
}

pub fn press(page: &Rc<Page>, _key: &str, id: &'static str) {
    let details = page.snapshot.borrow().details.clone();
    let saved = details.hotspot.clone();
    match (id, saved) {
        ("hotspot-edit", _) => edit(page, &details),
        ("hotspot-start", Some(saved)) => start(
            page,
            Settings {
                name: saved.name,
                password: None,
                band: saved.band,
            },
        ),
        ("hotspot-stop", Some(saved)) => {
            if let Some(active) = saved.active {
                let result = page.network.deactivate(&active);
                page.report(result);
            }
        }
        ("hotspot-show", Some(saved)) => {
            let weak = Rc::downgrade(page);
            let name = saved.name;
            let asked = page.network.password(&saved.connection, move |found| {
                let Some(page) = weak.upgrade() else { return };
                match found {
                    Ok(password) => show(&page.widget, &name, &password),
                    Err(why) => {
                        page.report::<()>(Err(halfling_services::Error::Invalid(why)));
                    }
                }
            });
            if asked.is_err() {
                page.report(asked);
            }
        }
        _ => {}
    }
}

/// The dialog for its name, password and band.
fn edit(page: &Rc<Page>, details: &Details) {
    let saved = details.hotspot.as_ref();
    let dialog = adw::AlertDialog::new(Some("Wi-Fi hotspot"), None);
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    let name = adw::EntryRow::new();
    name.set_title("Network name");
    let host = gtk::glib::host_name();
    let mut first = saved.map_or_else(|| host.to_string(), |saved| saved.name.clone());
    while first.len() > 32 {
        first.pop();
    }
    name.set_text(&first);
    list.append(&name);
    let password = adw::PasswordEntryRow::new();
    password.set_title(if saved.is_some() {
        "New password (empty keeps it)"
    } else {
        "Password"
    });
    if saved.is_none()
        && let Some(made) = hotspot::generate_password()
    {
        password.set_text(made.expose());
    }
    list.append(&password);
    // Only where there is something to choose.
    let both = details
        .radios
        .iter()
        .any(|radio| radio.access_point && radio.two && radio.five);
    let band = adw::ComboRow::new();
    band.set_title("Band");
    band.set_model(Some(&gtk::StringList::new(&[
        "Automatic",
        "2.4 GHz",
        "5 GHz",
    ])));
    const BANDS: [Band; 3] = [Band::Automatic, Band::TwoGhz, Band::FiveGhz];
    let before = saved.map_or(Band::Automatic, |saved| saved.band);
    band.set_selected(BANDS.iter().position(|b| *b == before).unwrap_or(0) as u32);
    band.set_visible(both);
    list.append(&band);
    dialog.set_extra_child(Some(&list));
    dialog.add_response("cancel", "Cancel");
    dialog.add_response("start", "Start");
    dialog.set_response_appearance("start", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("start"));
    dialog.set_close_response("cancel");

    let gather = {
        let (name, password, band) = (name.clone(), password.clone(), band.clone());
        Rc::new(move || {
            let typed = password.text();
            Settings {
                name: name.text().into(),
                password: (!typed.is_empty()).then(|| Secret::new(typed.as_str())),
                band: BANDS[band.selected().min(2) as usize],
            }
        })
    };
    let known = saved.is_some();
    let check = {
        let (gather, dialog) = (gather.clone(), dialog.clone());
        Rc::new(move || {
            dialog.set_response_enabled("start", hotspot::check(&gather(), known).is_ok());
        })
    };
    for entry in [name.upcast_ref::<gtk::Editable>(), password.upcast_ref()] {
        let check = check.clone();
        entry.connect_changed(move |_| check());
    }
    check();
    name.set_activates_default(true);
    password.set_activates_default(true);
    let weak = Rc::downgrade(page);
    dialog.connect_response(Some("start"), move |_, _| {
        if let Some(page) = weak.upgrade() {
            start(&page, gather());
        }
    });
    dialog.present(Some(&page.widget));
}

/// The code drawn black on white, whatever the style, with its margin.
fn code(text: &Secret) -> Option<gtk::DrawingArea> {
    let code = qrcode::QrCode::new(text.expose()).ok()?;
    let width = code.width();
    let colors = code.to_colors();
    let area = gtk::DrawingArea::new();
    area.set_content_width(208);
    area.set_content_height(208);
    area.set_halign(gtk::Align::Center);
    area.update_property(&[gtk::accessible::Property::Label("QR code for joining")]);
    area.set_accessible_role(gtk::AccessibleRole::Img);
    area.set_draw_func(move |_, cairo, size, high| {
        // Four modules of white all round, as readers want.
        let module = f64::from(size / (width as i32 + 8)).max(1.0);
        let side = module * (width + 8) as f64;
        cairo.translate(
            ((f64::from(size) - side) / 2.0).floor(),
            ((f64::from(high) - side) / 2.0).floor(),
        );
        cairo.set_source_rgb(1.0, 1.0, 1.0);
        cairo.rectangle(0.0, 0.0, side, side);
        let _ = cairo.fill();
        cairo.set_source_rgb(0.0, 0.0, 0.0);
        for (at, color) in colors.iter().enumerate() {
            if *color == qrcode::Color::Dark {
                let (x, y) = (at % width + 4, at / width + 4);
                cairo.rectangle(x as f64 * module, y as f64 * module, module, module);
            }
        }
        let _ = cairo.fill();
    });
    Some(area)
}

/// The name, the password and the code, on request.
fn show(over: &adw::PreferencesPage, name: &str, password: &Secret) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    body.set_margin_top(6);
    body.set_margin_bottom(12);
    body.set_margin_start(12);
    body.set_margin_end(12);
    for text in [
        format!("Network: {name}"),
        format!("Password: {}", password.expose()),
    ] {
        let label = gtk::Label::new(Some(&text));
        label.set_wrap(true);
        label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_max_width_chars(30);
        body.append(&label);
    }
    if let Some(area) = code(&hotspot::qr_text(name, password)) {
        body.append(&area);
    }
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_propagate_natural_height(true);
    scroller.set_child(Some(&body));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&scroller));
    let dialog = adw::Dialog::new();
    dialog.set_title("Join the hotspot");
    dialog.set_content_width(360);
    dialog.set_child(Some(&view));
    dialog.present(Some(over));
}
