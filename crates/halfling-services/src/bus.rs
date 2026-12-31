//! The calls a service makes to a system daemon, so that what decides them can
//! be tried against a fake.
//!
//! Arguments and answers may carry secrets and are never logged.

use glib::Variant;

/// Why a daemon did not do something. Neither part repeats an argument.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Failure {
    /// The D-Bus error name, empty for a failure on this side.
    pub name: String,
    pub message: String,
}

impl Failure {
    pub(crate) fn from_error(mut error: glib::Error) -> Self {
        let name = gio::DBusError::remote_error(&error)
            .map(Into::into)
            .unwrap_or_default();
        gio::DBusError::strip_remote_error(&mut error);
        Self {
            name,
            message: error.message().to_owned(),
        }
    }
}

pub(crate) type Done = Box<dyn FnOnce(Result<Variant, Failure>)>;

pub(crate) trait Bus {
    fn call(
        &self,
        path: &str,
        interface: &str,
        method: &str,
        arguments: Option<Variant>,
        done: Done,
    );
}

/// One daemon on the system bus.
pub(crate) struct System(pub &'static str);

impl Bus for System {
    fn call(
        &self,
        path: &str,
        interface: &str,
        method: &str,
        arguments: Option<Variant>,
        done: Done,
    ) {
        let name = self.0;
        let (path, interface, method) = (path.to_owned(), interface.to_owned(), method.to_owned());
        gio::bus_get(
            gio::BusType::System,
            gio::Cancellable::NONE,
            move |bus| match bus {
                Ok(bus) => bus.call(
                    Some(name),
                    &path,
                    &interface,
                    &method,
                    arguments.as_ref(),
                    None,
                    gio::DBusCallFlags::NONE,
                    // Pairing and connecting wait for people.
                    120_000,
                    gio::Cancellable::NONE,
                    move |result| done(result.map_err(Failure::from_error)),
                ),
                Err(error) => done(Err(Failure::from_error(error))),
            },
        );
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use std::cell::RefCell;

    use super::*;

    pub struct Call {
        #[allow(dead_code)] // Read by only some of the tests.
        pub path: String,
        pub method: String,
        pub arguments: Option<Variant>,
        done: Option<Done>,
    }

    /// Notes what is asked; the test answers when it likes.
    #[derive(Default)]
    pub struct Fake(pub RefCell<Vec<Call>>);

    impl Bus for Fake {
        fn call(&self, path: &str, _: &str, method: &str, arguments: Option<Variant>, done: Done) {
            self.0.borrow_mut().push(Call {
                path: path.into(),
                method: method.into(),
                arguments,
                done: Some(done),
            });
        }
    }

    impl Fake {
        pub fn methods(&self) -> Vec<String> {
            self.0.borrow().iter().map(|c| c.method.clone()).collect()
        }

        /// Answers the oldest unanswered call of `method`.
        pub fn answer(&self, method: &str, result: Result<Variant, Failure>) {
            let done = self
                .0
                .borrow_mut()
                .iter_mut()
                .find(|call| call.method == method && call.done.is_some())
                .and_then(|call| call.done.take());
            done.unwrap_or_else(|| panic!("no unanswered {method}"))(result);
        }

        pub fn arguments(&self, method: &str) -> Variant {
            self.0
                .borrow()
                .iter()
                .rev()
                .find(|call| call.method == method)
                .and_then(|call| call.arguments.clone())
                .unwrap_or_else(|| panic!("no {method}"))
        }
    }

    pub fn unit() -> Result<Variant, Failure> {
        Ok(Variant::tuple_from_iter(std::iter::empty::<Variant>()))
    }

    pub fn refused(name: &str) -> Result<Variant, Failure> {
        Err(Failure {
            name: name.into(),
            message: "refused".into(),
        })
    }
}
