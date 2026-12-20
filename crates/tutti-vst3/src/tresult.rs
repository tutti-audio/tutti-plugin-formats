//! Private: a plugin's `tresult`, decoded once.
//!
//! The values differ by platform and are the generated bindings' own (`kResultOk` and the rest); a value
//! outside the set is [`Reading::Other`], which every call reads as [`ErrorKind::Malformed`].

use tutti_vst3_sys::Steinberg::{
    kInternalError, kInvalidArgument, kNoInterface, kNotImplemented, kNotInitialized, kOutOfMemory,
    kResultFalse, kResultOk, tresult,
};

use crate::error::{Error, ErrorKind, Operation};

/// What a `tresult` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reading {
    /// `kResultOk` (`kResultTrue` is the same value).
    Ok,
    /// `kResultFalse`.
    False,
    /// `kNoInterface`.
    NoInterface,
    /// `kInvalidArgument`.
    InvalidArgument,
    /// `kNotImplemented`.
    NotImplemented,
    /// `kInternalError`.
    InternalError,
    /// `kNotInitialized`.
    NotInitialized,
    /// `kOutOfMemory`.
    OutOfMemory,
    /// A value no header defines.
    Other,
}

/// Decodes `result`.
#[allow(non_upper_case_globals)]
pub(crate) fn read(result: tresult) -> Reading {
    match result {
        kResultOk => Reading::Ok,
        kResultFalse => Reading::False,
        kNoInterface => Reading::NoInterface,
        kInvalidArgument => Reading::InvalidArgument,
        kNotImplemented => Reading::NotImplemented,
        kInternalError => Reading::InternalError,
        kNotInitialized => Reading::NotInitialized,
        kOutOfMemory => Reading::OutOfMemory,
        _ => Reading::Other,
    }
}

/// The error of an action the plugin did not accept with `kResultOk`: its kind is what the answer says.
pub(crate) fn refusal(operation: Operation, result: tresult, reason: &'static str) -> Error {
    let kind = match read(result) {
        Reading::Ok | Reading::False | Reading::InvalidArgument | Reading::InternalError => {
            ErrorKind::Refused
        }
        Reading::NoInterface | Reading::NotImplemented => ErrorKind::Unsupported,
        Reading::NotInitialized => ErrorKind::WrongState,
        Reading::OutOfMemory => ErrorKind::OutOfMemory,
        Reading::Other => ErrorKind::Malformed,
    };
    Error::new(operation, kind, reason).with_tresult(result)
}

/// An action that succeeds on `kResultOk` only.
pub(crate) fn only_ok(
    operation: Operation,
    result: tresult,
    reason: &'static str,
) -> Result<(), Error> {
    match read(result) {
        Reading::Ok => Ok(()),
        _ => Err(refusal(operation, result, reason)),
    }
}

/// An action whose `kNotImplemented` is success, because the SDK's own base classes answer it for a call
/// they do not use (`setIoMode`, `setProcessing`, the state calls).
pub(crate) fn ok_or_not_implemented(
    operation: Operation,
    result: tresult,
    reason: &'static str,
) -> Result<(), Error> {
    match read(result) {
        Reading::Ok | Reading::NotImplemented => Ok(()),
        _ => Err(refusal(operation, result, reason)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_defined_value_reads_as_itself_and_nothing_else_is_defined() {
        assert_eq!(read(kResultOk), Reading::Ok);
        assert_eq!(read(kResultFalse), Reading::False);
        assert_eq!(read(kNoInterface), Reading::NoInterface);
        assert_eq!(read(kInvalidArgument), Reading::InvalidArgument);
        assert_eq!(read(kNotImplemented), Reading::NotImplemented);
        assert_eq!(read(kInternalError), Reading::InternalError);
        assert_eq!(read(kNotInitialized), Reading::NotInitialized);
        assert_eq!(read(kOutOfMemory), Reading::OutOfMemory);
        assert_eq!(read(0x1234_5678), Reading::Other);
    }

    #[test]
    fn a_refusal_names_who_is_at_fault() {
        let kind = |t| refusal(Operation::Configure, t, "x").kind();
        assert_eq!(kind(kResultFalse), ErrorKind::Refused);
        assert_eq!(kind(kNotImplemented), ErrorKind::Unsupported);
        assert_eq!(kind(kNotInitialized), ErrorKind::WrongState);
        assert_eq!(kind(kOutOfMemory), ErrorKind::OutOfMemory);
        assert_eq!(kind(0x1234_5678), ErrorKind::Malformed);
        assert_eq!(
            refusal(Operation::Configure, kResultFalse, "x").tresult(),
            Some(kResultFalse)
        );
    }
}
