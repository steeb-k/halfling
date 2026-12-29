//! The little of Linux-PAM that the helper needs.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::io::{Read, Write};

use crate::proto::{self, FromHelper};

pub const SUCCESS: i32 = 0;
pub const PERM_DENIED: i32 = 6;
pub const AUTH_ERR: i32 = 7;
pub const AUTHINFO_UNAVAIL: i32 = 9;
pub const MAXTRIES: i32 = 11;
const BUF_ERR: c_int = 5;
const CONV_ERR: c_int = 19;

const PROMPT_ECHO_OFF: c_int = 1;
const PROMPT_ECHO_ON: c_int = 2;
const ERROR_MSG: c_int = 3;
const TEXT_INFO: c_int = 4;
const MAX_NUM_MSG: c_int = 32;

#[repr(C)]
struct Message {
    style: c_int,
    text: *const c_char,
}

#[repr(C)]
struct Response {
    text: *mut c_char,
    retcode: c_int,
}

type ConvFn =
    unsafe extern "C" fn(c_int, *mut *const Message, *mut *mut Response, *mut c_void) -> c_int;

#[repr(C)]
struct Conv {
    conv: ConvFn,
    data: *mut c_void,
}

#[link(name = "pam")]
unsafe extern "C" {
    fn pam_start(
        service: *const c_char,
        user: *const c_char,
        conversation: *const Conv,
        handle: *mut *mut c_void,
    ) -> c_int;
    fn pam_authenticate(handle: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(handle: *mut c_void, status: c_int) -> c_int;
}

/// The pipes to the locker.
pub struct Channel<'a> {
    pub from_locker: &'a mut dyn Read,
    pub to_locker: &'a mut dyn Write,
}

/// Runs one transaction. PAM alone decides what comes out.
///
/// Only authentication: no account, credential or session steps, as swaylock
/// and hyprlock do it. The user is already logged in.
pub fn authenticate(service: &CStr, user: &CStr, channel: &mut Channel<'_>) -> i32 {
    let conversation = Conv {
        conv: converse,
        data: std::ptr::from_mut(channel).cast(),
    };
    let mut handle = std::ptr::null_mut();
    // SAFETY: the strings and the conversation outlive the handle, which is
    // ended before this function returns.
    unsafe {
        let status = pam_start(service.as_ptr(), user.as_ptr(), &conversation, &mut handle);
        if status != SUCCESS {
            return status;
        }
        let status = pam_authenticate(handle, 0);
        pam_end(handle, status);
        status
    }
}

/// An answer in memory that PAM frees, and wipes first.
fn hand_over(answer: &[u8]) -> *mut c_char {
    // SAFETY: the allocation is one byte longer than what is copied, and
    // calloc leaves that byte zero.
    unsafe {
        let copy = libc::calloc(answer.len() + 1, 1).cast::<u8>();
        if !copy.is_null() {
            std::ptr::copy_nonoverlapping(answer.as_ptr(), copy, answer.len());
        }
        copy.cast()
    }
}

unsafe fn release(responses: *mut Response, count: usize) {
    // SAFETY: `responses` came from calloc with `count` entries, whose texts
    // are null or NUL-terminated allocations of ours.
    unsafe {
        for at in 0..count {
            let text = (*responses.add(at)).text;
            if !text.is_null() {
                let length = libc::strlen(text);
                crate::secret::wipe(std::slice::from_raw_parts_mut(text.cast(), length));
                libc::free(text.cast());
            }
        }
        libc::free(responses.cast());
    }
}

unsafe extern "C" fn converse(
    count: c_int,
    messages: *mut *const Message,
    responses: *mut *mut Response,
    data: *mut c_void,
) -> c_int {
    if count <= 0 || count > MAX_NUM_MSG || messages.is_null() || responses.is_null() {
        return CONV_ERR;
    }
    let count = count as usize;
    // SAFETY: `data` is the Channel passed to pam_start, used from the one
    // thread that is inside pam_authenticate. PAM passes `count` messages.
    unsafe {
        let channel = &mut *data.cast::<Channel<'_>>();
        let replies = libc::calloc(count, size_of::<Response>()).cast::<Response>();
        if replies.is_null() {
            return BUF_ERR;
        }
        for at in 0..count {
            let message = &**messages.add(at);
            let text = if message.text.is_null() {
                String::new()
            } else {
                CStr::from_ptr(message.text).to_string_lossy().into_owned()
            };
            let outcome = match message.style {
                PROMPT_ECHO_OFF | PROMPT_ECHO_ON => {
                    let prompt = FromHelper::Prompt {
                        visible: message.style == PROMPT_ECHO_ON,
                        text,
                    };
                    proto::send(channel.to_locker, &prompt)
                        .and_then(|()| proto::receive_answer(&mut channel.from_locker))
                        .map(|answer| (*replies.add(at)).text = hand_over(answer.bytes()))
                }
                ERROR_MSG => proto::send(channel.to_locker, &FromHelper::Error(text)),
                TEXT_INFO => proto::send(channel.to_locker, &FromHelper::Info(text)),
                _ => Ok(()),
            };
            if outcome.is_err() {
                release(replies, count);
                return CONV_ERR;
            }
        }
        *responses = replies;
    }
    SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::Secret;

    /// The conversation alone, over in-memory pipes: PAM is not involved.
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
        let messages = [
            Message {
                style: TEXT_INFO,
                text: c"hello".as_ptr(),
            },
            Message {
                style: PROMPT_ECHO_OFF,
                text: c"Password: ".as_ptr(),
            },
        ];
        let mut pointers = [&raw const messages[0], &raw const messages[1]];
        let mut responses = std::ptr::null_mut();
        // SAFETY: two valid messages, and `channel` outlives the call.
        unsafe {
            let status = converse(
                2,
                pointers.as_mut_ptr(),
                &mut responses,
                (&raw mut channel).cast(),
            );
            assert_eq!(status, SUCCESS);
            assert!((*responses).text.is_null());
            assert_eq!(CStr::from_ptr((*responses.add(1)).text), c"pw");
            release(responses, 2);
        }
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
        let message = Message {
            style: PROMPT_ECHO_OFF,
            text: c"Password: ".as_ptr(),
        };
        let mut pointers = [&raw const message];
        let mut responses = std::ptr::null_mut();
        // SAFETY: one valid message, and `channel` outlives the call.
        let status = unsafe {
            converse(
                1,
                pointers.as_mut_ptr(),
                &mut responses,
                (&raw mut channel).cast(),
            )
        };
        assert_eq!(status, CONV_ERR);
        assert!(responses.is_null());
    }
}
