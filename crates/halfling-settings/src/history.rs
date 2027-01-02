//! The pages visited in this window, for going back and forward as in a browser.

use halfling_ipc::SettingsPage;

#[derive(Debug, Default)]
pub struct History {
    pages: Vec<SettingsPage>,
    at: usize,
}

impl History {
    /// A page was chosen: what lay ahead is gone. The page already on screen
    /// is not added again.
    pub fn visit(&mut self, page: SettingsPage) {
        if self.pages.get(self.at) == Some(&page) {
            return;
        }
        if !self.pages.is_empty() {
            self.pages.truncate(self.at + 1);
        }
        self.pages.push(page);
        self.at = self.pages.len() - 1;
    }

    /// The page a step back (-1) or forward (1) leads to.
    pub fn peek(&self, direction: i32) -> Option<SettingsPage> {
        let at = match direction {
            -1 => self.at.checked_sub(1)?,
            1 => self.at + 1,
            _ => return None,
        };
        self.pages.get(at).copied()
    }

    /// Takes that step, if there is one.
    pub fn step(&mut self, direction: i32) -> Option<SettingsPage> {
        let page = self.peek(direction)?;
        self.at = if direction < 0 {
            self.at - 1
        } else {
            self.at + 1
        };
        Some(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SettingsPage::{About, Bar, Displays};

    #[test]
    fn nowhere_to_go_at_first() {
        let mut history = History::default();
        assert_eq!(history.peek(-1), None);
        assert_eq!(history.step(1), None);
        history.visit(Displays);
        assert_eq!(history.peek(-1), None);
        assert_eq!(history.peek(1), None);
    }

    #[test]
    fn back_and_forward() {
        let mut history = History::default();
        history.visit(Displays);
        history.visit(Bar);
        history.visit(About);
        assert_eq!(history.step(-1), Some(Bar));
        assert_eq!(history.peek(1), Some(About));
        assert_eq!(history.step(-1), Some(Displays));
        assert_eq!(history.step(-1), None);
        assert_eq!(history.step(1), Some(Bar));
    }

    #[test]
    fn a_new_page_drops_what_was_ahead() {
        let mut history = History::default();
        history.visit(Displays);
        history.visit(Bar);
        history.step(-1);
        history.visit(About);
        assert_eq!(history.peek(1), None);
        assert_eq!(history.peek(-1), Some(Displays));
    }

    #[test]
    fn the_same_page_twice_counts_once() {
        let mut history = History::default();
        history.visit(Displays);
        history.visit(Displays);
        assert_eq!(history.peek(-1), None);
    }
}
