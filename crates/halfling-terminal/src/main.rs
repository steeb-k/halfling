//! halfling's dropdown terminal. A program of its own, so that what runs in it
//! outlives the shell, started on first use by `halfling-terminal.service`.

mod anim;
mod app;
mod child;
mod hold;
mod line;
mod logic;
mod server;
mod slider;
mod tab;
mod theme;

use std::io;
use std::os::linux::net::SocketAddrExt as _;
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::process::ExitCode;

/// Tells systemd that requests are answered from now on.
fn ready() {
    let Some(path) = std::env::var_os("NOTIFY_SOCKET") else {
        return;
    };
    let sent = UnixDatagram::unbound().and_then(|socket| {
        let address = match path.as_encoded_bytes().strip_prefix(b"@") {
            Some(name) => SocketAddr::from_abstract_name(name)?,
            None => SocketAddr::from_pathname(&path)?,
        };
        socket.send_to_addr(b"READY=1", &address)
    });
    if let Err(error) = sent {
        log::warn!("cannot tell systemd that this is ready: {error}");
    }
}

fn main() -> ExitCode {
    if std::env::args().nth(1).is_some_and(|a| a == "--version") {
        println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    env_logger::Builder::from_env(env_logger::Env::new().filter_or("HALFLING_LOG", "info"))
        .format_timestamp(None)
        .init();
    if std::env::args_os().len() > 1 {
        eprintln!("halfling-terminal takes no arguments; use `halflingctl terminal`");
        return ExitCode::from(2);
    }
    let Some(socket) = halfling_ipc::terminal::socket_path() else {
        log::error!("XDG_RUNTIME_DIR is not set");
        return ExitCode::FAILURE;
    };
    glib::set_prgname(Some("halfling-terminal"));
    if let Err(error) = adw::init() {
        log::error!("cannot start GTK: {error}");
        return ExitCode::FAILURE;
    }

    let (calls, requests) = futures_channel::mpsc::unbounded();
    let _server = match server::Server::start(&socket, calls) {
        Ok(server) => server,
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
            log::error!("a terminal is running already");
            return ExitCode::FAILURE;
        }
        Err(error) => {
            log::error!("{}: {error}", socket.display());
            return ExitCode::FAILURE;
        }
    };

    // Not a GtkApplication: that would offer its actions, pasting among them,
    // to anything on the session bus.
    let main_loop = glib::MainLoop::new(None, false);
    let _app = app::App::start(&main_loop, requests);
    ready();
    main_loop.run();
    ExitCode::SUCCESS
}
