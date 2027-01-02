//! niri's memory of the size and position that the user last gave windows
//! (patch `0016`).

use std::io;

use serde_json::{Value, json};

use crate::Niri;
use crate::socket::{self, PATIENCE};

impl Niri {
    /// Has niri forget the sizes and positions of all windows. Blocks.
    pub fn forget_window_sizes(&self) -> io::Result<()> {
        let _: Value = socket::send(self.path()?, &json!("ForgetWindowSizes"), PATIENCE)?
            .map_err(io::Error::other)?;
        Ok(())
    }
}
