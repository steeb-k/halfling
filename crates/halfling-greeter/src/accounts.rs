//! The accounts a person can log in to, from the password database. No
//! AccountsService is needed; its pictures are used when there are some.

use std::ffi::CStr;
use std::path::PathBuf;

/// Where AccountsService keeps pictures.
const ICONS: &str = "/var/lib/AccountsService/icons";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub uid: u32,
    pub gecos: String,
    pub shell: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    /// The full name, or the user name when there is none.
    pub real_name: String,
}

impl Account {
    /// Somebody typed in, who is not listed.
    pub fn named(name: &str) -> Self {
        Self {
            name: name.into(),
            real_name: name.into(),
        }
    }

    pub fn picture(&self) -> Option<PathBuf> {
        usable_name(&self.name).then(|| PathBuf::from(ICONS).join(&self.name))
    }
}

/// Whether `name` can be a user's: something PAM can be given, which does not
/// lead anywhere as a path.
pub fn usable_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && !name.starts_with('-')
        && name != "."
        && name != ".."
        && !name.chars().any(|c| c.is_control() || c == '/' || c == ':')
}

/// `UID_MIN` and `UID_MAX` of `/etc/login.defs`.
pub fn uid_range(login_defs: &str) -> (u32, u32) {
    let value = |key: &str| {
        login_defs.lines().find_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some(key))
                .then(|| words.next()?.parse().ok())
                .flatten()
        })
    };
    (
        value("UID_MIN").unwrap_or(1000),
        value("UID_MAX").unwrap_or(60000),
    )
}

fn real_shell(shell: &str) -> bool {
    // An empty shell means /bin/sh.
    let name = shell.rsplit('/').next().unwrap_or(shell);
    !matches!(
        name,
        "nologin" | "false" | "true" | "sync" | "shutdown" | "halt"
    )
}

/// The human accounts among `entries`, by name.
pub fn human(entries: impl IntoIterator<Item = Entry>, range: (u32, u32)) -> Vec<Account> {
    let mut accounts: Vec<Account> = entries
        .into_iter()
        .filter(|entry| {
            (range.0..=range.1).contains(&entry.uid)
                && real_shell(&entry.shell)
                && usable_name(&entry.name)
        })
        .map(|entry| {
            let full = entry.gecos.split(',').next().map(str::trim);
            Account {
                real_name: full
                    .filter(|full| !full.is_empty())
                    .unwrap_or(&entry.name)
                    .to_owned(),
                name: entry.name,
            }
        })
        .collect();
    accounts.sort_by_key(|account| (account.real_name.to_lowercase(), account.name.clone()));
    accounts.dedup_by(|a, b| a.name == b.name);
    accounts
}

/// Every entry the system knows, network accounts that can be listed included.
/// Not to be called from two threads at once.
fn entries() -> Vec<Entry> {
    let mut entries = Vec::new();
    // SAFETY: the entry getpwent returns is valid until the next call, and is
    // copied before that. Only one thread is here.
    unsafe {
        libc::setpwent();
        loop {
            let entry = libc::getpwent();
            if entry.is_null() || entries.len() >= 10_000 {
                break;
            }
            let text = |pointer: *const libc::c_char| {
                if pointer.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(pointer).to_string_lossy().into_owned()
                }
            };
            entries.push(Entry {
                name: text((*entry).pw_name),
                uid: (*entry).pw_uid,
                gecos: text((*entry).pw_gecos),
                shell: text((*entry).pw_shell),
            });
        }
        libc::endpwent();
    }
    entries
}

/// The number of the account called `name`, which its files belong to.
pub fn uid_of(name: &str) -> Option<u32> {
    let name = std::ffi::CString::new(name).ok()?;
    let mut buffer = vec![0; 16 * 1024];
    // SAFETY: an all-zero passwd is valid to be written over.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found = std::ptr::null_mut();
    // SAFETY: every pointer is valid for the length given.
    let failed = unsafe {
        libc::getpwnam_r(
            name.as_ptr(),
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };
    (failed == 0 && !found.is_null()).then_some(entry.pw_uid)
}

/// The accounts of this machine.
pub fn read() -> Vec<Account> {
    let defs = std::fs::read_to_string("/etc/login.defs").unwrap_or_default();
    human(entries(), uid_range(&defs))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, uid: u32, gecos: &str, shell: &str) -> Entry {
        Entry {
            name: name.into(),
            uid,
            gecos: gecos.into(),
            shell: shell.into(),
        }
    }

    #[test]
    fn the_range_comes_from_login_defs() {
        let defs = "# UID_MIN 5\nUID_MIN\t 500\nUID_MAX 29999\nSYS_UID_MIN 100\n";
        assert_eq!(uid_range(defs), (500, 29999));
        assert_eq!(uid_range(""), (1000, 60000));
    }

    #[test]
    fn only_people_are_listed() {
        let accounts = human(
            [
                entry("root", 0, "", "/bin/sh"),
                entry("greeter", 999, "", "/bin/sh"),
                entry("zed", 1001, "", ""),
                entry(
                    "ada",
                    1000,
                    "Ada Lovelace,,,",
                    "/run/current-system/sw/bin/bash",
                ),
                entry("locked", 1002, "", "/run/current-system/sw/bin/nologin"),
                entry("off", 1003, "", "/bin/false"),
                entry("nixbld1", 30001, "", "/bin/sh"),
                entry("nobody", 65534, "", "/bin/sh"),
                entry("../x", 1004, "", "/bin/sh"),
            ],
            (1000, 29999),
        );
        assert_eq!(
            accounts,
            [
                Account {
                    name: "ada".into(),
                    real_name: "Ada Lovelace".into()
                },
                Account::named("zed"),
            ]
        );
    }

    #[test]
    fn names_that_are_paths_are_refused() {
        for name in ["", ".", "..", "a/b", "a\nb", "-x", "a:b"] {
            assert!(!usable_name(name), "{name:?}");
        }
        assert!(usable_name("ada.lovelace@example.org"));
    }
}
