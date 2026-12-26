use std::borrow::Cow;
use std::error::Error as StdError;
use std::fmt;

use crate::controller::DocumentController;
use crate::host::HostServices;

/// What sort of failure an [`Error`] is, to match on, as with [`std::io::ErrorKind`].
///
/// # Examples
///
/// ```
/// use tutti_ara::{Error, ErrorKind};
///
/// fn advice(error: &Error) -> &'static str {
///     match error.kind() {
///         ErrorKind::Busy => "finish what is open, then try again",
///         ErrorKind::NotFound | ErrorKind::InvalidInput => "a bug in this application",
///         ErrorKind::Malformed | ErrorKind::Panicked => "a bug in the plug-in",
///         _ => "tell the user",
///     }
/// }
/// assert_eq!(ErrorKind::NotFound.to_string(), "not found");
/// let error = Error::new(ErrorKind::Busy, "save the song: an edit is open");
/// assert_eq!(advice(&error), "finish what is open, then try again");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ErrorKind {
    /// The plug-in answered `false` or null to a request that was well formed: it declined.
    Refused,
    /// The handle belongs to a controller, a kept value or an initialization that has ended.
    Gone,
    /// The call would break a lifetime rule of the header's: the object has dependents, a kept
    /// value still holds the controller, or an edit cycle or a content reader is open (a forgotten
    /// guard).
    Busy,
    /// An argument breaks a rule ARA or this crate states: a duplicate id, a range, a NUL in a
    /// string, a value the plug-in said it does not support.
    InvalidInput,
    /// The plug-in and this crate share no version of ARA up to the one asked for.
    ///
    /// A second initialization of a factory at another version than the live one is
    /// [`InvalidInput`](Self::InvalidInput) instead.
    Incompatible,
    /// The call names an id the controller does not hold.
    NotFound,
    /// The plug-in does not offer what the call builds on: a flag outside its supported set, a
    /// callback the header lets it omit.
    Unsupported,
    /// The plug-in broke a rule of ARA's ABI or of a header: a `structSize` below the minimum, a
    /// null callback the header makes mandatory, a null or `-1` ref from a `create` call, a string
    /// that is not UTF-8, an enum value the header does not list.
    Malformed,
    /// A panic was caught: the plug-in's call or the app's callback. It is counted in `panics`; the
    /// binding's own state is intact and the controller stays usable (what the plug-in made of the
    /// call is its own).
    Panicked,
    /// A real I/O failure of an archive stream.
    Io,
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Refused => "refused",
            Self::Gone => "gone",
            Self::Busy => "busy",
            Self::InvalidInput => "invalid input",
            Self::Incompatible => "incompatible",
            Self::NotFound => "not found",
            Self::Unsupported => "unsupported",
            Self::Malformed => "malformed",
            Self::Panicked => "panicked",
            Self::Io => "i/o error",
        })
    }
}

/// An error that crossed as text: what it said, and the text of its causes.
#[cfg(feature = "serde")]
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct Text {
    message: String,
    cause: Option<Cause>,
}

#[cfg(feature = "serde")]
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Cause(String);

#[cfg(feature = "serde")]
impl Text {
    pub(crate) fn of_error(error: &(dyn StdError + 'static)) -> Self {
        Self {
            message: error.to_string(),
            cause: Cause::below(error),
        }
    }
}

#[cfg(feature = "serde")]
impl Cause {
    /// The causes of `error`, joined into one text; `None` when it has none.
    fn below(error: &(dyn StdError + 'static)) -> Option<Self> {
        let chain: Vec<String> = std::iter::successors(error.source(), |cause| (*cause).source())
            .map(ToString::to_string)
            .collect();
        (!chain.is_empty()).then(|| Self(chain.join(": ")))
    }
}

#[cfg(feature = "serde")]
impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

#[cfg(feature = "serde")]
impl StdError for Text {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.cause.as_ref().map(|cause| cause as _)
    }
}

#[cfg(feature = "serde")]
impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(feature = "serde")]
impl StdError for Cause {}

/// The kind, the reason and the text of the cause; a cause read back is that text.
#[cfg(feature = "serde")]
mod wire {
    use std::error::Error as StdError;

    use serde::{Deserialize, Serialize};

    use super::{Cause, Error, ErrorKind};

    #[derive(Serialize, Deserialize)]
    #[serde(rename = "Error")]
    struct Wire {
        kind: ErrorKind,
        reason: String,
        cause: Option<Cause>,
    }

    impl Serialize for Error {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            Wire {
                kind: self.kind,
                reason: self.reason.clone().into_owned(),
                cause: Cause::below(self),
            }
            .serialize(serializer)
        }
    }

    impl<'de> Deserialize<'de> for Error {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let Wire {
                kind,
                reason,
                cause,
            } = Wire::deserialize(deserializer)?;
            let mut error = Error::new(kind, reason);
            error.source = cause.map(|cause| Box::new(cause) as Box<dyn StdError + Send + Sync>);
            Ok(error)
        }
    }
}

/// The error of an ARA call: what sort it was, why, and the cause underneath if there is one.
///
/// `Display` prints the [reason](Self::reason) and leaves the cause out. It is `Send + Sync`.
///
/// # Which calls are refused
///
/// The crate checks the ARA rules itself and refuses a call **before** the plug-in sees it: with
/// [`InvalidInput`](ErrorKind::InvalidInput) (a duplicate id, a forbidden argument) or
/// [`Busy`](ErrorKind::Busy) (destroying an object others depend on, a call during an edit cycle).
/// [`Malformed`](ErrorKind::Malformed) is the plug-in's fault. ARA's editing calls return nothing,
/// so [`Refused`](ErrorKind::Refused) comes only from the calls in which a plug-in can answer no.
///
/// With the `serde` feature an error is written as its kind, its reason and the text of its causes.
/// Read back, the cause is that text and no longer its original type.
///
/// # Examples
///
/// Matching on the kind, and leaving the text for people:
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// use tutti_ara::ErrorKind;
///
/// # let main = main_thread();
/// let mut controller = song(main)?;
/// let mut edit = controller.edit()?;
/// // The "Vocals" track still has a region on it.
/// let error = edit.destroy_region_sequence(VOCALS).unwrap_err();
/// match error.kind() {
///     ErrorKind::Busy => println!("remove what depends on it first: {error}"),
///     other => panic!("unexpected {other}"),
/// }
/// # assert_eq!(error.kind(), ErrorKind::Busy);
/// # Ok::<(), tutti_ara::Error>(())
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub struct Error {
    kind: ErrorKind,
    reason: Cow<'static, str>,
    source: Option<Box<dyn StdError + Send + Sync>>,
}

impl Error {
    /// Creates an error with this kind and reason, and no cause.
    ///
    /// For an application that refuses on this crate's behalf, such as one that passes the calls to
    /// another process.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::{Error, ErrorKind};
    ///
    /// let error = Error::new(ErrorKind::Gone, "the plug-in process has exited");
    /// assert_eq!(error.kind(), ErrorKind::Gone);
    /// assert_eq!(error.to_string(), "the plug-in process has exited");
    /// ```
    #[must_use]
    pub fn new(kind: ErrorKind, reason: impl Into<Cow<'static, str>>) -> Self {
        Self {
            kind,
            reason: reason.into(),
            source: None,
        }
    }

    /// An error of `kind` from the call `call`, whose reason reads `"<call>: <what>"`.
    pub(crate) fn in_call(kind: ErrorKind, call: &'static str, what: impl fmt::Display) -> Self {
        Self {
            kind,
            reason: Cow::Owned(format!("{call}: {what}")),
            source: None,
        }
    }

    /// As [`in_call`](Self::in_call), with the error that caused it.
    pub(crate) fn with_source(
        kind: ErrorKind,
        call: &'static str,
        what: impl fmt::Display,
        source: impl StdError + Send + Sync + 'static,
    ) -> Self {
        Self {
            source: Some(Box::new(source)),
            ..Self::in_call(kind, call, what)
        }
    }

    /// A plug-in that broke a rule of ARA's ABI or of a header.
    pub(crate) fn malformed(call: &'static str, what: impl fmt::Display) -> Self {
        Self::in_call(ErrorKind::Malformed, call, what)
    }

    /// A refusal of the binding's own, made before the plug-in was reached.
    pub(crate) fn invalid(call: &'static str, what: impl fmt::Display) -> Self {
        Self::in_call(ErrorKind::InvalidInput, call, what)
    }

    /// Returns what sort of failure it was.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Returns the text `Display` prints, usually `"<call>: <what happened>"`.
    ///
    /// The text is for people. Match on [`kind`](Self::kind) to decide what to do.
    #[must_use]
    pub fn reason(&self) -> &str {
        &self.reason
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

/// The error of [`Initialized::create_controller`](crate::Initialized::create_controller), which
/// gives the [`HostServices`] back.
///
/// The plug-in returned no controller, or the arguments were refused. `Display` says what did not
/// happen, and the cause is the [source](StdError::source), as with [`std::io::IntoInnerError`].
///
/// # Examples
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// use tutti_ara::{DocumentProperties, ErrorKind, HostServices};
///
/// # let main = main_thread();
/// let services = HostServices::builder(NoAudio).build();
/// // A name with a NUL cannot be passed to C.
/// let properties = DocumentProperties::new().with_name("bad\0name");
/// let failed = initialized(main).create_controller(main, services, &properties).unwrap_err();
/// assert_eq!(failed.error().kind(), ErrorKind::InvalidInput);
///
/// // The services come back, to try again with.
/// let (services, _cause) = failed.into_parts();
/// initialized(main).create_controller(main, services, &DocumentProperties::new())?;
/// # Ok::<(), tutti_ara::Error>(())
/// ```
pub struct CreateError {
    pub(crate) services: HostServices,
    pub(crate) error: Error,
}

impl CreateError {
    /// Returns the services the call was given.
    ///
    /// See [`CreateError`] for an example.
    #[must_use]
    pub fn into_inner(self) -> HostServices {
        self.services
    }

    /// Returns the services and the cause.
    ///
    /// See [`CreateError`] for an example.
    #[must_use]
    pub fn into_parts(self) -> (HostServices, Error) {
        (self.services, self.error)
    }

    /// Returns the cause.
    #[must_use]
    pub fn error(&self) -> &Error {
        &self.error
    }
}

impl From<CreateError> for Error {
    fn from(failed: CreateError) -> Self {
        failed.error
    }
}

impl fmt::Debug for CreateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateError")
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for CreateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the document controller was not created")
    }
}

impl StdError for CreateError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.error)
    }
}

/// The error of a `close` that did not close: it gives back what is still open, and says why.
///
/// [`DocumentController::close`] gives back the controller, and
/// [`Initialized::close`](crate::Initialized::close) the initialization. The cause is
/// [`ErrorKind::Busy`] while something still holds it. `?` turns a `CloseError` into that cause.
///
/// See [`Initialized::close`](crate::Initialized::close) for an example.
///
/// # Examples
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// use tutti_ara::ErrorKind;
///
/// # let main = main_thread();
/// let controller = empty(main);
/// match controller.close(main) {
///     Ok(counts) => assert_eq!(counts.panics, 0),
///     Err(still_open) => {
///         assert_eq!(still_open.error().kind(), ErrorKind::Busy);
///         let _controller = still_open.into_inner();
///     }
/// }
/// ```
pub struct CloseError<T = DocumentController> {
    pub(crate) inner: T,
    pub(crate) error: Error,
}

impl<T> CloseError<T> {
    /// Returns what was not closed, still open.
    ///
    /// See [`Initialized::close`](crate::Initialized::close) for an example.
    #[must_use]
    pub fn into_inner(self) -> T {
        self.inner
    }

    /// Returns what was not closed, and the cause.
    ///
    /// See [`Initialized::close`](crate::Initialized::close) for an example.
    #[must_use]
    pub fn into_parts(self) -> (T, Error) {
        (self.inner, self.error)
    }

    /// Returns the cause.
    #[must_use]
    pub fn error(&self) -> &Error {
        &self.error
    }
}

impl<T> From<CloseError<T>> for Error {
    fn from(failed: CloseError<T>) -> Self {
        failed.error
    }
}

impl<T> fmt::Debug for CloseError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloseError")
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl<T> fmt::Display for CloseError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not closed")
    }
}

impl<T> StdError for CloseError<T> {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.error)
    }
}

/// The error for a number that stands for nothing in one of the ARA header's lists.
///
/// # Examples
///
/// ```
/// use tutti_ara::ContentGrade;
///
/// let unknown = ContentGrade::try_from(9).unwrap_err();
/// assert_eq!(unknown.value(), 9);
/// assert_eq!(unknown.to_string(), "unknown ARA content grade 9");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UnknownValue {
    what: &'static str,
    value: i32,
}

impl UnknownValue {
    pub(crate) fn new(what: &'static str, value: i32) -> Self {
        Self { what, value }
    }

    /// The number as it was given.
    #[must_use]
    pub fn value(&self) -> i32 {
        self.value
    }
}

impl fmt::Display for UnknownValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown ARA {} {}", self.what, self.value)
    }
}

impl StdError for UnknownValue {}
