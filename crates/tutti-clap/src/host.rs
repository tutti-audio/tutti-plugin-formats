//! `clap_host` (host.h): what a host tells a plugin about itself, and what the plugin asks of it.

use std::ffi::CString;
use std::fmt;
use std::sync::Arc;

use bitflags::bitflags;
use tutti_rt_main_thread::MainThreadMarker;

use crate::error::{Error, ErrorKind, Operation};
use crate::plugin::InstanceId;

/// The default capacity of a plugin's command queue, in commands: [`Host::command_capacity`].
pub const DEFAULT_COMMAND_CAPACITY: usize = 256;

pub(crate) type Notify = Arc<dyn Fn(InstanceId) + Send + Sync>;

/// A host: the facts every plugin made with it is told, and the wake it gives the app.
///
/// A `Host` is made on the main thread and never leaves it (`!Send`), so every plugin of one `Host` shares
/// one main thread.
///
/// # Examples
///
/// ```
/// use tutti_clap::host::Host;
/// use tutti_rt_main_thread::MainThreadMarker;
///
/// // SAFETY: this example's thread stands in for the main thread.
/// let main = unsafe { MainThreadMarker::new_unchecked() };
/// let host = Host::new(main, "my-host", Some("me"), None, "0.1")?.command_capacity(64);
/// assert_eq!(host.command_capacity_value(), 64);
/// # Ok::<(), tutti_clap::Error>(())
/// ```
pub struct Host {
    pub(crate) main: MainThreadMarker,
    pub(crate) name: CString,
    pub(crate) vendor: Option<CString>,
    pub(crate) url: Option<CString>,
    pub(crate) version: CString,
    pub(crate) notify: Option<Notify>,
    command_capacity: usize,
}

fn c_string(text: &str) -> Result<CString, Error> {
    CString::new(text).map_err(|e| {
        Error::with_source(
            Operation::CreateHost,
            ErrorKind::InvalidInput,
            "a host string holds a NUL byte",
            e,
        )
    })
}

impl Host {
    /// A host named `name` at `version`; `vendor` and `url` are optional (host.h makes only the name and the
    /// version mandatory).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when a string holds a NUL byte.
    pub fn new(
        main: MainThreadMarker,
        name: &str,
        vendor: Option<&str>,
        url: Option<&str>,
        version: &str,
    ) -> Result<Host, Error> {
        Ok(Host {
            main,
            name: c_string(name)?,
            vendor: vendor.map(c_string).transpose()?,
            url: url.map(c_string).transpose()?,
            version: c_string(version)?,
            notify: None,
            command_capacity: DEFAULT_COMMAND_CAPACITY,
        })
    }

    /// Sets the wake the app gets when a plugin raises a notice off the main thread: `f` is called with the
    /// plugin's id after a notice is raised, at most once between two
    /// [`take_notices`](crate::plugin::Plugin::take_notices).
    ///
    /// `f` may run on the audio thread (`request_process` and `request_callback` come from `process`), so
    /// it must not allocate, lock or wait: unpark a thread, write an eventfd. A panic in `f` is caught and
    /// counted in [`Plugin::panicked`](crate::plugin::Plugin::panicked).
    #[must_use]
    pub fn notify(mut self, f: impl Fn(InstanceId) + Send + Sync + 'static) -> Host {
        self.notify = Some(Arc::new(f));
        self
    }

    /// Sets the capacity of the main-thread command queue of each plugin made with this host (the default is
    /// [`DEFAULT_COMMAND_CAPACITY`]).
    #[must_use]
    pub fn command_capacity(mut self, capacity: usize) -> Host {
        self.command_capacity = capacity;
        self
    }

    /// The command-queue capacity set with [`command_capacity`](Self::command_capacity).
    #[must_use]
    pub fn command_capacity_value(&self) -> usize {
        self.command_capacity
    }
}

impl fmt::Debug for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Host")
            .field("name", &self.name)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

bitflags! {
    /// What a plugin asked of the host through `clap_host` itself (host.h).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    pub struct Requests: u32 {
        /// `request_restart`: deactivate and activate the plugin.
        const RESTART = 1;
        /// `request_process`: the plugin wants `process` to be called (it is asleep).
        const PROCESS = 2;
        /// `request_callback`: call [`on_main_thread`](crate::plugin::Plugin::on_main_thread).
        const CALLBACK = 4;
    }
}

/// What a plugin told the host since the last [`take_notices`](crate::plugin::Plugin::take_notices).
///
/// A notice is a level, not a count: raising one twice before a take is one notice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Notices {
    /// The plugin's requests of the host.
    pub requests: Requests,
}
