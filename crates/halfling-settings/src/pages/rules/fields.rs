//! Every property of a rule, as data: its config key, what it is called and
//! what kind of control sets it. Each has an unset state.

/// The kind of control, and so the shape of the value.
#[derive(Debug, Clone, Copy)]
pub enum Kind {
    /// Not set, on or off.
    Flag,
    /// Not set, or one of these: (value, label).
    Choice(&'static [(&'static str, &'static str)]),
    Whole {
        min: f64,
        max: f64,
        start: f64,
    },
    Number {
        min: f64,
        max: f64,
        step: f64,
        digits: u32,
        start: f64,
    },
    /// An output or workspace name.
    Name(Suggest),
    Color,
    Gradient,
    /// A proportion, pixels, or the window's own choice.
    Size,
    Position,
    Corners,
    /// The shadow's `x` and `y`, which go together.
    Offset,
}

#[derive(Debug, Clone, Copy)]
pub enum Suggest {
    Outputs,
    Workspaces,
}

#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub key: &'static str,
    pub title: &'static str,
    pub kind: Kind,
}

pub struct Section {
    pub title: &'static str,
    pub fields: &'static [Field],
}

const fn field(key: &'static str, title: &'static str, kind: Kind) -> Field {
    Field { key, title, kind }
}

const fn pixels(key: &'static str, title: &'static str) -> Field {
    let kind = Kind::Whole {
        min: 0.0,
        max: 65535.0,
        start: 300.0,
    };
    field(key, title, kind)
}

const fn number(
    key: &'static str,
    title: &'static str,
    (min, max, step, start): (f64, f64, f64, f64),
) -> Field {
    let digits = if step < 0.1 {
        2
    } else if step < 1.0 {
        1
    } else {
        0
    };
    let kind = Kind::Number {
        min,
        max,
        step,
        digits,
        start,
    };
    field(key, title, kind)
}

macro_rules! colors {
    ($table:literal) => {
        [
            field(
                concat!($table, ".active_color"),
                "Active color",
                Kind::Color,
            ),
            field(
                concat!($table, ".inactive_color"),
                "Inactive color",
                Kind::Color,
            ),
            field(
                concat!($table, ".urgent_color"),
                "Urgent color",
                Kind::Color,
            ),
            field(
                concat!($table, ".active_gradient"),
                "Active gradient",
                Kind::Gradient,
            ),
            field(
                concat!($table, ".inactive_gradient"),
                "Inactive gradient",
                Kind::Gradient,
            ),
            field(
                concat!($table, ".urgent_gradient"),
                "Urgent gradient",
                Kind::Gradient,
            ),
        ]
    };
}

macro_rules! line {
    ($table:literal) => {{
        const C: [Field; 6] = colors!($table);
        &[
            field(concat!($table, ".enabled"), "Shown", Kind::Flag),
            number(concat!($table, ".width"), "Width", (0.0, 65535.0, 0.5, 4.0)),
            C[0],
            C[1],
            C[2],
            C[3],
            C[4],
            C[5],
        ]
    }};
}

const TAB_INDICATOR: [Field; 6] = colors!("tab_indicator");

pub const SECTIONS: &[Section] = &[
    Section {
        title: "Opening",
        fields: &[
            field("open_floating", "Open floating", Kind::Flag),
            field("open_maximized", "Open maximized", Kind::Flag),
            field(
                "open_maximized_to_edges",
                "Open maximized to edges",
                Kind::Flag,
            ),
            field("open_fullscreen", "Open fullscreen", Kind::Flag),
            field("open_focused", "Focus when opening", Kind::Flag),
            field(
                "open_on_output",
                "Open on output",
                Kind::Name(Suggest::Outputs),
            ),
            field(
                "open_on_workspace",
                "Open on workspace",
                Kind::Name(Suggest::Workspaces),
            ),
            field("default_column_width", "Default width", Kind::Size),
            field("default_window_height", "Default height", Kind::Size),
            field(
                "default_floating_position",
                "Floating position",
                Kind::Position,
            ),
            field(
                "default_column_display",
                "Column display",
                Kind::Choice(&[("normal", "Normal"), ("tabbed", "Tabbed")]),
            ),
        ],
    },
    Section {
        title: "Size limits",
        fields: &[
            pixels("min_width", "Minimum width"),
            pixels("max_width", "Maximum width"),
            pixels("min_height", "Minimum height"),
            pixels("max_height", "Maximum height"),
        ],
    },
    Section {
        title: "Looks",
        fields: &[
            number("opacity", "Opacity", (0.0, 1.0, 0.05, 0.9)),
            field("corner_radius", "Corner radius", Kind::Corners),
            field("clip_to_geometry", "Clip to rounded shape", Kind::Flag),
            field(
                "draw_border_with_background",
                "Draw border with background",
                Kind::Flag,
            ),
            field("tiled_state", "Tell the window it is tiled", Kind::Flag),
        ],
    },
    Section {
        title: "Focus ring",
        fields: line!("focus_ring"),
    },
    Section {
        title: "Border",
        fields: line!("border"),
    },
    Section {
        title: "Shadow",
        fields: &[
            field("shadow.enabled", "Shown", Kind::Flag),
            field("shadow.offset", "Offset", Kind::Offset),
            number("shadow.softness", "Softness", (0.0, 1024.0, 1.0, 30.0)),
            number("shadow.spread", "Spread", (-1024.0, 1024.0, 1.0, 5.0)),
            field("shadow.draw_behind_window", "Behind the window", Kind::Flag),
            field("shadow.color", "Color", Kind::Color),
            field("shadow.inactive_color", "Inactive color", Kind::Color),
        ],
    },
    Section {
        title: "Tab indicator",
        fields: &TAB_INDICATOR,
    },
    Section {
        title: "Background effect",
        fields: &[
            field("background_effect.blur", "Blur", Kind::Flag),
            field("background_effect.xray", "X-Ray", Kind::Flag),
            number("background_effect.noise", "Noise", (0.0, 1.0, 0.01, 0.02)),
            number(
                "background_effect.saturation",
                "Saturation",
                (0.0, 10.0, 0.1, 1.0),
            ),
        ],
    },
    Section {
        title: "Popups",
        fields: &[
            number("popups.opacity", "Popup opacity", (0.0, 1.0, 0.05, 0.9)),
            field("popups.corner_radius", "Popup corner radius", Kind::Corners),
            field("popups.background_effect.blur", "Popup blur", Kind::Flag),
            field("popups.background_effect.xray", "Popup X-Ray", Kind::Flag),
            number(
                "popups.background_effect.noise",
                "Popup noise",
                (0.0, 1.0, 0.01, 0.02),
            ),
            number(
                "popups.background_effect.saturation",
                "Popup saturation",
                (0.0, 10.0, 0.1, 1.0),
            ),
        ],
    },
    Section {
        title: "Behavior",
        fields: &[
            field(
                "block_out_from",
                "Hide from captures",
                // halfling's own recordings are screen captures to niri; only
                // what goes through the portal counts as a screencast.
                Kind::Choice(&[
                    ("screencast", "Screen sharing only"),
                    ("screen-capture", "All captures and recordings"),
                ]),
            ),
            field("variable_refresh_rate", "Variable refresh rate", Kind::Flag),
            number(
                "scroll_factor",
                "Scroll speed factor",
                (0.0, 100.0, 0.1, 1.0),
            ),
            field(
                "baba_is_float",
                "Bob Up and Down (Baba Is Float)",
                Kind::Flag,
            ),
        ],
    },
];

#[cfg(test)]
mod tests {
    use halfling_config::rules::{Timing, WindowRule};

    use super::*;

    fn example(kind: Kind) -> &'static str {
        match kind {
            Kind::Flag => "true",
            Kind::Choice(options) => match options[0].0 {
                "normal" => "\"tabbed\"",
                _ => "\"screencast\"",
            },
            Kind::Whole { .. } => "3",
            Kind::Number { .. } => "0.5",
            Kind::Name(_) | Kind::Color => "\"x\"",
            Kind::Gradient => "{ from = \"red\", to = \"blue\" }",
            Kind::Size => "0.5",
            Kind::Position => "{ x = 1.0, y = 2.0, relative_to = \"top\" }",
            Kind::Corners => "[1.0, 2.0, 3.0, 4.0]",
            Kind::Offset => "{ x = 1.0, y = 2.0 }",
        }
    }

    #[test]
    fn every_field_is_a_property_of_a_rule() {
        let all = || SECTIONS.iter().flat_map(|section| section.fields);
        let mut rule = WindowRule::default();
        for field in all() {
            let text = format!("v = {}", example(field.kind));
            let value = text.parse::<toml::Table>().unwrap().remove("v").unwrap();
            rule = rule
                .with(field.key, Some(value))
                .unwrap_or_else(|error| panic!("{}: {error}", field.key));
            assert!(rule.get(field.key).is_some(), "{}", field.key);
            // Said beside the control.
            let _ = Timing::of(field.key);
        }
        // And nothing a rule can hold is without a control.
        for (key, _) in rule.properties() {
            let under = |field: &Field| key.starts_with(&format!("{}.", field.key));
            assert!(all().any(|f| key == f.key || under(f)), "{key}");
        }
    }
}
