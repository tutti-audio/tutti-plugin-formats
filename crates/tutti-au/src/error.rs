use std::error::Error as StdError;
use std::fmt;

use objc2_audio_toolbox as at;
use objc2_foundation::NSError;

use crate::plugin::{Inactive, Plugin};

/// The kind of failure an [`Error`] is, in the style of [`std::io::ErrorKind`].
///
/// # Examples
///
/// What an audio thread might do after a failed block:
///
/// ```
/// use tutti_au::ErrorKind;
///
/// fn must_reload(kind: ErrorKind) -> bool {
///     kind == ErrorKind::Invalidated
/// }
/// assert!(must_reload(ErrorKind::Invalidated));
/// assert!(!must_reload(ErrorKind::Busy)); // the plugin is only being deactivated
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The unit or the system answered with an error, and [`Error::status`] is its code; or the
    /// program lacks what the call needs, as the message says, and there is no code.
    Refused,
    /// The unit's own process ended (`kAudioComponentErr_InstanceInvalidated`).
    ///
    /// Nothing brings this instance back: drop the plugin, and instantiate it again.
    Invalidated,
    /// The plugin was deactivated: this [`Processor`](crate::Processor) renders nothing any more.
    Gone,
    /// The plugin is being deactivated on another thread.
    Busy,
    /// An argument does not fit the unit or this activation; the message says which.
    InvalidInput,
    /// The unit does not have what was asked for.
    Unsupported,
    /// The unit broke a rule of its own interface.
    Malformed,
}

/// Apple's number for a failure (`OSStatus`).
///
/// # Examples
///
/// A code of the Audio Unit headers has a name, any other only its number:
///
/// ```
/// use tutti_au::Status;
///
/// assert_eq!(Status::new(-10868).name(), Some("FormatNotSupported"));
/// assert_eq!(Status::new(-50).name(), None);
/// assert_eq!(Status::new(-50).to_string(), "status -50");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Status(i32);

impl Status {
    /// Creates the status with Apple's number.
    ///
    /// See [`Status`] for an example.
    #[must_use]
    pub const fn new(code: i32) -> Self {
        Self(code)
    }

    /// Returns Apple's number.
    #[must_use]
    pub const fn get(self) -> i32 {
        self.0
    }

    /// Returns Apple's name for the code, without its prefix.
    ///
    /// Returns `None` for a code the Audio Unit headers do not list.
    #[must_use]
    pub const fn name(self) -> Option<&'static str> {
        Some(match self.0 {
            at::kAudioUnitErr_InvalidProperty => "InvalidProperty",
            at::kAudioUnitErr_InvalidParameter => "InvalidParameter",
            at::kAudioUnitErr_InvalidElement => "InvalidElement",
            at::kAudioUnitErr_NoConnection => "NoConnection",
            at::kAudioUnitErr_FailedInitialization => "FailedInitialization",
            at::kAudioUnitErr_TooManyFramesToProcess => "TooManyFramesToProcess",
            at::kAudioUnitErr_InvalidFile => "InvalidFile",
            at::kAudioUnitErr_UnknownFileType => "UnknownFileType",
            at::kAudioUnitErr_FileNotSpecified => "FileNotSpecified",
            at::kAudioUnitErr_FormatNotSupported => "FormatNotSupported",
            at::kAudioUnitErr_Uninitialized => "Uninitialized",
            at::kAudioUnitErr_InvalidScope => "InvalidScope",
            at::kAudioUnitErr_PropertyNotWritable => "PropertyNotWritable",
            at::kAudioUnitErr_CannotDoInCurrentContext => "CannotDoInCurrentContext",
            at::kAudioUnitErr_InvalidPropertyValue => "InvalidPropertyValue",
            at::kAudioUnitErr_PropertyNotInUse => "PropertyNotInUse",
            at::kAudioUnitErr_Initialized => "Initialized",
            at::kAudioUnitErr_InvalidOfflineRender => "InvalidOfflineRender",
            at::kAudioUnitErr_Unauthorized => "Unauthorized",
            at::kAudioUnitErr_MIDIOutputBufferFull => "MIDIOutputBufferFull",
            at::kAudioUnitErr_RenderTimeout => "RenderTimeout",
            at::kAudioUnitErr_ExtensionNotFound => "ExtensionNotFound",
            at::kAudioUnitErr_InvalidParameterValue => "InvalidParameterValue",
            at::kAudioUnitErr_InvalidFilePath => "InvalidFilePath",
            at::kAudioUnitErr_MissingKey => "MissingKey",
            at::kAudioUnitErr_ComponentManagerNotSupported => "ComponentManagerNotSupported",
            at::kAudioUnitErr_MultipleVoiceProcessors => "MultipleVoiceProcessors",
            at::kAudioComponentErr_InstanceTimedOut => "InstanceTimedOut",
            at::kAudioComponentErr_InstanceInvalidated => "InstanceInvalidated",
            at::kAudioComponentErr_DuplicateDescription => "DuplicateDescription",
            at::kAudioComponentErr_UnsupportedType => "UnsupportedType",
            at::kAudioComponentErr_TooManyInstances => "TooManyInstances",
            at::kAudioComponentErr_NotPermitted => "NotPermitted",
            at::kAudioComponentErr_InitializationTimedOut => "InitializationTimedOut",
            at::kAudioComponentErr_InvalidFormat => "InvalidFormat",
            _ => return None,
        })
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => write!(f, "{name} ({})", self.0),
            None => write!(f, "status {}", self.0),
        }
    }
}

impl StdError for Status {}

/// A failed call: what kind of failure, which call, and Apple's [`Status`] when there is one.
///
/// `Display` writes the call and why it failed. The status is the error's
/// [source](std::error::Error::source).
///
/// # Examples
///
/// Reporting an error with Apple's code, when it has one:
///
/// ```no_run
/// use tutti_au::{Error, ErrorKind};
///
/// fn report(error: &Error) {
///     match error.status() {
///         Some(status) => eprintln!("{error}: {status}"),
///         None => eprintln!("{error}"),
///     }
///     if error.kind() == ErrorKind::Invalidated {
///         eprintln!("load the plugin again");
///     }
/// }
/// ```
///
/// The status prints its name and its number:
///
/// ```
/// use tutti_au::{Status, ErrorKind};
///
/// let status = Status::new(-10868);
/// assert_eq!(status.to_string(), "FormatNotSupported (-10868)");
/// ```
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Error {
    kind: ErrorKind,
    reason: &'static str,
    status: Option<Status>,
}

impl Error {
    /// An error with no status. The reason is a literal, so the audio thread may make one.
    pub(crate) const fn new(kind: ErrorKind, reason: &'static str) -> Self {
        Self {
            kind,
            reason,
            status: None,
        }
    }

    /// The error of a call that answered `code`.
    pub(crate) const fn from_code(reason: &'static str, code: i32) -> Self {
        Self {
            kind: if code == at::kAudioComponentErr_InstanceInvalidated {
                ErrorKind::Invalidated
            } else {
                ErrorKind::Refused
            },
            reason,
            status: Some(Status::new(code)),
        }
    }

    /// The error of a call that answered an `NSError`, whose code is an `OSStatus` in some domains
    /// only.
    pub(crate) fn from_ns_error(reason: &'static str, error: &NSError) -> Self {
        let domain = error.domain().to_string();
        let is_status =
            ["NSOSStatusErrorDomain", "com.apple.coreaudio.avfaudio"].contains(&&*domain);
        match i32::try_from(error.code()) {
            Ok(code) if is_status => Self::from_code(reason, code),
            _ => Self::new(ErrorKind::Refused, reason),
        }
    }

    /// Returns the kind of failure.
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Returns Apple's code, when the unit or the system gave one.
    #[must_use]
    pub const fn status(&self) -> Option<Status> {
        self.status
    }
}

/// The call that failed and why; the status is the [source](StdError::source).
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason)
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.status
            .as_ref()
            .map(|status| status as &(dyn StdError + 'static))
    }
}

/// The error of [`Plugin::activate`]: the plugin, still inactive, and why.
///
/// It holds a [`Plugin`], so it is not `Send`. `?` converts it into its [`Error`], which drops the
/// plugin. To keep the plugin, take it back with [`into_parts`](Self::into_parts).
///
/// See [`Plugin::activate`] for an example.
#[derive(Debug)]
pub struct Failed {
    plugin: Plugin<Inactive>,
    error: Error,
}

impl Failed {
    pub(crate) fn new(plugin: Plugin<Inactive>, error: Error) -> Self {
        Self { plugin, error }
    }

    /// Returns the plugin and drops the cause.
    #[must_use]
    pub fn into_inner(self) -> Plugin<Inactive> {
        self.plugin
    }

    /// Returns the plugin and the cause.
    #[must_use]
    pub fn into_parts(self) -> (Plugin<Inactive>, Error) {
        (self.plugin, self.error)
    }

    /// Returns the cause.
    #[must_use]
    pub fn error(&self) -> &Error {
        &self.error
    }
}

impl From<Failed> for Error {
    fn from(failed: Failed) -> Self {
        failed.error
    }
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the plugin was not activated")
    }
}

impl StdError for Failed {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.error)
    }
}
