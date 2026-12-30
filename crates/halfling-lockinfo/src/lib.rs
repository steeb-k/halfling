//! What the lock screen, the shell and the settings application all need to
//! know: whether the session is locked, and which ways of unlocking can work.
//! No GTK, and nothing here claims a device or authenticates anybody.

pub mod daemon;
pub mod factors;
pub mod locker;
pub mod logind;
pub mod marker;
pub mod pam_service;
pub mod supervise;
pub mod user;
