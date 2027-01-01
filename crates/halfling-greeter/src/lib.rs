//! halfling's login screen, a greeter for greetd. Everything here is plain
//! Rust and tested; the program in `main.rs` draws it.

use halfling_config::Accent;
use halfling_config::wallpaper::DEFAULT_SEED;
use halfling_screen::generated::{self, Spec};

pub mod accounts;
pub mod ipc;
pub mod machine;
pub mod niri;
pub mod remember;
pub mod runtime;
pub mod sessions;
pub mod workers;

/// What goes behind the login screen, before and after a user is picked: the
/// default arrangement of halfling's own wallpaper, whatever anybody's
/// wallpaper is. Only the accent is somebody's.
pub fn wallpaper(size: (i32, i32), scale: f64, accent: Accent) -> Spec {
    let size = generated::physical(size, scale);
    Spec::new(size, scale, DEFAULT_SEED, accent).clear_of_the_prompt()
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
    fn the_wallpaper_is_always_the_default_one() {
        let amber = Accent::default();
        let blue = Accent::parse("blue").unwrap();
        let one = wallpaper((1280, 800), 1.5, amber);
        assert_eq!(
            (one.seed, one.width, one.height),
            (DEFAULT_SEED, 1920, 1200)
        );
        assert_eq!((one.right, one.bottom), (0, 0));
        // The accent is all a user changes.
        let other = wallpaper((1280, 800), 1.5, blue);
        assert_eq!(
            Spec {
                accent: one.accent,
                ..other
            },
            one
        );
        assert_ne!(other, one);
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
