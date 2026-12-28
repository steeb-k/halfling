//! A system bus call that does not hold up the main loop.

use glib::Variant;

pub(crate) fn call_system(
    name: &'static str,
    path: &str,
    interface: &'static str,
    method: &'static str,
    parameters: Variant,
    done: impl FnOnce(Result<Variant, glib::Error>) + 'static,
) {
    let path = path.to_owned();
    gio::bus_get(
        gio::BusType::System,
        gio::Cancellable::NONE,
        move |bus| match bus {
            Ok(bus) => bus.call(
                Some(name),
                &path,
                interface,
                method,
                Some(&parameters),
                None,
                gio::DBusCallFlags::NONE,
                -1,
                gio::Cancellable::NONE,
                done,
            ),
            Err(error) => done(Err(error)),
        },
    );
}
