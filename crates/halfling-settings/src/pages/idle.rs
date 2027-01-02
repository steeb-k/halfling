//! What happens when nobody is at the machine, on the Power page: a group of
//! waits for each power source. Each wait is chosen from a list of minutes,
//! with Never last.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use halfling_config::edit::{Edit, Scalar};
use halfling_config::{Config, IdleTimes};

use crate::store::Store;

/// The minutes on offer. A value from the file that is not among them is
/// offered too, while it is set.
const STEPS: [u32; 11] = [1, 2, 3, 5, 10, 15, 20, 30, 45, 60, 120];

/// One of the waits: its key in the config, and what the row says.
struct Wait {
    key: &'static str,
    title: &'static str,
    get: fn(&IdleTimes) -> u32,
}

const WAITS: [Wait; 4] = [
    Wait {
        key: "dim_after",
        title: "Dim the screen",
        get: |times| times.dim_after,
    },
    Wait {
        key: "display_off_after",
        title: "Turn off the screen",
        get: |times| times.display_off_after,
    },
    Wait {
        key: "lock_after",
        title: "Lock",
        get: |times| times.lock_after,
    },
    Wait {
        key: "sleep_after",
        title: "Sleep",
        get: |times| times.sleep_after,
    },
];

/// The two power sources, as `[idle]` names them.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Battery,
    PluggedIn,
}

impl Source {
    fn table(self) -> &'static str {
        match self {
            Self::Battery => "battery",
            Self::PluggedIn => "plugged_in",
        }
    }

    fn times(self, config: &Config) -> IdleTimes {
        match self {
            Self::Battery => config.idle.battery,
            Self::PluggedIn => config.idle.plugged_in,
        }
    }
}

/// Every key the timers write, for the page to reset.
pub fn keys() -> Vec<Vec<&'static str>> {
    [Source::Battery, Source::PluggedIn]
        .into_iter()
        .flat_map(|source| {
            WAITS
                .iter()
                .map(move |wait| vec!["idle", source.table(), wait.key])
        })
        .collect()
}

fn label(minutes: u32) -> String {
    match minutes {
        0 => "Never".into(),
        1 => "1 minute".into(),
        minutes => format!("{minutes} minutes"),
    }
}

/// The minutes to offer when `current` is set: the steps, and it, and Never.
fn offered(current: u32) -> Vec<u32> {
    let mut minutes = STEPS.to_vec();
    if current != 0 && !minutes.contains(&current) {
        minutes.push(current);
        minutes.sort_unstable();
    }
    minutes.push(0);
    minutes
}

/// Whether dimming comes too late to be seen: the screen is off by then.
fn dim_skipped(times: &IdleTimes) -> bool {
    times.dim_after != 0
        && times.display_off_after != 0
        && times.dim_after >= times.display_off_after
}

struct Row {
    row: adw::ComboRow,
    /// The minutes behind each entry of the list.
    minutes: RefCell<Vec<u32>>,
}

/// The group of waits of one power source.
pub struct Timers {
    pub group: adw::PreferencesGroup,
    source: Source,
    rows: Vec<Row>,
    store: Rc<Store>,
    written: Rc<dyn Fn()>,
    syncing: Cell<bool>,
}

impl Timers {
    pub fn new(store: &Rc<Store>, written: Rc<dyn Fn()>, source: Source) -> Rc<Self> {
        let group = adw::PreferencesGroup::new();
        let rows = WAITS
            .iter()
            .map(|wait| {
                let row = adw::ComboRow::new();
                row.set_title(wait.title);
                group.add(&row);
                Row {
                    row,
                    minutes: RefCell::default(),
                }
            })
            .collect();
        let timers = Rc::new(Self {
            group,
            source,
            rows,
            store: store.clone(),
            written,
            syncing: Cell::default(),
        });
        timers.refresh();
        for (at, row) in timers.rows.iter().enumerate() {
            let weak = Rc::downgrade(&timers);
            row.row.connect_selected_notify(move |row| {
                if let Some(timers) = weak.upgrade()
                    && !timers.syncing.get()
                {
                    timers.chosen(at, row.selected() as usize);
                }
            });
        }
        timers
    }

    /// Shows what the config says.
    pub fn refresh(&self) {
        let times = self.source.times(&self.store.loaded().config);
        self.syncing.set(true);
        for (wait, row) in WAITS.iter().zip(&self.rows) {
            let current = (wait.get)(&times);
            let minutes = offered(current);
            if *row.minutes.borrow() != minutes {
                let labels: Vec<_> = minutes.iter().map(|&m| label(m)).collect();
                let labels: Vec<_> = labels.iter().map(String::as_str).collect();
                row.row.set_model(Some(&gtk::StringList::new(&labels)));
                row.minutes.replace(minutes.clone());
            }
            if let Some(at) = minutes.iter().position(|&m| m == current) {
                row.row.set_selected(at as u32);
            }
            // Said where it matters, so that a missing dim is no surprise.
            let skipped = wait.key == "dim_after" && dim_skipped(&times);
            row.row.set_subtitle(if skipped {
                "Not used: the screen turns off first"
            } else {
                ""
            });
        }
        self.syncing.set(false);
    }

    fn chosen(&self, at: usize, entry: usize) {
        let Some(&minutes) = self.rows[at].minutes.borrow().get(entry) else {
            return;
        };
        let edit = Edit::set(
            ["idle", self.source.table(), WAITS[at].key],
            Scalar::Int(minutes.into()),
        );
        match self.store.change(&[edit]) {
            Ok(()) => {
                self.group.set_description(None);
                (self.written)();
            }
            Err(message) => {
                self.group
                    .set_description(Some(&gtk::glib::markup_escape_text(&format!(
                        "{} was not changed: {message}",
                        WAITS[at].title
                    ))));
            }
        }
        // Back to what applies.
        self.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_minutes_with_never_last() {
        assert_eq!(offered(5), [1, 2, 3, 5, 10, 15, 20, 30, 45, 60, 120, 0]);
        // A value somebody wrote by hand stays on the list, in its place.
        assert_eq!(offered(7)[..6], [1, 2, 3, 5, 7, 10]);
        assert_eq!(offered(0).last(), Some(&0));
        assert_eq!(offered(0).len(), STEPS.len() + 1);
    }

    #[test]
    fn nothing_on_the_page_says_seconds() {
        for minutes in [0, 1, 2, 45, 120] {
            let text = label(minutes);
            assert!(!text.to_lowercase().contains("second"), "{text}");
        }
        for wait in &WAITS {
            assert!(!wait.title.to_lowercase().contains("second"));
        }
        assert_eq!(label(1), "1 minute");
        assert_eq!(label(5), "5 minutes");
        assert_eq!(label(0), "Never");
    }

    #[test]
    fn dimming_after_the_screen_is_off_is_said() {
        let times = |dim, off| IdleTimes {
            dim_after: dim,
            display_off_after: off,
            ..IdleTimes::default()
        };
        assert!(dim_skipped(&times(5, 5)));
        assert!(dim_skipped(&times(10, 5)));
        assert!(!dim_skipped(&times(4, 5)));
        assert!(!dim_skipped(&times(5, 0)));
        assert!(!dim_skipped(&times(0, 5)));
    }

    #[test]
    fn every_key_is_one_the_config_knows() {
        let mut config = Config::default();
        config.idle.battery.dim_after = 77;
        let toml::Value::Table(table) = toml::Value::try_from(&config).unwrap() else {
            panic!("a config is a table");
        };
        for key in keys() {
            let mut at = &toml::Value::Table(table.clone());
            for part in &key {
                at = at.get(part).unwrap_or_else(|| panic!("{key:?} is no key"));
            }
            assert!(at.is_integer());
        }
        assert_eq!(keys().len(), 8);
    }
}
