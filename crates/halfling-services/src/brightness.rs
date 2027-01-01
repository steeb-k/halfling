//! The screen backlight. Levels are read from sysfs and written through
//! logind, which lets the session's user do so without root.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use gio::prelude::*;
use glib::Variant;
use glib::variant::ToVariant;
pub use halfling_ipc::state::Brightness as State;

use crate::pending::{PATIENCE, Pending};
use crate::store::Store;
use crate::{Error, Subscription};

const SYSFS: &str = "/sys/class/backlight";
const UNAVAILABLE: &str = "no backlight device";

/// Writes a raw brightness. A trait so that tests need no logind.
trait Writer {
    fn write(&self, device: &str, raw: u32, failed: Box<dyn FnOnce()>);
}

/// The arguments of logind's `SetBrightness`.
fn set_parameters(device: &str, raw: u32) -> Variant {
    ("backlight", device, raw).to_variant()
}

struct Logind;

impl Writer for Logind {
    fn write(&self, device: &str, raw: u32, failed: Box<dyn FnOnce()>) {
        let parameters = set_parameters(device, raw);
        gio::bus_get(gio::BusType::System, gio::Cancellable::NONE, move |bus| {
            let bus = match bus {
                Ok(bus) => bus,
                Err(error) => {
                    log::warn!("cannot set the brightness: {error}");
                    failed();
                    return;
                }
            };
            bus.call(
                Some("org.freedesktop.login1"),
                // The caller's session, or for a user service the user's
                // graphical one.
                "/org/freedesktop/login1/session/auto",
                "org.freedesktop.login1.Session",
                "SetBrightness",
                Some(&parameters),
                None,
                gio::DBusCallFlags::NONE,
                -1,
                gio::Cancellable::NONE,
                move |result| {
                    if let Err(error) = result {
                        log::warn!("cannot set the brightness: {error}");
                        failed();
                    }
                },
            );
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Device {
    name: String,
    max: u32,
}

fn read_number(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// The backlight to use: the kernel's advice is firmware over platform over
/// raw, and the first by name among equals.
fn find(root: &Path) -> Option<Device> {
    let mut devices: Vec<_> = fs::read_dir(root)
        .ok()?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            let max = read_number(&entry.path().join("max_brightness")).filter(|&max| max > 0)?;
            let kind = fs::read_to_string(entry.path().join("type")).unwrap_or_default();
            let rank = match kind.trim() {
                "firmware" => 0,
                "platform" => 1,
                _ => 2,
            };
            Some((rank, Device { name, max }))
        })
        .collect();
    devices.sort_by(|a, b| (a.0, &a.1.name).cmp(&(b.0, &b.1.name)));
    devices.into_iter().next().map(|(_, device)| device)
}

/// The raw value for a level. Any level above zero stays above zero, and a
/// change on a coarse device moves at least one raw step.
fn raw_for(level: f64, current: u32, current_level: f64, max: u32) -> u32 {
    let level = level.clamp(0.0, 1.0);
    let mut raw = (level * f64::from(max)).round() as u32;
    if raw == current && level > current_level + 0.001 {
        raw = current + 1;
    } else if raw == current && level < current_level - 0.001 {
        raw = current.saturating_sub(1);
    }
    let lowest = u32::from(level > 0.0);
    raw.clamp(lowest, max)
}

struct Inner {
    store: Store<State>,
    root: PathBuf,
    writer: Box<dyn Writer>,
    requested: RefCell<Pending<u32>>,
    monitors: RefCell<Vec<gio::FileMonitor>>,
}

#[derive(Clone)]
pub struct Brightness(Rc<Inner>);

impl Brightness {
    pub(crate) fn new() -> Self {
        Self::with(PathBuf::from(SYSFS), Box::new(Logind))
    }

    fn with(root: PathBuf, writer: Box<dyn Writer>) -> Self {
        let inner = Rc::new(Inner {
            store: Store::new(),
            root,
            writer,
            requested: RefCell::default(),
            monitors: RefCell::default(),
        });
        let weak = Rc::downgrade(&inner);
        inner
            .store
            .set_reader(move || weak.upgrade().map(|inner| read(&inner)).unwrap_or_default());
        watch(&inner);
        inner.store.refresh();
        Self(inner)
    }

    pub fn state(&self) -> State {
        self.0.store.get()
    }

    pub fn subscribe(&self, callback: impl Fn(&State) + 'static) -> Subscription {
        self.0.store.subscribe(callback)
    }

    /// 0 to 1.
    pub fn set_level(&self, level: f64) -> Result<(), Error> {
        let device = find(&self.0.root).ok_or(Error::Unavailable(UNAVAILABLE))?;
        let now = Instant::now();
        let reported =
            current(&self.0.root, &device.name).ok_or(Error::Unavailable(UNAVAILABLE))?;
        let before = self
            .0
            .requested
            .borrow_mut()
            .resolve(reported, now, |a, b| a == b);
        let before_level = f64::from(before) / f64::from(device.max);
        let raw = raw_for(level, before, before_level, device.max);
        self.0.requested.borrow_mut().set(raw, now);
        // Before writing, so that a refusal is the last word.
        self.0.store.publish(state_of(&device, raw));

        let store = self.0.store.clone();
        let weak = Rc::downgrade(&self.0);
        self.0.writer.write(
            &device.name,
            raw,
            Box::new(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.requested.borrow_mut().clear();
                }
                store.refresh();
            }),
        );
        self.0.store.refresh_after(PATIENCE);
        Ok(())
    }
}

/// What the backlight was last set to. Not `actual_brightness`: some drivers
/// have a curve of their own between the two, or fade, and the level would go
/// somewhere else a moment after it was chosen.
fn current(root: &Path, device: &str) -> Option<u32> {
    read_number(&root.join(device).join("brightness"))
}

fn state_of(device: &Device, raw: u32) -> State {
    State {
        available: true,
        // In thousandths: finer than any step, and free of float noise.
        level: (f64::from(raw.min(device.max)) / f64::from(device.max) * 1000.0).round() / 1000.0,
        device: Some(device.name.clone()),
    }
}

fn read(inner: &Inner) -> State {
    let Some(device) = find(&inner.root) else {
        return State::default();
    };
    let Some(reported) = current(&inner.root, &device.name) else {
        return State::default();
    };
    let raw = inner
        .requested
        .borrow_mut()
        .resolve(reported, Instant::now(), |a, b| a == b);
    state_of(&device, raw)
}

/// Follows changes made elsewhere: the kernel notifies `actual_brightness` of
/// those by the firmware, and other programs write `brightness`.
fn watch(inner: &Rc<Inner>) {
    let Some(device) = find(&inner.root) else {
        return;
    };
    for name in ["actual_brightness", "brightness"] {
        let file = gio::File::for_path(inner.root.join(&device.name).join(name));
        match file.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) {
            Ok(monitor) => {
                monitor.set_rate_limit(50);
                let changed = inner.store.notifier();
                monitor.connect_changed(move |_, _, _, _| changed());
                inner.monitors.borrow_mut().push(monitor);
            }
            Err(error) => log::warn!("cannot watch the backlight: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// A sysfs tree in a temporary directory.
    struct Tree(PathBuf);

    impl Tree {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("halfling-backlight-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn device(&self, name: &str, kind: &str, max: u32, raw: u32) {
            let dir = self.0.join(name);
            fs::create_dir_all(&dir).unwrap();
            for (file, text) in [
                ("type", kind.to_owned()),
                ("max_brightness", max.to_string()),
                ("brightness", raw.to_string()),
                ("actual_brightness", raw.to_string()),
            ] {
                fs::write(dir.join(file), text + "\n").unwrap();
            }
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Does what logind and the kernel would, or refuses.
    struct Fake {
        root: PathBuf,
        writes: Rc<RefCell<Vec<(String, u32)>>>,
        refuse: Rc<Cell<bool>>,
    }

    impl Writer for Fake {
        fn write(&self, device: &str, raw: u32, failed: Box<dyn FnOnce()>) {
            self.writes.borrow_mut().push((device.into(), raw));
            if self.refuse.get() {
                failed();
                return;
            }
            let device = self.root.join(device);
            fs::write(device.join("brightness"), raw.to_string()).unwrap();
            // As a driver with a curve of its own has it.
            fs::write(device.join("actual_brightness"), (raw / 2).to_string()).unwrap();
        }
    }

    type Writes = Rc<RefCell<Vec<(String, u32)>>>;

    fn brightness(tree: &Tree) -> (Brightness, Writes, Rc<Cell<bool>>) {
        let writes = Writes::default();
        let refuse = Rc::new(Cell::new(false));
        let fake = Fake {
            root: tree.0.clone(),
            writes: writes.clone(),
            refuse: refuse.clone(),
        };
        (
            Brightness::with(tree.0.clone(), Box::new(fake)),
            writes,
            refuse,
        )
    }

    /// Runs `test` with a main context of its own, for the delayed refresh.
    fn in_context(test: impl FnOnce()) {
        glib::MainContext::new().with_thread_default(test).unwrap();
    }

    #[test]
    fn without_a_device_it_is_unavailable() {
        in_context(|| {
            let tree = Tree::new("none");
            let (brightness, writes, _) = brightness(&tree);
            assert_eq!(brightness.state(), State::default());
            assert_eq!(
                brightness.set_level(0.5),
                Err(Error::Unavailable(UNAVAILABLE))
            );
            assert!(writes.borrow().is_empty());
        });
        assert_eq!(find(Path::new("/nonexistent/halfling")), None);
    }

    #[test]
    fn firmware_backlights_come_first() {
        let tree = Tree::new("rank");
        tree.device("acpi_video0", "raw", 100, 1);
        tree.device("intel_backlight", "firmware", 19200, 9600);
        assert_eq!(find(&tree.0).unwrap().name, "intel_backlight");
    }

    #[test]
    fn levels_are_read_and_written_in_raw_steps() {
        in_context(|| {
            let tree = Tree::new("write");
            tree.device("panel", "raw", 400, 200);
            let (brightness, writes, refuse) = brightness(&tree);
            let state = brightness.state();
            assert_eq!(
                (state.available, state.level, state.device.as_deref()),
                (true, 0.5, Some("panel"))
            );

            brightness.set_level(0.25).unwrap();
            assert_eq!(brightness.state().level, 0.25);
            brightness.set_level(2.0).unwrap();
            assert_eq!(brightness.state().level, 1.0);
            assert_eq!(
                *writes.borrow(),
                [("panel".into(), 100), ("panel".into(), 400)]
            );

            refuse.set(true);
            brightness.set_level(0.1).unwrap();
            assert_eq!(brightness.state().level, 1.0);
        });
    }

    #[test]
    fn logind_gets_the_types_it_expects() {
        assert_eq!(set_parameters("panel", 1).type_().as_str(), "(ssu)");
    }

    #[test]
    fn raw_values_move_and_stay_lit() {
        // 1% of 19200.
        assert_eq!(raw_for(0.01, 960, 0.05, 19200), 192);
        // Too coarse for the step: move by one anyway.
        assert_eq!(raw_for(0.55, 5, 0.5, 10), 6);
        assert_eq!(raw_for(0.52, 5, 0.5, 10), 6);
        assert_eq!(raw_for(0.48, 5, 0.5, 10), 4);
        // Above zero is never dark.
        assert_eq!(raw_for(0.01, 1, 0.1, 10), 1);
        assert_eq!(raw_for(0.0, 1, 0.1, 10), 0);
    }
}
