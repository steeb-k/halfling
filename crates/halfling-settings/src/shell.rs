//! Talking to the shell and to niri, off the main loop.

use std::os::unix::net::UnixStream;

use gtk::{gio, glib};
use halfling_ipc::{Request, Response};

/// Runs `work` on another thread and hands its result to `then` on this one.
pub fn background<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    then: impl FnOnce(T) + 'static,
) {
    let task = gio::spawn_blocking(work);
    glib::spawn_future_local(async move {
        // `Err` only if `work` panicked, which the panic has reported.
        if let Ok(result) = task.await {
            then(result);
        }
    });
}

/// Sends one request. Blocks.
pub fn ask(request: &Request) -> Result<Response, String> {
    hold(request).map(|(response, _)| response)
}

/// Sends one request and keeps the connection. Blocks.
pub fn hold(request: &Request) -> Result<(Response, UnixStream), String> {
    let socket = halfling_ipc::socket_path().ok_or("XDG_RUNTIME_DIR is not set")?;
    halfling_ipc::send_holding(&socket, request)
        .map(|(response, _, stream)| (response, stream))
        .map_err(|error| error.to_string())
}
