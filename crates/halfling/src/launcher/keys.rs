//! What a key does in the launcher. The search field has the keyboard all the
//! time; what is not taken here is its to type or move with.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Escape,
    Tab,
    BackTab,
    /// `n` and `p`, which count with Control.
    N,
    P,
}

/// What is so when a key is pressed.
#[derive(Debug, Clone, Copy, Default)]
pub struct Context {
    pub query_empty: bool,
    pub cursor_at_end: bool,
    /// Some entry's actions are out.
    pub expanded: bool,
    /// The selected row is an application with actions that are not out.
    pub can_expand: bool,
    /// The selected row is one of the actions.
    pub on_action: bool,
    /// Typing in the overview opened the launcher.
    pub from_overview: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Previous,
    Next,
    Launch,
    Expand,
    Collapse,
    Clear,
    Close,
    /// Nothing, and the field does not get it either.
    Nothing,
}

/// `None` leaves the key to the search field.
pub fn act(key: Key, control: bool, context: Context) -> Option<Act> {
    Some(match key {
        Key::Up => Act::Previous,
        Key::Down => Act::Next,
        Key::P if control => Act::Previous,
        Key::N if control => Act::Next,
        Key::Enter => Act::Launch,
        Key::Escape if context.expanded => Act::Collapse,
        // One Escape goes back to the overview, whatever has been typed.
        Key::Escape if context.from_overview => Act::Close,
        Key::Escape if !context.query_empty => Act::Clear,
        Key::Escape => Act::Close,
        // Tab would take the focus from the field, and typing would stop.
        Key::Tab if context.can_expand => Act::Expand,
        Key::Tab if context.expanded => Act::Next,
        Key::Tab => Act::Nothing,
        Key::BackTab if context.expanded => Act::Collapse,
        Key::BackTab => Act::Nothing,
        // Within the text, the arrows move the cursor.
        Key::Right if context.cursor_at_end && context.can_expand => Act::Expand,
        Key::Left if context.cursor_at_end && context.on_action => Act::Collapse,
        Key::Left | Key::Right | Key::N | Key::P => return None,
    })
}

/// What a key does with the launcher waiting for a search to be typed in the
/// overview. niri binds what it binds before any of this, and hands on only keys
/// that have a character, so this decides about the rest of those.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standby {
    /// The first of a search: open, with it typed.
    Open,
    /// A modifier on its own: nothing.
    Wait,
    /// Not text to search for: the keyboard goes back to the overview.
    GiveBack,
}

/// `character` is what the key types, `chord` whether Control, Alt or Super is
/// held, `modifier` whether the key is one. A leading blank starts no search.
pub fn standby(character: Option<char>, chord: bool, modifier: bool) -> Standby {
    match character {
        _ if modifier => Standby::Wait,
        Some(c) if !chord && !c.is_control() && !c.is_whitespace() => Standby::Open,
        _ => Standby::GiveBack,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> Context {
        Context {
            query_empty: true,
            cursor_at_end: true,
            ..Context::default()
        }
    }

    #[test]
    fn keys_move_and_launch() {
        for (key, control, act_) in [
            (Key::Up, false, Some(Act::Previous)),
            (Key::Down, false, Some(Act::Next)),
            (Key::P, true, Some(Act::Previous)),
            (Key::N, true, Some(Act::Next)),
            (Key::N, false, None),
            (Key::P, false, None),
            (Key::Enter, false, Some(Act::Launch)),
        ] {
            assert_eq!(act(key, control, context()), act_, "{key:?}");
        }
    }

    #[test]
    fn escape_steps_back_then_closes() {
        let mut now = context();
        now.query_empty = false;
        now.expanded = true;
        assert_eq!(act(Key::Escape, false, now), Some(Act::Collapse));
        now.expanded = false;
        assert_eq!(act(Key::Escape, false, now), Some(Act::Clear));
        now.query_empty = true;
        assert_eq!(act(Key::Escape, false, now), Some(Act::Close));
    }

    #[test]
    fn one_escape_goes_back_to_the_overview() {
        let mut now = context();
        now.from_overview = true;
        now.query_empty = false;
        assert_eq!(act(Key::Escape, false, now), Some(Act::Close));
        now.expanded = true;
        assert_eq!(act(Key::Escape, false, now), Some(Act::Collapse));
    }

    /// Keys as GDK gives them in several layouts; no display is needed.
    #[test]
    fn text_starts_a_search_in_any_layout() {
        use gtk::gdk::Key as K;
        let decide = |key: K, chord| standby(key.to_unicode(), chord, false);
        for key in [
            K::f,
            K::F,
            K::_1,
            K::KP_1,
            K::slash,
            K::period,
            K::Cyrillic_ef,
            K::Greek_alpha,
            K::udiaeresis,
            K::ssharp,
            K::EuroSign,
        ] {
            assert_eq!(decide(key, false), Standby::Open, "{key:?}");
            assert_eq!(decide(key, true), Standby::GiveBack, "{key:?}");
        }
        for key in [
            K::space,
            K::nobreakspace,
            K::Return,
            K::Escape,
            K::Tab,
            K::BackSpace,
            K::Delete,
            K::Up,
            K::Left,
            K::Home,
            K::Page_Down,
            K::F5,
            K::Print,
            K::Menu,
            K::AudioRaiseVolume,
            K::MonBrightnessUp,
            K::dead_acute,
            K::Multi_key,
        ] {
            assert_eq!(decide(key, false), Standby::GiveBack, "{key:?}");
        }
        assert_eq!(standby(None, false, true), Standby::Wait);
    }

    /// The first key opens it, and it and every later one are the field's.
    #[test]
    fn a_fast_typist_loses_nothing() {
        let mut open = false;
        let mut typed = String::new();
        for c in "fire fox".chars() {
            if !open {
                open = standby(Some(c), false, false) == Standby::Open;
            }
            if open {
                typed.push(c);
            }
        }
        assert_eq!(typed, "fire fox");
    }

    #[test]
    fn tab_and_right_bring_out_actions() {
        let mut now = context();
        assert_eq!(act(Key::Tab, false, now), Some(Act::Nothing));
        assert_eq!(act(Key::Right, false, now), None);
        now.can_expand = true;
        assert_eq!(act(Key::Tab, false, now), Some(Act::Expand));
        assert_eq!(act(Key::Right, false, now), Some(Act::Expand));
        now.cursor_at_end = false;
        assert_eq!(act(Key::Right, false, now), None);
        let out = Context {
            expanded: true,
            on_action: true,
            ..context()
        };
        assert_eq!(act(Key::Left, false, out), Some(Act::Collapse));
        assert_eq!(act(Key::BackTab, false, out), Some(Act::Collapse));
        assert_eq!(act(Key::Tab, false, out), Some(Act::Next));
        assert_eq!(act(Key::Left, false, context()), None);
    }
}
