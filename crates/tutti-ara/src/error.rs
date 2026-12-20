//! The crate's error: what sort of failure it was, and why.
//!
//! [`Error`] is the shape of `tutti-clap`'s: an [`ErrorKind`] (match on it to decide what to do), a reason
//! (`"<call>: <what happened>"`, a sentence that names the call and the rule it broke) and, when there is
//! one, a source. `Display` is the reason and omits the source.
//!
//! A refusal the binding makes itself happens **before** the plug-in is reached and is
//! [`InvalidInput`](ErrorKind::InvalidInput) (a duplicate id, an argument the header forbids) or
//! [`Busy`](ErrorKind::Busy) (a destroy with dependents, a close while a bound value lives, a model call
//! while an edit cycle is left open). [`Malformed`](ErrorKind::Malformed) is the plug-in's fault. ARA's
//! edit-cycle calls return nothing, so the plug-in gives no refusal: [`Refused`](ErrorKind::Refused) is only
//! for the two calls that answer a boolean or a null.
//!
//! ```
//! use tutti_ara::ErrorKind;
//!
//! // Match on the kind to decide what to do; its text is for people.
//! fn worth_retrying_after_the_reader_is_closed(kind: ErrorKind) -> bool {
//!     matches!(kind, ErrorKind::Busy)
//! }
//! assert!(worth_retrying_after_the_reader_is_closed(ErrorKind::Busy));
//! assert!(!worth_retrying_after_the_reader_is_closed(ErrorKind::NotFound));
//! assert_eq!(ErrorKind::NotFound.to_string(), "not found");
//! ```

use std::borrow::Cow;
use std::error::Error as StdError;
use std::fmt;

use crate::controller::DocumentController;
use crate::host::HostServices;

/// What kind of failure an [`Error`] is, in the style of [`std::io::ErrorKind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The plug-in answered `false` or null to a request that was well formed: it declined.
    Refused,
    /// The handle belongs to a controller, a bound value or an initialization that has ended.
    Gone,
    /// The call would break a lifetime rule of the header's: the object has dependents, a bound value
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
    /// A panic was caught: the plug-in's call or the app's callback. It is counted in `panicked`; the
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

/// A refused ARA call: what kind, why, and the cause underneath when there is one.
///
/// `Display` is the [reason](Self::reason). It is `Send + Sync`.
#[derive(Debug)]
#[non_exhaustive]
pub struct Error {
    kind: ErrorKind,
    reason: Cow<'static, str>,
    source: Option<Box<dyn StdError + Send + Sync>>,
}

impl Error {
    /// An error of `kind` from the call `call`, whose reason reads `"<call>: <what>"`.
    pub(crate) fn new(kind: ErrorKind, call: &'static str, what: impl fmt::Display) -> Self {
        Self {
            kind,
            reason: Cow::Owned(format!("{call}: {what}")),
            source: None,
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

    /// A plug-in that broke a rule of ARA's ABI or of a header.
    pub(crate) fn malformed(call: &'static str, what: impl fmt::Display) -> Self {
        Self::new(ErrorKind::Malformed, call, what)
    }

    /// A refusal of the binding's own, made before the plug-in was reached.
    pub(crate) fn invalid(call: &'static str, what: impl fmt::Display) -> Self {
        Self::new(ErrorKind::InvalidInput, call, what)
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

/// [`DocumentController::close`] did not close the controller: it is given back, with the cause
/// ([`ErrorKind::Busy`] while a bound value lives).
pub struct CloseError {
    pub(crate) controller: DocumentController,
    pub(crate) error: Error,
}

impl CloseError {
    /// The controller, still open.
    #[must_use]
    pub fn into_inner(self) -> DocumentController {
        self.controller
    }

    /// The controller and the cause.
    #[must_use]
    pub fn into_parts(self) -> (DocumentController, Error) {
        (self.controller, self.error)
    }

    /// The cause.
    #[must_use]
    pub fn error(&self) -> &Error {
        &self.error
    }
}

impl From<CloseError> for Error {
    fn from(failed: CloseError) -> Self {
        failed.error
    }
}

impl fmt::Debug for CloseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloseError")
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for CloseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the document controller was not closed")
    }
}

impl StdError for CloseError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.error)
    }
}
