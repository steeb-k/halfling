//! What the list holds, and where the card goes.

use halfling_services::apps::App;

/// One row: an application, or one of its actions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub action: Option<String>,
    pub title: String,
    pub subtitle: Option<String>,
    pub icon: Option<String>,
    /// An application with actions that can be brought out.
    pub can_expand: bool,
}

impl Row {
    /// What a screen reader calls it.
    pub fn label(&self) -> String {
        match &self.subtitle {
            Some(subtitle) => format!("{}, {subtitle}", self.title),
            None => self.title.clone(),
        }
    }
}

/// The rows for the applications at `results`, with the actions of the one
/// `expanded` under it.
pub fn rows(
    apps: &[App],
    results: &[usize],
    expanded: Option<&str>,
    show_actions: bool,
) -> Vec<Row> {
    let mut rows = Vec::with_capacity(results.len());
    for app in results.iter().filter_map(|&at| apps.get(at)) {
        let actions = show_actions && !app.actions.is_empty();
        let out = actions && expanded == Some(app.id.as_str());
        rows.push(Row {
            id: app.id.clone(),
            action: None,
            title: app.name.clone(),
            subtitle: app.description().map(str::to_owned),
            icon: app.icon.clone(),
            can_expand: actions && !out,
        });
        if out {
            rows.extend(app.actions.iter().map(|action| Row {
                id: app.id.clone(),
                action: Some(action.id.clone()),
                title: action.name.clone(),
                subtitle: None,
                icon: action.icon.clone(),
                can_expand: false,
            }));
        }
    }
    rows
}

/// The widest and highest the card gets.
const WIDTH: i32 = 576;
const HEIGHT: i32 = 520;

/// Where the card goes on a surface the size of the output, its margins
/// included: across the middle, starting in the upper third. (x, y, width,
/// height).
pub fn place(width: i32, height: i32) -> (i32, i32, i32, i32) {
    let card_width = WIDTH.min(width);
    let top = height * 15 / 100;
    let card_height = HEIGHT.min(height - top);
    ((width - card_width) / 2, top, card_width, card_height)
}

#[cfg(test)]
mod tests {
    use halfling_services::apps::Action;

    use super::*;

    fn apps() -> Vec<App> {
        let action = |id: &str| Action {
            id: id.into(),
            name: id.to_uppercase(),
            ..Action::default()
        };
        vec![
            App {
                id: "a".into(),
                name: "A".into(),
                comment: Some("First".into()),
                actions: vec![action("new"), action("private")],
                ..App::default()
            },
            App {
                id: "b".into(),
                name: "B".into(),
                ..App::default()
            },
        ]
    }

    #[test]
    fn actions_follow_their_application_when_out() {
        let apps = apps();
        let closed = rows(&apps, &[1, 0], None, true);
        assert_eq!(closed.len(), 2);
        assert!(!closed[0].can_expand && closed[1].can_expand);
        assert_eq!(closed[1].label(), "A, First");
        let out = rows(&apps, &[0, 1], Some("a"), true);
        let titles: Vec<_> = out.iter().map(|row| row.title.as_str()).collect();
        assert_eq!(titles, ["A", "NEW", "PRIVATE", "B"]);
        assert_eq!(out[1].action.as_deref(), Some("new"));
        assert!(!out[0].can_expand);
        // Turned off.
        let off = rows(&apps, &[0], Some("a"), false);
        assert_eq!(off.len(), 1);
        assert!(!off[0].can_expand);
        // A result for an application that has gone is left out.
        assert!(rows(&apps, &[7], None, true).is_empty());
    }

    #[test]
    fn the_card_starts_in_the_upper_third() {
        assert_eq!(place(1528, 861), (476, 129, 576, 520));
        let (x, y, width, height) = place(400, 500);
        assert_eq!((x, width), (0, 400));
        assert!(y < 500 / 3 && y + height <= 500);
    }
}
