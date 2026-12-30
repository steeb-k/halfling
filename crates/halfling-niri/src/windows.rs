//! The open windows, as the rule picker and the rule editor see them.

use std::io;
use std::time::Duration;

use halfling_config::rules::Candidate;

use crate::Niri;

/// Somebody may take their time over pointing at a window.
pub const PICK_PATIENCE: Duration = Duration::from_secs(600);

/// One open window and where it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OpenWindow {
    pub id: u64,
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub workspace: Option<Place>,
    pub is_floating: bool,
    pub is_focused: bool,
    pub is_urgent: bool,
    /// The front window of a workspace on the focused output.
    pub is_active: bool,
    /// Its size in logical pixels.
    pub size: (i32, i32),
}

/// A workspace and its output.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    pub index: u8,
    pub name: Option<String>,
    pub output: Option<String>,
}

impl Place {
    /// `Workspace 2`, or its name; with the output if there is more than one.
    pub fn label(&self, with_output: bool) -> String {
        let name = self
            .name
            .clone()
            .unwrap_or_else(|| format!("Workspace {}", self.index));
        match &self.output {
            Some(output) if with_output => format!("{name} on {output}"),
            _ => name,
        }
    }
}

impl OpenWindow {
    pub fn candidate(&self) -> Candidate {
        Candidate {
            app_id: self.app_id.clone(),
            title: self.title.clone(),
            is_floating: self.is_floating,
            is_focused: self.is_focused,
            is_active: self.is_active,
            is_urgent: self.is_urgent,
        }
    }

    /// What to call it: its title, or else its app id.
    pub fn label(&self) -> &str {
        [&self.title, &self.app_id]
            .into_iter()
            .flatten()
            .map(|text| text.trim())
            .find(|text| !text.is_empty())
            .unwrap_or("Untitled window")
    }
}

/// niri's windows and workspaces together, by output, workspace and place in
/// the row of columns, floating windows last.
pub(crate) fn join(
    windows: Vec<niri_ipc::Window>,
    workspaces: Vec<niri_ipc::Workspace>,
) -> Vec<OpenWindow> {
    let focused_output = workspaces
        .iter()
        .find(|workspace| workspace.is_focused)
        .and_then(|workspace| workspace.output.clone());
    let mut all: Vec<_> = windows
        .into_iter()
        .map(|window| {
            let workspace = workspaces
                .iter()
                .find(|workspace| Some(workspace.id) == window.workspace_id);
            let is_active = workspace.is_some_and(|workspace| {
                workspace.output == focused_output && workspace.active_window_id == Some(window.id)
            });
            let column = window.layout.pos_in_scrolling_layout;
            let order = (
                workspace.map(|w| (w.output.clone(), w.idx)),
                column.is_none(),
                column,
                window.id,
            );
            let open = OpenWindow {
                id: window.id,
                app_id: window.app_id,
                title: window.title,
                workspace: workspace.map(|workspace| Place {
                    index: workspace.idx,
                    name: workspace.name.clone(),
                    output: workspace.output.clone(),
                }),
                is_floating: window.is_floating,
                is_focused: window.is_focused,
                is_urgent: window.is_urgent,
                is_active,
                size: window.layout.window_size,
            };
            (order, open)
        })
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all.into_iter().map(|(_, window)| window).collect()
}

/// What the running niri says of its windows and named workspaces.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Desktop {
    pub windows: Vec<OpenWindow>,
    pub workspace_names: Vec<String>,
}

impl Niri {
    /// Blocks.
    pub fn desktop(&self) -> io::Result<Desktop> {
        let windows = match self.ask(niri_ipc::Request::Windows)? {
            niri_ipc::Response::Windows(windows) => windows,
            other => return Err(crate::unexpected(&other)),
        };
        let workspaces = match self.ask(niri_ipc::Request::Workspaces)? {
            niri_ipc::Response::Workspaces(workspaces) => workspaces,
            other => return Err(crate::unexpected(&other)),
        };
        let mut workspace_names: Vec<_> = workspaces
            .iter()
            .filter_map(|workspace| workspace.name.clone())
            .collect();
        workspace_names.sort();
        workspace_names.dedup();
        Ok(Desktop {
            windows: join(windows, workspaces),
            workspace_names,
        })
    }

    /// The window that has the keyboard. Blocks.
    pub fn focused_window(&self) -> io::Result<Option<u64>> {
        match self.ask(niri_ipc::Request::FocusedWindow)? {
            niri_ipc::Response::FocusedWindow(window) => Ok(window.map(|window| window.id)),
            other => Err(crate::unexpected(&other)),
        }
    }

    /// Has niri's crosshair pick a window. `None` for Escape, a click that is
    /// not on a window, a later pick, or nothing within [`PICK_PATIENCE`].
    /// Blocks until then.
    pub fn pick_window(&self) -> io::Result<Option<u64>> {
        let answer = match self.ask_within(niri_ipc::Request::PickWindow, PICK_PATIENCE) {
            Err(error) if error.kind() == io::ErrorKind::TimedOut => return Ok(None),
            answer => answer?,
        };
        match answer {
            niri_ipc::Response::PickedWindow(window) => Ok(window.map(|window| window.id)),
            other => Err(crate::unexpected(&other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: u64, workspace: u64, column: Option<(usize, usize)>) -> niri_ipc::Window {
        let column = column.map_or("null".into(), |(c, r)| format!("[{c},{r}]"));
        serde_json::from_str(&format!(
            r#"{{"id":{id},"title":"t{id}","app_id":null,"pid":1,"workspace_id":{workspace},
                "is_focused":false,"is_floating":{},"is_urgent":false,"focus_timestamp":null,
                "layout":{{"pos_in_scrolling_layout":{column},"tile_size":[1.0,1.0],
                "window_size":[300,200],"tile_pos_in_workspace_view":null,
                "window_offset_in_tile":[0.0,0.0]}}}}"#,
            column == "null"
        ))
        .unwrap()
    }

    fn workspace(id: u64, idx: u8, focused: bool, active: u64) -> niri_ipc::Workspace {
        serde_json::from_str(&format!(
            r#"{{"id":{id},"idx":{idx},"name":null,"output":"eDP-1","is_urgent":false,
                "is_active":{focused},"is_focused":{focused},"active_window_id":{active}}}"#
        ))
        .unwrap()
    }

    #[test]
    fn windows_are_ordered_and_placed() {
        let windows = vec![
            window(1, 20, Some((1, 1))),
            window(2, 10, None),
            window(3, 10, Some((2, 1))),
            window(4, 10, Some((1, 1))),
        ];
        let workspaces = vec![workspace(20, 2, false, 1), workspace(10, 1, true, 3)];
        let open = join(windows, workspaces);
        let ids: Vec<_> = open.iter().map(|w| w.id).collect();
        assert_eq!(ids, [4, 3, 2, 1]);
        // Active is per workspace of the focused output.
        let active: Vec<_> = open.iter().filter(|w| w.is_active).map(|w| w.id).collect();
        assert_eq!(active, [3, 1]);
        assert_eq!(open[0].size, (300, 200));
        assert_eq!(open[0].label(), "t4");
        let place = open[3].workspace.as_ref().unwrap();
        assert_eq!(place.label(false), "Workspace 2");
        assert_eq!(place.label(true), "Workspace 2 on eDP-1");
    }
}
