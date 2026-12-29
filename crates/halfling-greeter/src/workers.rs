//! Whether greetd's worker for the session being set up is still there.
//!
//! greetd waits for that process on a datagram socket, which says nothing when
//! the other end dies, so a killed worker leaves greetd hung for good. A slow
//! PAM module looks the same from the socket, but its worker is alive.
//!
//! greetd's workers are its children with `--session-worker`. One that is still
//! authenticating is in greetd's own cgroup; the one that runs the login screen
//! has been moved into a session's by `pam_systemd`.

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Workers {
    /// A worker is in greetd's cgroup: it may be the one being waited for.
    Configuring,
    /// None is, though the login screen's own worker can be seen.
    Gone,
    /// It cannot be told: `/proc` hides other users' processes, or workers are
    /// not moved into sessions here.
    Unknown,
}

/// greetd's process id, from the name of its socket, `greetd-<pid>.sock`.
pub fn greetd_pid(socket: &Path) -> Option<u32> {
    socket
        .file_name()?
        .to_str()?
        .strip_prefix("greetd-")?
        .strip_suffix(".sock")?
        .parse()
        .ok()
        .filter(|&pid| pid > 1)
}

/// The state and parent of a process, from `/proc/<pid>/stat`.
fn state_and_parent(stat: &str) -> Option<(char, u32)> {
    // The name, in parentheses, may hold anything.
    let mut fields = stat.get(stat.rfind(')')? + 1..)?.split_whitespace();
    let state = fields.next()?.chars().next()?;
    Some((state, fields.next()?.parse().ok()?))
}

fn is_worker(cmdline: &[u8]) -> bool {
    cmdline.split(|&byte| byte == 0).nth(1) == Some(b"--session-worker")
}

/// Looks through `proc` for the workers of `greetd`.
pub fn look(proc: &Path, greetd: u32) -> Workers {
    let cgroup = |pid: u32| std::fs::read_to_string(proc.join(format!("{pid}/cgroup"))).ok();
    let (Some(home), Ok(entries)) = (cgroup(greetd), std::fs::read_dir(proc)) else {
        return Workers::Unknown;
    };
    let mut elsewhere = false;
    for entry in entries {
        // A process that cannot be listed could be the one.
        let Ok(entry) = entry else {
            return Workers::Unknown;
        };
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        // One that has ended meanwhile is no worker.
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some((state, parent)) = state_and_parent(&stat) else {
            continue;
        };
        // Dead and not yet reaped.
        if parent != greetd || matches!(state, 'Z' | 'X') {
            continue;
        }
        let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        if !is_worker(&cmdline) {
            continue;
        }
        match cgroup(pid) {
            Some(theirs) if theirs != home => elsewhere = true,
            _ => return Workers::Configuring,
        }
    }
    if elsewhere {
        Workers::Gone
    } else {
        Workers::Unknown
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    const GREETD: &str = "0::/system.slice/greetd.service\n";
    const SESSION: &str = "0::/user.slice/user-999.slice/session-c1.scope\n";

    struct Proc(PathBuf);

    impl Proc {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("halfling-proc-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("self")).unwrap();
            let proc = Self(dir);
            proc.add(100, 1, 'S', "greetd\0--config\0x\0", GREETD);
            proc
        }

        fn add(&self, pid: u32, parent: u32, state: char, cmdline: &str, cgroup: &str) {
            let dir = self.0.join(pid.to_string());
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("stat"),
                format!("{pid} (a ) name) {state} {parent} 1 1 0\n"),
            )
            .unwrap();
            std::fs::write(dir.join("cmdline"), cmdline).unwrap();
            std::fs::write(dir.join("cgroup"), cgroup).unwrap();
        }

        fn look(&self) -> Workers {
            look(&self.0, 100)
        }
    }

    impl Drop for Proc {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const WORKER: &str = "/bin/greetd\0--session-worker\x0011\0";

    #[test]
    fn a_killed_worker_is_told_from_a_slow_one() {
        let proc = Proc::new("gone");
        // The login screen's own.
        proc.add(101, 100, 'S', WORKER, SESSION);
        assert_eq!(proc.look(), Workers::Gone);
        // Authenticating, however long it takes.
        proc.add(102, 100, 'S', WORKER, GREETD);
        assert_eq!(proc.look(), Workers::Configuring);
        // Dead, and nobody has reaped it.
        proc.add(102, 100, 'Z', "", GREETD);
        assert_eq!(proc.look(), Workers::Gone);
    }

    #[test]
    fn what_is_not_a_worker_of_greetd_is_left_out() {
        let proc = Proc::new("others");
        proc.add(101, 100, 'S', WORKER, SESSION);
        proc.add(102, 1, 'S', WORKER, GREETD);
        proc.add(103, 101, 'S', WORKER, GREETD);
        proc.add(
            104,
            100,
            'S',
            "/bin/sh\0-c\0echo --session-worker\0",
            GREETD,
        );
        assert_eq!(proc.look(), Workers::Gone);
    }

    #[test]
    fn without_seeing_its_own_worker_nothing_is_concluded() {
        let proc = Proc::new("hidden");
        assert_eq!(proc.look(), Workers::Unknown);
        assert_eq!(look(&proc.0, 4242), Workers::Unknown);
        assert_eq!(
            look(Path::new("/nonexistent-halfling"), 100),
            Workers::Unknown
        );
    }

    #[test]
    fn the_pid_is_in_the_sockets_name() {
        let pid = |path| greetd_pid(Path::new(path));
        assert_eq!(pid("/run/greetd-812.sock"), Some(812));
        for path in [
            "/run/greetd.sock",
            "/run/greetd-1.sock",
            "/run/greetd--5.sock",
        ] {
            assert_eq!(pid(path), None, "{path}");
        }
    }
}
