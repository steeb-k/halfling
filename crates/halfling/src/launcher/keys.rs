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
