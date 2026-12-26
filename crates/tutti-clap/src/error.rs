//! The crate's error: what sort of failure it was, and why.
//!
//! [`Error`] carries an [`ErrorKind`] (what sort of failure: match on it to decide what to do), a
//! reason (a sentence that names the call and the rule it broke) and, when there is one, a source,
//! as [`std::io::Error`] does. `Display` is the reason and omits the source; walk
//! [`source()`](std::error::Error::source) to print the cause (the loader's error for a library
//! that would not load, an `io::Error` from a state stream, a `Utf8Error`, an
//! [`IncompatibleVersion`]). The table of which call gives which kind is on [`ErrorKind`]; each
//! fallible function's `# Errors` is exact.
//!
//! A call that consumes a plugin and fails gives it back in [`Failed`]: `Failed<Inactive>` from
//! [`activate`](Plugin::activate), `Failed<Active>` from [`deactivate`](Plugin::deactivate),
//! `Failed<S>` from [`close`](Plugin::close). It holds a plugin, so it is `!Send`;
//! [`into_parts`](Failed::into_parts) keeps the `Send + Sync` [`Error`].
//!
//! ```
//! use std::error::Error as _;
//! use tutti_clap::Entry;
//! use tutti_clap::ErrorKind;
//!
//! let error = Entry::open("/no/such/library.clap").unwrap_err();
//! assert_eq!(error.kind(), ErrorKind::Io);
//! // `Display` says what was refused; the cause is the source.
//! assert!(error.to_string().starts_with("open the library: "));
//! assert!(error.to_string().ends_with("(/no/such/library.clap)"));
//! assert!(error.source().is_some());
//! ```

use std::borrow::Cow;
use std::error::Error as StdError;
use std::fmt;
use std::path::Path;

use tutti_units::Losses;

use crate::host::PluginLog;
use crate::logs::Logs;
use crate::plugin::{Plugin, State};
use crate::version::Version;

/// What kind of failure an [`Error`] is, in the style of [`std::io::ErrorKind`].
///
/// The kinds split by whose fault the failure is, so a host can apply a policy: retry what was
/// [`Refused`](Self::Refused), fix what was [`InvalidInput`](Self::InvalidInput), and quarantine a
/// plugin that is [`Malformed`](Self::Malformed). [`Error`]'s message says which argument or rule
/// it was.
///
/// # Which kind, and what to do
///
/// Each call's `# Errors` section is exact. This table gives the whole picture:
///
/// | Kind | Whose fault | A host's policy | Returned by |
/// |---|---|---|---|
/// | [`InvalidInput`](ErrorKind::InvalidInput) | the caller's argument: out of range, a NUL, buffers that do not match the declared ports, an event outside CLAP's range, a `Processor` of another plugin | fix the call | `activate`, `process`, `Plugin::enter_on_main_thread`, `create_plugin`, `Host::new`, `Entry::open` (a path that is not UTF-8), `update_track_info`, the extension setters that check ranges |
/// | [`Refused`](ErrorKind::Refused) | the plugin or library answered `false` (or null) to a well-formed request, including a header's normal "none" | retry, or tell the user | `Entry::open` (`init` false), `create_plugin` (no plugin for a listed id, `init` false), `activate`, `start_processing`, `process` (`CLAP_PROCESS_ERROR`), the extension calls that answer `false`, `gui.resize_hints` and `params_origin.get` (the plugin gives none) |
/// | [`Malformed`](ErrorKind::Malformed) | the plugin broke a rule of CLAP's ABI or a header: a null function in an extension the plugin offers, a string that is not UTF-8, a mandatory field that is null or blank, an answer that cannot be | quarantine the plugin | descriptors, port and parameter scans and reads, the extension calls on a plugin whose extension lacks a function, `Entry::open` (a `clap_entry` that lacks `init`, `deinit` or `get_factory`), `start_processing` |
/// | [`Incompatible`](ErrorKind::Incompatible) | the library's or descriptor's `clap_version` is not compatible ([`Error::clap_version`] has it) | skip the plugin | `Entry::open`, descriptors |
/// | [`NotFound`](ErrorKind::NotFound) | the call names an id or index that does not exist: a port index the plugin lacks, a plugin id the factory does not list, or no `clap_entry` symbol (not a CLAP library) | skip the file, or stop at the last index | `Entry::open`, `create_plugin`, `port` of the audio, note and audio-ports-config extensions |
/// | [`Io`](ErrorKind::Io) | the library path cannot be resolved, the library cannot be loaded (the source is the loader's error), or a state stream's `Write` or `Read` failed (an `io::Error`) | report | `Entry::open`, the state calls |
/// | [`Panicked`](ErrorKind::Panicked) | a panic was caught in app code the call runs: the `Write` or `Read` of a state stream, or a preset-discovery receiver | fix the app code | the state calls, preset discovery |
/// | [`Busy`](ErrorKind::Busy) | the audio-thread role is taken: by another thread (transient: retry later), or by an `AudioThread` that was forgotten (permanent: it never ends), or a background job holds the slot | retry later; for a forgotten `AudioThread`, fix the code that forgot it | `deactivate`, `close`, `Processor::enter`, `Plugin::enter_on_main_thread`, the state calls (only with drafts, while a background job holds the slot) |
/// | [`WrongThread`](ErrorKind::WrongThread) | `Processor::enter` on the plugin's own main thread, or a plugin made off the host's: a setup error, never transient | take the role there with `Plugin::enter_on_main_thread(&mut processor)`, or run the audio callback on another thread; make plugins on the main thread | `Processor::enter`, `create_plugin` |
/// | [`Gone`](ErrorKind::Gone) | the activation this [`Processor`](crate::Processor) belongs to has ended | stop calling it | `Processor::enter` |
/// | [`Unsupported`](ErrorKind::Unsupported) | the plugin does not offer the extension a call builds on (an accessor itself answers `None`) | do without | [`PluginSurround`](crate::PluginSurround), the draft background jobs |
///
/// A `Refused` plugin is working and said no. A `Malformed` one answered something CLAP's header
/// says it must never answer. A host retries or reports the first, and may stop using a plugin
/// after the second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ErrorKind {
    /// The plugin or the library answered `false` (or null) to a request that was well formed: it
    /// declined. A header's normal "none" (the gui's resize hints, a parameter's origin) is a
    /// `Refused` too, and the method says so.
    Refused,
    /// The activation this handle belongs to has ended.
    Gone,
    /// The audio-thread role is taken: by another thread (transient) or by an `AudioThread` that
    /// was forgotten (permanent).
    Busy,
    /// An argument breaks a rule CLAP or this crate states: out of range, a NUL, a buffer that does
    /// not match the declared ports, an event outside CLAP's range.
    InvalidInput,
    /// The call was made on a thread it may not be made on:
    /// [`Processor::enter`](crate::Processor::enter) on the plugin's own main thread (take the role
    /// there with [`Plugin::enter_on_main_thread`](Plugin::enter_on_main_thread)`(&mut processor)`,
    /// or run the audio callback on another thread), or making a plugin off the host's main thread.
    /// It is a setup error, not a transient one.
    WrongThread,
    /// The library is not one this crate can use because of its CLAP version: the entry's or a
    /// descriptor's `clap_version` is not [compatible](Version::is_compatible). The error's
    /// [`clap_version`](Error::clap_version) is that version.
    Incompatible,
    /// The call names an id or an index that does not exist: a port index the plugin does not have,
    /// or the `clap_entry` symbol a library does not export. (A plugin that answers false is
    /// [`Refused`](Self::Refused), and one that lacks a function of an extension it offers is
    /// [`Malformed`](Self::Malformed).)
    NotFound,
    /// The plugin does not offer the extension a call builds on, and CLAP makes it optional (the
    /// accessors answer `None` for an extension itself).
    Unsupported,
    /// The plugin or library broke CLAP's ABI or a rule of a header: a null function in an
    /// extension the plugin offers, a string that is not UTF-8, a null field the header makes
    /// mandatory, an answer that cannot be (a count that is not met, a value out of its range, an
    /// unknown status code). It is the plugin's fault, not a refusal: a host may quarantine such a
    /// plugin. The cause is the [error's source](StdError::source) when there is one (a
    /// `Utf8Error`).
    Malformed,
    /// A panic was caught: the plugin's, or the `Write` or `Read` a state stream runs (its message
    /// is the error's source).
    Panicked,
    /// A real I/O failure: the library path could not be resolved or the library could not be
    /// loaded, or a state stream's `Write` or `Read` failed. The error's source is the cause: an
    /// `io::Error` for a path or a stream, the loader's own error for a library that would not
    /// load.
    Io,
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Refused => "refused",
            Self::Gone => "gone",
            Self::Busy => "busy",
            Self::InvalidInput => "invalid input",
            Self::WrongThread => "wrong thread",
            Self::Incompatible => "incompatible",
            Self::NotFound => "not found",
            Self::Unsupported => "unsupported",
            Self::Malformed => "malformed",
            Self::Panicked => "panicked",
            Self::Io => "i/o error",
        })
    }
}

/// The CLAP version of a library or plugin this crate cannot use: the source of an
/// [`ErrorKind::Incompatible`] error, found with [`Error::clap_version`].
///
/// # Examples
///
/// ```
/// use tutti_clap::IncompatibleVersion;
/// use tutti_clap::Version;
///
/// let draft = Version { major: 0, minor: 9, revision: 0 };
/// let found = IncompatibleVersion::new(draft);
/// assert_eq!(found.found(), draft);
/// assert_eq!(found.to_string(), "CLAP 0.9.0 is not compatible with CLAP 1.2.10");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IncompatibleVersion {
    found: Version,
}

impl IncompatibleVersion {
    /// Creates the error for the version `found`; the binding's own is [`Version::CURRENT`].
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn new(found: Version) -> Self {
        Self { found }
    }

    /// Returns the version the plugin or library reports.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn found(self) -> Version {
        self.found
    }
}

impl fmt::Display for IncompatibleVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "CLAP {} is not compatible with CLAP {}",
            self.found,
            Version::CURRENT
        )
    }
}

impl StdError for IncompatibleVersion {}

/// Why a call failed: what kind of failure, a sentence about it, and sometimes a cause.
///
/// `Display` is the [reason](Self::reason). It is `Send + Sync`, so it goes into an `anyhow::Error`
/// or a `Box<dyn Error + Send + Sync>`.
///
/// # Examples
///
/// ```
/// use tutti_clap::Entry;
/// use tutti_clap::ErrorKind;
///
/// let error = Entry::open("/no/such/library.clap").unwrap_err();
/// assert_eq!(error.kind(), ErrorKind::Io);
/// assert!(!error.reason().is_empty());
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub struct Error {
    kind: ErrorKind,
    reason: Cow<'static, str>,
    source: Option<Box<dyn StdError + Send + Sync>>,
    /// What a plugin that was never handed out logged; `None` for no message and none lost. Boxed,
    /// to keep the error small.
    logs: Option<Box<Logged>>,
}

#[derive(Debug)]
struct Logged {
    messages: Vec<PluginLog>,
    lost: Losses,
}

impl Error {
    /// An error of `kind` from the call `call`, whose reason reads `"<call>: <what>"`. The call is
    /// a required argument, so a reason that does not name its call cannot be written.
    pub(crate) fn new(kind: ErrorKind, call: &'static str, what: impl fmt::Display) -> Self {
        Self {
            kind,
            reason: Cow::Owned(format!("{call}: {what}")),
            source: None,
            logs: None,
        }
    }

    /// The error with `path`, the file the call was about, after its reason.
    pub(crate) fn naming(mut self, path: &Path) -> Self {
        self.reason = Cow::Owned(format!("{} ({})", self.reason, path.display()));
        self
    }

    /// An error whose whole reason is a literal, so that making it allocates nothing: for the audio
    /// thread. Written through [`static_error!`], which joins the call and the text at compile
    /// time.
    pub(crate) const fn borrowed(kind: ErrorKind, reason: &'static str) -> Self {
        Self {
            kind,
            reason: Cow::Borrowed(reason),
            source: None,
            logs: None,
        }
    }

    /// As [`new`](Self::new), with the error that caused it.
    pub(crate) fn with_source(
        kind: ErrorKind,
        call: &'static str,
        what: impl fmt::Display,
        source: impl StdError + Send + Sync + 'static,
    ) -> Self {
        Self {
            source: Some(Box::new(source)),
            ..Self::new(kind, call, what)
        }
    }

    /// A plugin that broke a rule of CLAP's ABI or of a header.
    pub(crate) fn malformed(call: &'static str, what: impl fmt::Display) -> Self {
        Self::new(ErrorKind::Malformed, call, what)
    }

    /// The error of a plugin or library whose `clap_version` is not compatible.
    pub(crate) fn incompatible(
        call: &'static str,
        what: impl fmt::Display,
        found: Version,
    ) -> Self {
        Self::with_source(
            ErrorKind::Incompatible,
            call,
            what,
            IncompatibleVersion::new(found),
        )
    }

    /// The error of a plugin that was never handed out, with what it logged.
    pub(crate) fn with_logs(mut self, logs: &Logs) -> Self {
        let logged = Logged {
            messages: logs.drain(),
            lost: logs.losses(),
        };
        if !logged.messages.is_empty() || logged.lost != Losses::ZERO {
            self.logs = Some(Box::new(logged));
        }
        self
    }

    /// Returns the `clap.log` messages of a plugin that failed to be made, oldest first: often why
    /// it failed. They are those of a [`create_plugin`](crate::PluginFactory::create_plugin) that
    /// failed, up to and including the plugin's `destroy`; every other error has none, as its
    /// plugin keeps its own ([`Plugin::plugin_logs`]).
    #[must_use]
    pub fn plugin_logs(&self) -> &[PluginLog] {
        self.logs.as_deref().map_or(&[], |logged| &logged.messages)
    }

    /// Returns how many of that plugin's messages [`plugin_logs`](Self::plugin_logs) does not have,
    /// as [`Counts::plugin_logs_lost`](crate::Counts::plugin_logs_lost) counts them.
    #[must_use]
    pub fn plugin_logs_lost(&self) -> Losses {
        self.logs
            .as_deref()
            .map_or(Losses::ZERO, |logged| logged.lost)
    }

    /// Returns what kind of failure it was.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Returns the whole text `Display` prints, in the form `"<call>: <what happened>"` (for
    /// example `"show the gui: the plugin has no such function"`), so an error that passed through
    /// `?` still names the call that failed. The text is for people: match on [`kind`](Self::kind)
    /// to decide what to do.
    #[must_use]
    pub fn reason(&self) -> &str {
        &self.reason
    }

    /// Returns the CLAP version of the plugin or library, for an [`ErrorKind::Incompatible`] error.
    ///
    /// # Examples
    ///
    /// ```no_run
    ///
    /// # use tutti_clap::Entry;
    /// # use tutti_clap::ErrorKind;
    /// let error = Entry::open("/usr/lib/clap/old.clap").unwrap_err();
    /// if error.kind() == ErrorKind::Incompatible {
    ///     println!("the library speaks CLAP {}", error.clap_version().unwrap());
    /// }
    /// ```
    #[must_use]
    pub fn clap_version(&self) -> Option<Version> {
        self.source
            .as_deref()?
            .downcast_ref::<IncompatibleVersion>()
            .map(|found| found.found())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source
            .as_deref()
            .map(|e| e as &(dyn StdError + 'static))
    }
}

/// An [`Error`] of `kind` from the call `call` with the text `what`, both literals, joined at
/// compile time into `"<call>: <what>"`: it allocates nothing, so the audio thread may make it.
macro_rules! static_error {
    ($kind:expr, $call:literal, $what:literal) => {
        $crate::error::Error::borrowed($kind, concat!($call, ": ", $what))
    };
}
pub(crate) use static_error;

/// A call that would have consumed a plugin but failed: it returns the plugin, and says why.
///
/// [`Plugin::activate`] gives back a `Failed<Inactive>`, [`Plugin::deactivate`] a `Failed<Active>`
/// and [`Plugin::close`] a `Failed<S>` (with an [`ErrorKind::Busy`] cause while the role is taken
/// or a job is in flight), each the plugin in the state it was in. The type is generic over the
/// plugin's state as [`std::io::IntoInnerError`] is over its writer.
///
/// `Display` says what did not happen and the cause is the [source](StdError::source), so a chain
/// printer shows each once. It holds a [`Plugin`], so it is `!Send`:
/// [`into_parts`](Self::into_parts) keeps the cause, an [`Error`], which is `Send + Sync`, and so
/// does `From<Failed<S>> for Error` (so `?` converts it).
///
/// # Examples
///
/// ```
/// # use tutti_clap::ErrorKind;
/// # use tutti_clap::{Active, Inactive, Plugin, Processor};
/// # use tutti_clap::EventCapacity;
/// # use tutti_clap::tutti_buffers::MaxBlock;
/// # use tutti_clap::tutti_units::{SampleRate, Samples};
/// /// Retries an activation that the plugin refused, with a smaller block.
/// fn activate(mut plugin: Plugin<Inactive>) -> Option<(Plugin<Active>, Processor)> {
///     for block in [4096, 1024, 256] {
///         match plugin.activate::<f32>(
///             SampleRate::new(48_000.0)?,
///             Samples::new(1),
///             MaxBlock::new(Samples::new(block))?,
///             EventCapacity::new(64, 4096),
///         ) {
///             Ok(active) => return Some(active),
///             Err(error) if error.error().kind() == ErrorKind::Refused => plugin = error.into_inner(),
///             Err(_) => return None,
///         }
///     }
///     None
/// }
/// # let _: fn(Plugin<Inactive>) -> Option<(Plugin<Active>, Processor)> = activate;
/// ```
///
/// A `Failed` has the plugin, so it cannot cross threads:
///
/// ```compile_fail,E0277
/// fn is_send<T: Send>() {}
/// is_send::<tutti_clap::Failed<tutti_clap::Inactive>>();
/// ```
pub struct Failed<S: State> {
    pub(crate) plugin: Plugin<S>,
    pub(crate) error: Error,
    pub(crate) what: &'static str,
}

impl<S: State> Failed<S> {
    pub(crate) fn new(plugin: Plugin<S>, error: Error, what: &'static str) -> Self {
        Self {
            plugin,
            error,
            what,
        }
    }

    /// Returns the plugin, in the state it was in.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::{Active, Inactive, Plugin};
    ///
    /// fn stop(plugin: Plugin<Active>) -> Result<Plugin<Inactive>, Plugin<Active>> {
    ///     plugin.deactivate().map_err(|failed| failed.into_inner())
    /// }
    ///
    /// # let _ = stop;
    /// ```
    #[must_use]
    pub fn into_inner(self) -> Plugin<S> {
        self.plugin
    }

    /// Returns the plugin and why the call failed.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::{Active, Error, Inactive, Plugin};
    ///
    /// fn stop(plugin: Plugin<Active>) -> Result<Plugin<Inactive>, (Plugin<Active>, Error)> {
    ///     plugin.deactivate().map_err(|failed| failed.into_parts())
    /// }
    ///
    /// # let _ = stop;
    /// ```
    #[must_use]
    pub fn into_parts(self) -> (Plugin<S>, Error) {
        (self.plugin, self.error)
    }

    /// Returns why the call failed.
    #[must_use]
    pub fn error(&self) -> &Error {
        &self.error
    }
}

/// Drops the plugin and keeps the cause, as [`Failed::into_parts`] does; use `into_parts` to keep
/// the plugin. It makes `?` work in a function that returns [`Error`] (as `io::IntoInnerError<W>`
/// converts into `io::Error`), and from there into `anyhow` or a `Box<dyn Error + Send + Sync>`.
impl<S: State> From<Failed<S>> for Error {
    fn from(failed: Failed<S>) -> Self {
        failed.error
    }
}

impl<S: State> fmt::Debug for Failed<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Failed")
            .field("plugin", &self.plugin)
            .field("error", &self.error)
            .finish()
    }
}

impl<S: State> fmt::Display for Failed<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.what)
    }
}

impl<S: State> StdError for Failed<S> {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.error)
    }
}
/// A number CLAP gives no meaning to, from a `TryFrom` of one of CLAP's enums.
///
/// ```
/// use tutti_clap::StateContext;
///
/// let unknown = StateContext::try_from(9).unwrap_err();
/// assert_eq!(unknown.value(), 9);
/// assert_eq!(unknown.to_string(), "CLAP defines no state context 9");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UnknownValue {
    what: &'static str,
    value: i64,
}

impl UnknownValue {
    pub(crate) fn new(what: &'static str, value: impl Into<i64>) -> Self {
        Self {
            what,
            value: value.into(),
        }
    }

    /// The number as it was given.
    #[must_use]
    pub fn value(&self) -> i64 {
        self.value
    }
}

impl std::fmt::Display for UnknownValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CLAP defines no {} {}", self.what, self.value)
    }
}

impl std::error::Error for UnknownValue {}
