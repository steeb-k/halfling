//! niri's memory of the size and position that the user last gave windows
//! (patch `0016`). Unpatched niri rejects the setting, and with it the
//! whole config.

use std::io;
use std::path::Path;

use serde_json::{Value, json};

use crate::Niri;
use crate::install::{Validation, validate_with_niri};
use crate::render::REMEMBER_SIZES;
use crate::socket::{self, PATIENCE};

/// Whether this niri takes the setting, asked of `niri validate`.
pub fn understood(validate: &dyn Fn(&Path) -> Validation) -> bool {
    let answer = crate::gestures::ask(REMEMBER_SIZES, validate);
    matches!(answer, Some(Validation::Valid))
}

/// Whether the niri that will read the files has the patch: what the running
/// one says, and if none can be asked, what `niri validate` takes.
pub fn supported() -> bool {
    match Niri::from_env().features() {
        Ok(features) => features.window_memory,
        Err(_) => understood(&validate_with_niri),
    }
}

impl Niri {
    /// Has niri forget the sizes and positions of all windows. Blocks.
    pub fn forget_window_sizes(&self) -> io::Result<()> {
        if !self.features()?.window_memory {
            return Err(io::Error::other("this niri does not remember window sizes"));
        }
        let _: Value = socket::send(self.path()?, &json!("ForgetWindowSizes"), PATIENCE)?
            .map_err(io::Error::other)?;
        Ok(())
    }
}
