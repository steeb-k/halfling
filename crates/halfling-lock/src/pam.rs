//! The helper's side of the PAM conversation: every message goes to the locker,
//! which answers the prompts.

use std::io::{Read, Write};

use halfling_auth::pam::Converser;
use halfling_auth::secret::Secret;

use crate::proto::{self, FromHelper};

/// The pipes to the locker.
pub struct Channel<'a> {
    pub from_locker: &'a mut dyn Read,
    pub to_locker: &'a mut dyn Write,
}

impl Converser for Channel<'_> {
    fn prompt(&mut self, visible: bool, text: String) -> Option<Secret> {
        proto::send(self.to_locker, &FromHelper::Prompt { visible, text }).ok()?;
        proto::receive_answer(&mut self.from_locker).ok()
    }

    fn info(&mut self, text: String) -> bool {
        proto::send(self.to_locker, &FromHelper::Info(text)).is_ok()
    }

    fn error(&mut self, text: String) -> bool {
        proto::send(self.to_locker, &FromHelper::Error(text)).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Over in-memory pipes: PAM is not involved.
    #[test]
    fn a_prompt_is_passed_on_and_answered() {
        let mut answers = Vec::new();
        proto::send_answer(&mut answers, &Secret::copy_of(b"pw").unwrap()).unwrap();
        let mut from_locker = answers.as_slice();
        let mut to_locker = Vec::new();
        let mut channel = Channel {
            from_locker: &mut from_locker,
            to_locker: &mut to_locker,
        };
        assert!(channel.info("hello".into()));
        let answer = channel.prompt(false, "Password: ".into()).unwrap();
        assert_eq!(answer.bytes(), b"pw");
        let mut sent = to_locker.as_slice();
        assert_eq!(
            proto::receive(&mut sent).unwrap(),
            Some(FromHelper::Info("hello".into()))
        );
        assert!(matches!(
            proto::receive(&mut sent).unwrap(),
            Some(FromHelper::Prompt { visible: false, .. })
        ));
    }

    #[test]
    fn a_locker_that_is_gone_ends_the_conversation() {
        let mut from_locker: &[u8] = &[];
        let mut to_locker = Vec::new();
        let mut channel = Channel {
            from_locker: &mut from_locker,
            to_locker: &mut to_locker,
        };
        assert!(channel.prompt(false, "Password: ".into()).is_none());
    }
}
