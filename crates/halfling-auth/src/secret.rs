//! A buffer for a password: wiped when dropped, and never printed.

use std::sync::atomic::{Ordering, compiler_fence};

/// Longer than any password, and than PAM accepts (512).
pub const LONGEST: usize = 1024;

/// Never grows, so that no unwiped copy is left behind by a reallocation.
pub struct Secret(Vec<u8>);

impl Default for Secret {
    fn default() -> Self {
        Self::new()
    }
}

impl Secret {
    /// Empty, with room for [`LONGEST`] bytes.
    pub fn new() -> Self {
        Self(Vec::with_capacity(LONGEST))
    }

    /// `None` if `bytes` is too long.
    pub fn copy_of(bytes: &[u8]) -> Option<Self> {
        (bytes.len() <= LONGEST).then(|| {
            let mut secret = Self::new();
            secret.0.extend_from_slice(bytes);
            secret
        })
    }

    pub fn zeroed(length: usize) -> Option<Self> {
        (length <= LONGEST).then(|| {
            let mut secret = Self::new();
            secret.0.resize(length, 0);
            secret
        })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

pub fn wipe(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: a valid, exclusive reference. Volatile so that the write is
        // not removed as dead.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}
