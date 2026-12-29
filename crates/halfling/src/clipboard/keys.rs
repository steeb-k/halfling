//! What a key does in the picker. The search field has the keyboard; what is
//! not taken here is its, or the focused button's.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Enter,
    Escape,
    Delete,
    /// `n` and `p` move, and `d` pins, with Control.
    N,
    P,
    D,
}

/// What is so when a key is pressed.
#[derive(Debug, Clone, Copy, Default)]
pub struct Context {
    /// The search field has the keyboard.
    pub in_search: bool,
    pub query_empty: bool,
    /// The cursor is at the end of the field with nothing selected, so Delete
    /// has no text to delete.
    pub nothing_to_delete: bool,
    /// Clearing is being asked about.
    pub confirming: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Previous,
    Next,
    Choose,
    Remove,
    Pin,
    ClearQuery,
    Cancel,
    Close,
}

/// `None` leaves the key to whatever has the keyboard.
pub fn act(key: Key, control: bool, context: Context) -> Option<Act> {
    if key == Key::Escape {
        return Some(if context.confirming {
            Act::Cancel
        } else if !context.query_empty {
            Act::ClearQuery
        } else {
            Act::Close
        });
    }
    if !context.in_search || context.confirming {
        return None;
    }
    Some(match key {
        Key::Up => Act::Previous,
        Key::Down => Act::Next,
        Key::P if control => Act::Previous,
        Key::N if control => Act::Next,
        Key::D if control => Act::Pin,
        Key::Enter => Act::Choose,
        Key::Delete if context.nothing_to_delete && !control => Act::Remove,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn searching() -> Context {
        Context {
            in_search: true,
            query_empty: true,
            nothing_to_delete: true,
            confirming: false,
        }
    }

    #[test]
    fn the_keyboard_is_enough() {
        for (key, control, expected) in [
            (Key::Up, false, Some(Act::Previous)),
            (Key::N, true, Some(Act::Next)),
            (Key::N, false, None),
            (Key::D, true, Some(Act::Pin)),
            (Key::D, false, None),
            (Key::Enter, false, Some(Act::Choose)),
            (Key::Delete, false, Some(Act::Remove)),
            (Key::Escape, false, Some(Act::Close)),
        ] {
            assert_eq!(act(key, control, searching()), expected, "{key:?}");
        }
    }

    #[test]
    fn delete_edits_the_search_while_there_is_text_ahead() {
        let mut context = searching();
        context.nothing_to_delete = false;
        assert_eq!(act(Key::Delete, false, context), None);
        context.query_empty = false;
        assert_eq!(act(Key::Escape, false, context), Some(Act::ClearQuery));
    }

    #[test]
    fn a_button_keeps_its_keys_and_escape_backs_out() {
        let mut context = searching();
        context.in_search = false;
        assert_eq!(act(Key::Enter, false, context), None);
        context.confirming = true;
        context.in_search = true;
        assert_eq!(act(Key::Enter, false, context), None);
        assert_eq!(act(Key::Delete, false, context), None);
        assert_eq!(act(Key::Escape, false, context), Some(Act::Cancel));
    }
}
