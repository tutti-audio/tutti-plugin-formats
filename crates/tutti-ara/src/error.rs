use std::borrow::Cow;
use std::error::Error as StdError;
use std::fmt;

use crate::controller::DocumentController;
use crate::host::HostServices;

/// What kind of failure an [`Error`] is, in the style of [`std::io::ErrorKind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ErrorKind {
    /// The plug-in answered `false` or null to a request that was well formed: it declined.
    Refused,
    /// The handle belongs to a controller, a kept value or an initialization that has ended.
    Gone,
    /// The call would break a lifetime rule of the header's: the object has dependents, a kept value
    /// still holds the controller, or an edit cycle or a content reader is open (a forgotten guard).
    Busy,
    /// An argument breaks a rule ARA or this crate states: a duplicate id, a range, a NUL in a string, a
    /// value the plug-in said it does not support.
    InvalidInput,
    /// No generation both sides speak: the plug-in's range and the generations the binding speaks (up to the
    /// one asked for) share none. A second initialization of a factory that picks another generation than the
    /// live one is [`InvalidInput`](Self::InvalidInput).
    Incompatible,
    /// The call names an id the controller does not hold.
    NotFound,
    /// The plug-in does not offer what the call builds on: a flag outside its supported set, a callback the
    /// header lets it omit.
    Unsupported,
    /// The plug-in broke a rule of ARA's ABI or of a header: a `structSize` below the minimum, a null
    /// callback the header makes mandatory, a null or `-1` ref from a `create` call, a string that is not
    /// UTF-8, an enum value the header does not list.
    Malformed,
    /// A panic was caught: the plug-in's call or the app's callback. It is counted in `panics`; the
    /// binding's own state is intact and the controller stays usable (what the plug-in made of the call is its
    /// own).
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

/// A refused ARA call: what kind, why, and the cause underneath when there is one.
///
/// `Display` is the [reason](Self::reason). It is `Send + Sync`.
///
/// With the `serde` feature it is written as its kind, its reason and the text of its causes; read back, the
/// cause is that text and no longer the type it was.
#[derive(Debug)]
#[non_exhaustive]
pub struct Error {
    kind: ErrorKind,
    reason: Cow<'static, str>,
    source: Option<Box<dyn StdError + Send + Sync>>,
}

impl Error {
    /// An error of `kind` that says `reason`, with no cause: for an app that refuses on this crate's behalf, such
    /// as one that forwards the calls to another process.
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

    /// What kind of failure it was.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The whole text `Display` prints, in the form `"<call>: <what happened>"`. The text is for people:
    /// match on [`kind`](Self::kind) to decide what to do.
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

/// [`Initialized::create_controller`](crate::Initialized::create_controller) did not create a controller:
/// the plug-in returned null, or the arguments were refused. It gives the [`HostServices`] back.
///
/// `Display` says what did not happen and the cause is the [source](StdError::source), as
/// [`std::io::IntoInnerError`] does.
pub struct CreateError {
    pub(crate) services: HostServices,
    pub(crate) error: Error,
}

impl CreateError {
    /// The services the call was given.
    #[must_use]
    pub fn into_inner(self) -> HostServices {
        self.services
    }

    /// The services and the cause.
    #[must_use]
    pub fn into_parts(self) -> (HostServices, Error) {
        (self.services, self.error)
    }

    /// The cause.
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

/// A `close` that did not close: the value is given back, with the cause ([`ErrorKind::Busy`] while something
/// still holds it). [`DocumentController::close`] gives back the controller, and
/// [`Initialized::close`](crate::Initialized::close) the initialization. `?` turns it into the cause.
pub struct CloseError<T = DocumentController> {
    pub(crate) inner: T,
    pub(crate) error: Error,
}

impl<T> CloseError<T> {
    /// What was not closed, still open.
    #[must_use]
    pub fn into_inner(self) -> T {
        self.inner
    }

    /// What was not closed, and the cause.
    #[must_use]
    pub fn into_parts(self) -> (T, Error) {
        (self.inner, self.error)
    }

    /// The cause.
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

/// A number this crate knows no meaning of, from a `TryFrom` of one of the ARA header's enums.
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
