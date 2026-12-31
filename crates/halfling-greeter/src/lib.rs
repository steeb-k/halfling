//! halfling's login screen, a greeter for greetd. Everything here is plain
//! Rust and tested; the program in `main.rs` draws it.

use halfling_screen::backdrop::LoginSource;

pub mod accounts;
pub mod ipc;
pub mod machine;
pub mod niri;
pub mod remember;
pub mod runtime;
pub mod sessions;
pub mod workers;

/// What goes behind the login screen for a user, or before one is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behind {
    /// halfling's own wallpaper, drawn here, in this arrangement.
    Generated(u32),
    /// The blurred copy the user's shell left.
    Copy,
    Nothing,
}

/// By what the user's shell said, whether it left a copy, and the system's own
/// arrangement if its wallpaper is halfling's (`system`). The user's files are
/// not looked at for this: only what their shell left where it may.
pub fn behind(said: Option<LoginSource>, has_copy: bool, system: Option<u32>) -> Behind {
    match said {
        Some(LoginSource::Generated(seed)) => Behind::Generated(seed),
        Some(LoginSource::Plain) => Behind::Nothing,
        None if has_copy => Behind::Copy,
        None => system.map_or(Behind::Nothing, Behind::Generated),
    }
}

/// Below this height, in logical pixels, the screen has no room to spare for
/// the logo.
pub const LOGO_LEAST_HEIGHT: i32 = 600;

/// Whether the logo stands on a screen of this height.
pub fn logo_fits(height: i32) -> bool {
    height >= LOGO_LEAST_HEIGHT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_behind_the_login_screen() {
        let said = Some(LoginSource::Generated(9));
        assert_eq!(behind(said, false, Some(3)), Behind::Generated(9));
        assert_eq!(behind(said, false, None), Behind::Generated(9));
        let plain = Some(LoginSource::Plain);
        assert_eq!(behind(plain, false, Some(3)), Behind::Nothing);
        assert_eq!(behind(None, true, Some(3)), Behind::Copy);
        // Before a user is chosen, and for one who has left nothing.
        assert_eq!(behind(None, false, Some(3)), Behind::Generated(3));
        assert_eq!(behind(None, false, None), Behind::Nothing);
    }

    #[test]
    fn the_logo_needs_a_screen_high_enough() {
        // 1280x800 at scale 2 and at scale 1.
        assert!(!super::logo_fits(400));
        assert!(super::logo_fits(800));
        assert!(super::logo_fits(super::LOGO_LEAST_HEIGHT));
        assert!(!super::logo_fits(super::LOGO_LEAST_HEIGHT - 1));
    }
}
