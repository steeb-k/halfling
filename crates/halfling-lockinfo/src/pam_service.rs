//! Looks for PAM service files, without running anything in them.

use std::path::{Path, PathBuf};

/// Where Linux-PAM looks, in its order.
pub const DIRS: [&str; 2] = ["/etc/pam.d", "/usr/lib/pam.d"];

pub const PASSWORD: &str = "halfling-lock";
pub const FINGERPRINT: &str = "halfling-lock-fingerprint";
pub const FACE: &str = "halfling-lock-face";

pub fn find_in(dirs: &[&Path], service: &str) -> Option<PathBuf> {
    dirs.iter()
        .map(|dir| dir.join(service))
        .find(|path| path.is_file())
}

/// The service to check passwords with: halfling's own, or `login`, as other
/// lockers use, where halfling's file was never installed. `None` means that no
/// password could be checked, and so the screen must not be locked.
pub fn password_service_in(dirs: &[&Path]) -> Option<&'static str> {
    [PASSWORD, "login"]
        .into_iter()
        .find(|service| find_in(dirs, service).is_some())
}

pub fn password_service() -> Option<&'static str> {
    password_service_in(&DIRS.map(Path::new))
}

/// Whether the file of a biometric service has an `auth` line that could ever
/// say yes. A file holding only `pam_deny` is how the factor is switched off.
pub fn can_authenticate(contents: &str) -> bool {
    contents.lines().any(|line| {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.starts_with("@include") {
            return true;
        }
        let mut words = line.split_whitespace();
        let Some(kind) = words.next() else {
            return false;
        };
        if kind.trim_start_matches('-') != "auth" {
            return false;
        }
        let Some(mut control) = words.next() else {
            return false;
        };
        // `[success=done default=die]` has spaces in it.
        if control.starts_with('[') {
            while !control.ends_with(']') {
                match words.next() {
                    Some(word) => control = word,
                    None => return false,
                }
            }
        }
        words.next().is_some_and(|module| {
            let name = module.rsplit('/').next().unwrap_or(module);
            !matches!(name, "pam_deny.so" | "pam_warn.so")
        })
    })
}

/// Whether `service` exists and could authenticate somebody.
pub fn usable(service: &str) -> bool {
    find_in(&DIRS.map(Path::new), service)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .is_some_and(|contents| can_authenticate(&contents))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stack_that_only_denies_is_off() {
        assert!(!can_authenticate("# nothing\nauth required pam_deny.so\n"));
        assert!(!can_authenticate(
            "account required pam_unix.so\nauth required /nix/store/x/lib/security/pam_deny.so # order 100\n"
        ));
        assert!(!can_authenticate(""));
    }

    #[test]
    fn a_module_line_switches_it_on() {
        assert!(can_authenticate(
            "auth [success=done default=die] /nix/store/x/lib/security/pam_fprintd.so max-tries=1\nauth required pam_deny.so\n"
        ));
        assert!(can_authenticate("auth sufficient pam_gaze.so\n"));
        assert!(can_authenticate("-auth include system-auth\n"));
        assert!(can_authenticate("@include common-auth\n"));
    }

    #[test]
    fn the_password_service_falls_back_to_login() {
        let dir = std::env::temp_dir().join(format!("halfling-pam-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(password_service_in(&[&dir]), None);
        std::fs::write(dir.join("login"), "auth include system-auth\n").unwrap();
        assert_eq!(password_service_in(&[&dir]), Some("login"));
        std::fs::write(dir.join(PASSWORD), "auth include login\n").unwrap();
        assert_eq!(password_service_in(&[&dir]), Some(PASSWORD));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
