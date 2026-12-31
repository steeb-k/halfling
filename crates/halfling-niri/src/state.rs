//! Turning niri's events into what the shell shows.

use std::collections::{BTreeMap, BTreeSet};

use niri_ipc::Event;
use niri_ipc::state::{EventStreamState, EventStreamStatePart};

/// Everything the shell shows about niri, per output.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Keyed by output (connector) name, such as `eDP-1`.
    pub outputs: BTreeMap<String, OutputState>,
    /// The ids of every window there is.
    pub windows: BTreeSet<u64>,
    /// Those that ask for attention.
    pub urgent: BTreeSet<u64>,
    /// Whether the overview is open.
    pub overview: bool,
    /// The window in front on the focused workspace asks for a password.
    pub password_prompt: bool,
}

/// Whether windows of this application ask for passwords: polkit's agents, the
/// keyring's and GnuPG's.
fn asks_for_passwords(app_id: &str) -> bool {
    let id = app_id.to_ascii_lowercase();
    ["polkit", "policykit", "pinentry", "gcr-prompter"]
        .iter()
        .any(|part| id.contains(part))
}

impl Snapshot {
    /// The focused output's name, and the window in front there.
    pub fn focused(&self) -> Option<(&str, Option<u64>)> {
        self.outputs.iter().find_map(|(name, output)| {
            let workspace = output.workspaces.iter().find(|ws| ws.focused)?;
            Some((name.as_str(), workspace.active_window))
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutputState {
    /// In niri's order.
    pub workspaces: Vec<Workspace>,
    /// Title of the focused window of this output's visible workspace.
    pub window_title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    /// Stable for the workspace's lifetime.
    pub id: u64,
    /// Position on its output, as used by `focus-workspace`.
    pub index: u8,
    pub name: Option<String>,
    /// Visible on its output.
    pub active: bool,
    /// Has keyboard focus; at most one across all outputs.
    pub focused: bool,
    pub urgent: bool,
    /// The window in front on it.
    pub active_window: Option<u64>,
}

/// Accumulates events.
#[derive(Default)]
pub(crate) struct Tracker {
    state: EventStreamState,
}

impl Tracker {
    pub(crate) fn apply(&mut self, event: Event) {
        self.state.apply(event);
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        let mut workspaces: Vec<_> = self.state.workspaces.workspaces.values().collect();
        workspaces.sort_by_key(|ws| ws.idx);

        let mut snapshot = Snapshot {
            windows: self.state.windows.windows.keys().copied().collect(),
            urgent: (self.state.windows.windows.values())
                .filter(|window| window.is_urgent)
                .map(|window| window.id)
                .collect(),
            overview: self.state.overview.is_open,
            ..Snapshot::default()
        };
        for ws in workspaces {
            // Without an output there is no bar to show it on.
            let Some(output) = &ws.output else { continue };
            if ws.is_focused {
                snapshot.password_prompt = ws
                    .active_window_id
                    .and_then(|id| self.state.windows.windows.get(&id))
                    .and_then(|window| window.app_id.as_deref())
                    .is_some_and(asks_for_passwords);
            }
            let output = snapshot.outputs.entry(output.clone()).or_default();
            if ws.is_active {
                // The window may not be known yet: niri can announce it as
                // active just before describing it.
                output.window_title = ws
                    .active_window_id
                    .and_then(|id| self.state.windows.windows.get(&id))
                    .and_then(|window| window.title.clone());
            }
            output.workspaces.push(Workspace {
                id: ws.id,
                index: ws.idx,
                name: ws.name.clone(),
                active: ws.is_active,
                focused: ws.is_focused,
                urgent: ws.is_urgent,
                active_window: ws.active_window_id,
            });
        }
        snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Events as niri sends them on the wire.
    fn apply(tracker: &mut Tracker, json: &str) {
        tracker.apply(serde_json::from_str(json).unwrap());
    }

    fn workspace(id: u64, idx: u8, output: &str, active: bool, window: Option<u64>) -> String {
        let window = window.map_or("null".into(), |id| id.to_string());
        format!(
            r#"{{"id":{id},"idx":{idx},"name":null,"output":"{output}","is_urgent":false,
                "is_active":{active},"is_focused":false,"active_window_id":{window}}}"#
        )
    }

    fn window(id: u64, title: &str, workspace: u64) -> String {
        format!(
            r#"{{"id":{id},"title":"{title}","app_id":"app","pid":1,"workspace_id":{workspace},
                "is_focused":false,"is_floating":false,"is_urgent":false,"focus_timestamp":null,
                "layout":{{"pos_in_scrolling_layout":null,"tile_size":[1.0,1.0],
                "window_size":[1,1],"tile_pos_in_workspace_view":null,
                "window_offset_in_tile":[0.0,0.0]}}}}"#
        )
    }

    fn two_outputs() -> Tracker {
        let mut tracker = Tracker::default();
        let workspaces = [
            workspace(7, 2, "eDP-1", false, Some(11)),
            workspace(3, 1, "eDP-1", true, Some(10)),
            workspace(9, 1, "DP-1", true, None),
        ]
        .join(",");
        apply(
            &mut tracker,
            &format!(r#"{{"WorkspacesChanged":{{"workspaces":[{workspaces}]}}}}"#),
        );
        let windows = [window(10, "Editor", 3), window(11, "Browser", 7)].join(",");
        apply(
            &mut tracker,
            &format!(r#"{{"WindowsChanged":{{"windows":[{windows}]}}}}"#),
        );
        tracker
    }

    #[test]
    fn workspaces_are_grouped_by_output_in_index_order() {
        let snapshot = two_outputs().snapshot();
        let ids = |name: &str| -> Vec<u64> {
            snapshot.outputs[name]
                .workspaces
                .iter()
                .map(|ws| ws.id)
                .collect()
        };
        assert_eq!(ids("eDP-1"), [3, 7]);
        assert_eq!(ids("DP-1"), [9]);
    }

    #[test]
    fn title_follows_the_visible_workspace() {
        let mut tracker = two_outputs();
        let title =
            |tracker: &Tracker, name: &str| tracker.snapshot().outputs[name].window_title.clone();
        assert_eq!(title(&tracker, "eDP-1").as_deref(), Some("Editor"));
        assert_eq!(title(&tracker, "DP-1"), None);

        apply(
            &mut tracker,
            r#"{"WorkspaceActivated":{"id":7,"focused":true}}"#,
        );
        assert_eq!(title(&tracker, "eDP-1").as_deref(), Some("Browser"));
        let laptop = &tracker.snapshot().outputs["eDP-1"];
        assert!(!laptop.workspaces[0].active);
        assert!(laptop.workspaces[1].active && laptop.workspaces[1].focused);

        apply(&mut tracker, r#"{"WindowClosed":{"id":11}}"#);
        assert_eq!(title(&tracker, "eDP-1"), None);
    }

    #[test]
    fn the_overview_is_followed() {
        let mut tracker = two_outputs();
        assert!(!tracker.snapshot().overview);
        for open in [true, false] {
            apply(
                &mut tracker,
                &format!(r#"{{"OverviewOpenedOrClosed":{{"is_open":{open}}}}}"#),
            );
            assert_eq!(tracker.snapshot().overview, open);
        }
    }

    #[test]
    fn urgency_is_followed() {
        let mut tracker = two_outputs();
        for urgent in [true, false] {
            apply(
                &mut tracker,
                &format!(r#"{{"WindowUrgencyChanged":{{"id":11,"urgent":{urgent}}}}}"#),
            );
            assert_eq!(tracker.snapshot().urgent.contains(&11), urgent);
        }
    }

    #[test]
    fn a_password_prompt_in_front_is_known() {
        let mut tracker = two_outputs();
        apply(
            &mut tracker,
            r#"{"WorkspaceActivated":{"id":3,"focused":true}}"#,
        );
        assert!(!tracker.snapshot().password_prompt);
        for (id, asks) in [
            ("polkit-gnome-authentication-agent-1", true),
            ("org.kde.polkit-kde-authentication-agent-1", true),
            ("gcr-prompter", true),
            ("Pinentry-gtk", true),
            ("kitty", false),
        ] {
            let prompt = window(10, "Authenticate", 3).replace(r#""app""#, &format!("{id:?}"));
            apply(
                &mut tracker,
                &format!(r#"{{"WindowOpenedOrChanged":{{"window":{prompt}}}}}"#),
            );
            assert_eq!(tracker.snapshot().password_prompt, asks, "{id}");
        }
    }

    #[test]
    fn an_active_window_not_yet_described_has_no_title() {
        let mut tracker = two_outputs();
        apply(
            &mut tracker,
            r#"{"WorkspaceActiveWindowChanged":{"workspace_id":9,"active_window_id":99}}"#,
        );
        assert_eq!(tracker.snapshot().outputs["DP-1"].window_title, None);
        let opened = window(99, "New", 9);
        apply(
            &mut tracker,
            &format!(r#"{{"WindowOpenedOrChanged":{{"window":{opened}}}}}"#),
        );
        assert_eq!(
            tracker.snapshot().outputs["DP-1"].window_title.as_deref(),
            Some("New")
        );
    }
}
