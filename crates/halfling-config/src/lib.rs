//! halfling's configuration: schema, defaults, layered loading and validation.
//!
//! Three layers, later wins per key: the defaults compiled in here, the system
//! file (what Nix writes), and the user file. No GTK.

pub mod accent;
pub mod capture;
pub mod edit;
pub mod gestures;
mod load;
pub mod logo;
pub mod niri;
mod origin;
pub mod palettes;
mod paths;
pub mod power;
pub mod prompt;
pub mod rules;
mod schema;
pub mod shortcuts;
pub mod strftime;
pub mod terminal;
pub mod wallpaper;
pub mod watch;
mod weather;
pub mod xkb;

pub use accent::Accent;
pub use gestures::Gestures;
pub use load::{ConfigError, Loaded, RETIRED_KEYS, Warning, is_retired, load, load_layers};
pub use origin::{Origin, Origins};
pub use paths::{LOCAL_CONFIG, Paths, SYSTEM_CONFIG, SYSTEM_CONFIG_ENV};
pub use power::{Power, PowerAction, PowerMode};
pub use schema::{
    Appearance, Audio, Bar, Brightness, Capture, Clipboard, Clock, ColorScheme, Config, Greeter,
    Idle, IdleTimes, Launcher, Lock, Module, Notifications, Osd, Part, PopupPosition, Position,
    VideoFormat,
};
pub use schema::{HISTORY_SIZES, IMAGE_SIZES, MAX_TEXT_BYTES, RECORDING_LIMITS};
pub use terminal::{CursorShape, Terminal, TerminalAnimation};
pub use wallpaper::Wallpaper;
pub use weather::{Weather, WeatherUnits};

impl Config {
    /// The config as TOML, for `halflingctl config show`.
    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).expect("the schema is representable in TOML")
    }
}
