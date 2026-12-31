//! halfling's login screen, a greeter for greetd. Everything here is plain
//! Rust and tested; the program in `main.rs` draws it.

pub mod accounts;
pub mod ipc;
pub mod machine;
pub mod niri;
pub mod remember;
pub mod runtime;
pub mod sessions;
pub mod workers;

/// Below this height, in logical pixels, the screen has no room to spare for
/// the logo.
pub const LOGO_LEAST_HEIGHT: i32 = 600;

/// Whether the logo stands on a screen of this height.
pub fn logo_fits(height: i32) -> bool {
    height >= LOGO_LEAST_HEIGHT
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_logo_needs_a_screen_high_enough() {
        // 1280x800 at scale 2 and at scale 1.
        assert!(!super::logo_fits(400));
        assert!(super::logo_fits(800));
        assert!(super::logo_fits(super::LOGO_LEAST_HEIGHT));
        assert!(!super::logo_fits(super::LOGO_LEAST_HEIGHT - 1));
    }
}
