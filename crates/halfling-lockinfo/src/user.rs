//! The user this process runs as, from the password database.

use std::ffi::CStr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub name: String,
    /// The full name, or the user name when there is none.
    pub real_name: String,
    pub home: std::path::PathBuf,
    pub uid: u32,
    /// The login shell, as written; it may be empty.
    pub shell: std::path::PathBuf,
}

/// `None` if the password database has no entry for this process.
pub fn current() -> Option<User> {
    // SAFETY: getuid cannot fail. getpwuid_r writes into the buffers given to
    // it, and the strings are copied before those are dropped.
    unsafe {
        let uid = libc::getuid();
        let mut entry: libc::passwd = std::mem::zeroed();
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        let mut buffer = vec![0u8; 16 * 1024];
        let status = libc::getpwuid_r(
            uid,
            &mut entry,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut found,
        );
        if status != 0 || found.is_null() || entry.pw_name.is_null() {
            return None;
        }
        let text = |pointer: *const libc::c_char| {
            if pointer.is_null() {
                String::new()
            } else {
                CStr::from_ptr(pointer).to_string_lossy().into_owned()
            }
        };
        let name = text(entry.pw_name);
        let real_name = real_name(&text(entry.pw_gecos), &name);
        Some(User {
            real_name,
            home: text(entry.pw_dir).into(),
            name,
            uid,
            shell: text(entry.pw_shell).into(),
        })
    }
}

/// The first field of the GECOS entry.
fn real_name(gecos: &str, name: &str) -> String {
    match gecos.split(',').next().map(str::trim) {
        Some(full) if !full.is_empty() => full.to_owned(),
        _ => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_full_name_is_the_first_gecos_field() {
        assert_eq!(real_name("Ada Lovelace,Room 1,,", "ada"), "Ada Lovelace");
        assert_eq!(real_name(",,,", "ada"), "ada");
        assert_eq!(real_name("", "ada"), "ada");
    }
}
