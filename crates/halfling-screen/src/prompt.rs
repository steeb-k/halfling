//! A question put to the person at the machine, and how it is drawn: the
//! password a network wants, what a Bluetooth pairing asks, what to do about
//! the power button. The shell and the settings application show the same.

use std::rc::Rc;

use adw::prelude::*;
use halfling_services::Secret;
use halfling_services::bluetooth::{Answer, Ask, PairingRequest};
use halfling_services::network::{SecretKind, SecretRequest, visible_name};

/// The choice that goes on, and the one that does not.
pub const YES: &str = "yes";
pub const NO: &str = "no";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    None,
    Password,
    Text,
    Digits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Plain,
    Suggested,
    Destructive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub id: &'static str,
    pub label: &'static str,
    pub look: Look,
}

pub const fn choice(id: &'static str, label: &'static str, look: Look) -> Choice {
    Choice { id, label, look }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub title: String,
    pub body: String,
    /// Digits to read, shown large.
    pub code: Option<String>,
    pub input: Input,
    pub choices: Vec<Choice>,
}

impl Question {
    fn of(title: String, body: String, input: Input, yes: &'static str) -> Self {
        Self {
            title,
            body,
            code: None,
            input,
            choices: vec![
                choice(NO, "Cancel", Look::Plain),
                choice(YES, yes, Look::Suggested),
            ],
        }
    }

    /// For joining the network called `name`, with what was wrong with the
    /// password typed before.
    pub fn password(name: &str, problem: Option<&str>) -> Self {
        let body = match problem {
            Some(problem) => format!("{problem}."),
            None => "Enter the network's password.".into(),
        };
        Self::of(visible_name(name).into(), body, Input::Password, "Connect")
    }

    /// For what NetworkManager wants typed.
    pub fn secret(request: &SecretRequest) -> Self {
        let body = match &request.kind {
            SecretKind::Wifi => "Enter the network's password.".into(),
            SecretKind::Enterprise(identity) => format!("Enter the password for {identity}."),
            SecretKind::WireGuard => "Enter the connection's private key.".into(),
        };
        let body = if request.retry {
            format!("What was saved or typed was not accepted. {body}")
        } else {
            body
        };
        let name = visible_name(&request.name).into();
        Self::of(name, body, Input::Password, "Connect")
    }

    /// For what BlueZ wants of a pairing with the device called `name`.
    pub fn pairing(request: &PairingRequest, name: &str) -> Self {
        let title = format!("Bluetooth: {name}");
        let mut question = match &request.ask {
            Ask::Confirm(passkey) => {
                let mut q = Self::of(
                    title,
                    "Does the device show this number?".into(),
                    Input::None,
                    "Yes, pair",
                );
                q.code = Some(format!("{passkey:06}"));
                q
            }
            Ask::Authorize => Self::of(
                title,
                "Allow this device to pair?".into(),
                Input::None,
                "Allow",
            ),
            Ask::Service(_) => Self::of(
                title,
                "Allow this device to connect?".into(),
                Input::None,
                "Allow",
            ),
            Ask::PinCode => Self::of(
                title,
                "Enter the device's PIN. It is often 0000 or 1234.".into(),
                Input::Text,
                "Pair",
            ),
            Ask::Passkey => Self::of(
                title,
                "Enter the number the device shows.".into(),
                Input::Digits,
                "Pair",
            ),
            Ask::ShowPin(pin) => {
                let mut q = Self::of(
                    title,
                    "Type this on the device and press Enter.".into(),
                    Input::None,
                    "",
                );
                q.code = Some(pin.clone());
                q.choices.truncate(1);
                q
            }
            Ask::ShowPasskey(passkey, entered) => {
                let mut q = Self::of(
                    title,
                    format!("Type this on the device and press Enter. {entered} of 6 typed."),
                    Input::None,
                    "",
                );
                q.code = Some(format!("{passkey:06}"));
                q.choices.truncate(1);
                q
            }
        };
        if matches!(request.ask, Ask::Confirm(_)) {
            question.choices[0].label = "No";
        }
        question
    }
}

/// What a choice on a pairing question says to BlueZ; `None` for calling off
/// what was only shown.
pub fn pairing_answer(request: &PairingRequest, id: &str, typed: Option<Secret>) -> Option<Answer> {
    if request.ask.is_display() {
        return None;
    }
    Some(match (id, typed) {
        (YES, Some(text)) if request.ask.takes_text() => Answer::Typed(text),
        (YES, _) => Answer::Yes,
        _ => Answer::No,
    })
}

/// The question as widgets. `chosen` is given the choice and what was typed,
/// which goes nowhere else.
pub fn card(
    question: &Question,
    chosen: impl Fn(&'static str, Option<Secret>) + 'static,
) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.add_css_class("halfling-question");
    let label = |text: &str, class: &str| {
        let label = gtk::Label::new(Some(text));
        label.set_wrap(true);
        label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_max_width_chars(30);
        label.set_xalign(0.0);
        if !class.is_empty() {
            label.add_css_class(class);
        }
        card.append(&label);
        label
    };
    label(&question.title, "heading");
    if !question.body.is_empty() {
        label(&question.body, "");
    }
    if let Some(code) = &question.code {
        let code = label(code, "title-1");
        code.add_css_class("numeric");
        code.set_xalign(0.5);
    }
    let entry: Option<gtk::Editable> = match question.input {
        Input::None => None,
        Input::Password => {
            let entry = gtk::PasswordEntry::new();
            entry.set_show_peek_icon(true);
            Some(entry.upcast())
        }
        Input::Text | Input::Digits => {
            let entry = gtk::Entry::new();
            if question.input == Input::Digits {
                entry.set_input_purpose(gtk::InputPurpose::Digits);
            }
            Some(entry.upcast())
        }
    };
    if let Some(entry) = &entry {
        entry.set_height_request(44);
        entry.update_property(&[gtk::accessible::Property::Label(&question.title)]);
        card.append(entry);
    }
    let chosen = Rc::new(chosen);
    let buttons = gtk::Box::new(
        if question.choices.len() > 2 {
            gtk::Orientation::Vertical
        } else {
            gtk::Orientation::Horizontal
        },
        6,
    );
    buttons.set_homogeneous(question.choices.len() <= 2);
    let mut suggested = None;
    for one in &question.choices {
        let button = gtk::Button::with_label(one.label);
        button.set_height_request(44);
        button.set_hexpand(true);
        match one.look {
            Look::Plain => {}
            Look::Suggested => button.add_css_class("suggested-action"),
            Look::Destructive => button.add_css_class("destructive-action"),
        }
        let (chosen, entry, id) = (chosen.clone(), entry.clone(), one.id);
        button.connect_clicked(move |_| {
            chosen(id, entry.as_ref().map(|e| Secret::new(e.text().as_str())));
        });
        if one.look == Look::Suggested {
            suggested = Some(button.clone());
        }
        buttons.append(&button);
    }
    card.append(&buttons);
    if let (Some(entry), Some(button)) = (entry, suggested) {
        let press = move || {
            button.emit_clicked();
        };
        if let Some(entry) = entry.downcast_ref::<gtk::PasswordEntry>() {
            entry.connect_activate(move |_| press());
        } else if let Some(entry) = entry.downcast_ref::<gtk::Entry>() {
            entry.connect_activate(move |_| press());
        }
        entry.connect_realize(|entry| {
            entry.grab_focus();
        });
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairing(ask: Ask) -> PairingRequest {
        PairingRequest {
            id: 1,
            device: "/d".into(),
            ask,
        }
    }

    #[test]
    fn every_pairing_question_has_its_answers() {
        let typed = || Some(Secret::new("1234"));
        for ask in [
            Ask::Confirm(5),
            Ask::Authorize,
            Ask::Service("x".into()),
            Ask::PinCode,
            Ask::Passkey,
        ] {
            let request = pairing(ask.clone());
            let question = Question::pairing(&request, "Keyboard");
            assert_eq!(question.input != Input::None, ask.takes_text());
            assert_eq!(question.choices.len(), 2);
            assert_eq!(pairing_answer(&request, NO, typed()), Some(Answer::No));
            let yes = pairing_answer(&request, YES, ask.takes_text().then(typed).flatten());
            assert!(matches!(
                (ask.takes_text(), yes),
                (true, Some(Answer::Typed(_))) | (false, Some(Answer::Yes))
            ));
        }
        for ask in [Ask::ShowPin("1".into()), Ask::ShowPasskey(7, 2)] {
            let request = pairing(ask);
            assert_eq!(Question::pairing(&request, "K").choices.len(), 1);
            assert_eq!(pairing_answer(&request, NO, None), None);
        }
        assert_eq!(
            Question::pairing(&pairing(Ask::Confirm(42)), "K")
                .code
                .as_deref(),
            Some("000042")
        );
    }
}
