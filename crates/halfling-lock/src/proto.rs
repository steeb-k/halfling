//! What the locker and a helper say to each other over the helper's pipes:
//! one byte for the kind, four for the length, then the payload.
//!
//! The only thing the locker ever sends is an answer to a prompt.

use std::io::{self, Read, Write};

use halfling_auth::secret::{self, Secret};

/// Longest message from a PAM module that is passed on.
const LONGEST_TEXT: usize = 16 * 1024;

const PROMPT_HIDDEN: u8 = 1;
const PROMPT_VISIBLE: u8 = 2;
const INFO: u8 = 3;
const ERROR: u8 = 4;
const RESULT: u8 = 5;
const ANSWER: u8 = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FromHelper {
    /// The module asks for something. `visible` answers may be echoed.
    Prompt {
        visible: bool,
        text: String,
    },
    Info(String),
    Error(String),
    /// What `pam_authenticate` returned. The last frame.
    Result(i32),
}

fn write_frame(to: &mut (impl Write + ?Sized), kind: u8, payload: &[u8]) -> io::Result<()> {
    let length = u32::try_from(payload.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut head = [0; 5];
    head[0] = kind;
    head[1..].copy_from_slice(&length.to_le_bytes());
    to.write_all(&head)?;
    to.write_all(payload)?;
    to.flush()
}

/// The kind and length of the next frame; `None` at a clean end.
fn read_head(from: &mut impl Read) -> io::Result<Option<(u8, usize)>> {
    let mut head = [0; 5];
    let mut have = 0;
    while have < head.len() {
        match from.read(&mut head[have..]) {
            Ok(0) if have == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => have += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    let length = u32::from_le_bytes([head[1], head[2], head[3], head[4]]);
    Ok(Some((head[0], length as usize)))
}

fn cut(text: &str) -> &[u8] {
    let mut end = text.len().min(LONGEST_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text.as_bytes()[..end]
}

pub fn send(to: &mut (impl Write + ?Sized), message: &FromHelper) -> io::Result<()> {
    match message {
        FromHelper::Prompt { visible, text } => {
            let kind = if *visible {
                PROMPT_VISIBLE
            } else {
                PROMPT_HIDDEN
            };
            write_frame(to, kind, cut(text))
        }
        FromHelper::Info(text) => write_frame(to, INFO, cut(text)),
        FromHelper::Error(text) => write_frame(to, ERROR, cut(text)),
        FromHelper::Result(code) => write_frame(to, RESULT, &code.to_le_bytes()),
    }
}

/// The next message from a helper; `None` when it has closed its end.
pub fn receive(from: &mut impl Read) -> io::Result<Option<FromHelper>> {
    let Some((kind, length)) = read_head(from)? else {
        return Ok(None);
    };
    if length > LONGEST_TEXT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut payload = vec![0; length];
    from.read_exact(&mut payload)?;
    let text = || String::from_utf8_lossy(&payload).into_owned();
    Ok(Some(match kind {
        PROMPT_HIDDEN | PROMPT_VISIBLE => FromHelper::Prompt {
            visible: kind == PROMPT_VISIBLE,
            text: text(),
        },
        INFO => FromHelper::Info(text()),
        ERROR => FromHelper::Error(text()),
        RESULT => FromHelper::Result(i32::from_le_bytes(
            payload
                .as_slice()
                .try_into()
                .map_err(|_| io::ErrorKind::InvalidData)?,
        )),
        _ => return Err(io::ErrorKind::InvalidData.into()),
    }))
}

pub fn send_answer(to: &mut impl Write, answer: &Secret) -> io::Result<()> {
    write_frame(to, ANSWER, answer.bytes())
}

/// The answer the helper is waiting for. An error if the locker went away.
/// `from` must not buffer, or a copy of the password stays in its buffer.
pub fn receive_answer(from: &mut impl Read) -> io::Result<Secret> {
    let Some((ANSWER, length)) = read_head(from)? else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    let mut answer = Secret::zeroed(length).ok_or(io::ErrorKind::InvalidData)?;
    if let Err(error) = from.read_exact(answer.bytes_mut()) {
        secret::wipe(answer.bytes_mut());
        return Err(error);
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_read_back_over_a_pipe() {
        let sent = [
            FromHelper::Prompt {
                visible: false,
                text: "Password: ".into(),
            },
            FromHelper::Prompt {
                visible: true,
                text: "Face Verified. Type 'yes' to confirm.".into(),
            },
            FromHelper::Info("Place your finger on the fingerprint reader".into()),
            FromHelper::Error("Failed to match fingerprint".into()),
            FromHelper::Result(11),
        ];
        let mut pipe = Vec::new();
        for message in &sent {
            send(&mut pipe, message).unwrap();
        }
        let mut reader = pipe.as_slice();
        for message in &sent {
            assert_eq!(receive(&mut reader).unwrap().as_ref(), Some(message));
        }
        assert_eq!(receive(&mut reader).unwrap(), None);
    }

    #[test]
    fn an_answer_reads_back() {
        let mut pipe = Vec::new();
        send_answer(&mut pipe, &Secret::copy_of(b"hunter2").unwrap()).unwrap();
        assert_eq!(
            receive_answer(&mut pipe.as_slice()).unwrap().bytes(),
            b"hunter2"
        );
    }

    #[test]
    fn broken_input_is_an_error_and_not_a_result() {
        // Cut short, unknown, too long, and a result of the wrong size.
        for bytes in [
            &[RESULT, 4, 0][..],
            &[99, 0, 0, 0, 0],
            &[INFO, 255, 255, 255, 255],
            &[RESULT, 1, 0, 0, 0, 0],
            &[RESULT, 4, 0, 0, 0, 0],
        ] {
            assert!(receive(&mut &bytes[..]).is_err(), "{bytes:?}");
        }
        assert!(receive_answer(&mut &[][..]).is_err());
        assert!(receive_answer(&mut &[ANSWER, 255, 255, 0, 0][..]).is_err());
    }

    #[test]
    fn long_text_is_cut_at_a_character() {
        let mut pipe = Vec::new();
        send(&mut pipe, &FromHelper::Info("é".repeat(LONGEST_TEXT))).unwrap();
        let Some(FromHelper::Info(text)) = receive(&mut pipe.as_slice()).unwrap() else {
            panic!("not info");
        };
        assert_eq!(text.len(), LONGEST_TEXT);
    }
}
