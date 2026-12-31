//! Whether niri can fill the column when a window asks to be maximized (patch
//! `0012`). Unpatched niri rejects the setting, and with it the whole config.

use std::path::Path;

use crate::Niri;
use crate::install::{Validation, validate_with_niri};
use crate::render::MAXIMIZE_REQUEST;

/// Whether this niri takes the setting, asked of `niri validate`.
pub fn understood(validate: &dyn Fn(&Path) -> Validation) -> bool {
    let answer = crate::gestures::ask(MAXIMIZE_REQUEST, validate);
    matches!(answer, Some(Validation::Valid))
}

/// Whether the niri that will read the files has the patch: what the running
/// one says, and if none can be asked, what `niri validate` takes.
pub fn supported() -> bool {
    match Niri::from_env().features() {
        Ok(features) => features.maximize_request,
        Err(_) => understood(&validate_with_niri),
    }
}
