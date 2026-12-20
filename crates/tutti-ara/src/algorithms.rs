//! Processing algorithm selection: the algorithms a plug-in offers for its analysis, which one an audio source
//! uses, and the request to use another.
//!
//! The header's group (`getProcessingAlgorithmsCount`, `getProcessingAlgorithmProperties`,
//! `getProcessingAlgorithmForAudioSource`, `requestProcessingAlgorithmForAudioSource`) is optional as a whole:
//! "If this optional method is not implemented or the call returns 0, then the plug-in does not support
//! algorithm selection through the host and the other related functions below must not be called", and the
//! other three "must be implemented if getProcessingAlgorithmsCount() is implemented". So
//!
//! - a plug-in without the count, or with a count of 0, offers no algorithms: [`processing_algorithms`] is
//!   empty and the other two calls are [`Unsupported`](ErrorKind::Unsupported) without reaching the plug-in;
//! - a plug-in that has the count and lacks any of the three is [`Malformed`](ErrorKind::Malformed), whatever
//!   its count is.
//!
//! An [`AlgorithmIndex`] comes only from [`processing_algorithms`](DocumentController::processing_algorithms)
//! or [`algorithm_for`](DocumentController::algorithm_for), so a request names an algorithm the plug-in listed;
//! the request still checks the index against the count, because an index of another controller's plug-in may
//! be past it.
//!
//! [`processing_algorithms`]: DocumentController::processing_algorithms

use std::ffi::c_char;

use tutti_ara_sys as sys;

use crate::controller::{DocumentController, Edit};
use crate::error::{Error, ErrorKind};
use crate::factory::read_text;
use crate::record::{Record, from_raw, read_versioned};
use crate::value::{AudioSourceId, PersistentIdBuf};

/// A position in the list of processing algorithms the plug-in offers (the `algorithmIndex` of the header).
///
/// Only the plug-in's own list makes one: [`processing_algorithms`](DocumentController::processing_algorithms)
/// and [`algorithm_for`](DocumentController::algorithm_for).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AlgorithmIndex(i32);

impl AlgorithmIndex {
    /// The position in the list, from 0.
    #[must_use]
    pub fn get(self) -> usize {
        // The index is below an `i32` count, which is not negative.
        self.0.unsigned_abs() as usize
    }
}

/// What the plug-in says of one processing algorithm (`ARAProcessingAlgorithmProperties`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AlgorithmProperties {
    /// The algorithm's id, stable for a version of the plug-in: a document may store it.
    pub persistent_id: PersistentIdBuf,
    /// The name as displayed by the plug-in, which may be localized.
    pub name: String,
}

/// The plug-in's calls and its count, when it offers algorithms.
#[derive(Clone, Copy)]
struct Algorithms {
    controller: sys::ARADocumentControllerRef,
    count: usize,
    properties: unsafe extern "C" fn(
        sys::ARADocumentControllerRef,
        sys::ARAInt32,
    ) -> *const sys::ARAProcessingAlgorithmProperties,
    for_source: unsafe extern "C" fn(
        sys::ARADocumentControllerRef,
        sys::ARAAudioSourceRef,
    ) -> sys::ARAInt32,
    request:
        unsafe extern "C" fn(sys::ARADocumentControllerRef, sys::ARAAudioSourceRef, sys::ARAInt32),
}

impl Record {
    /// The algorithm calls and the count, or `None` for a plug-in that offers no algorithms (no count call, or
    /// a count of 0).
    fn algorithms(&self, call: &'static str) -> Result<Option<Algorithms>, Error> {
        let instance = self.instance(call)?;
        let interface = &instance.interface;
        let Some(count) = ({ interface.getProcessingAlgorithmsCount }) else {
            return Ok(None);
        };
        let (Some(properties), Some(for_source), Some(request)) = (
            { interface.getProcessingAlgorithmProperties },
            { interface.getProcessingAlgorithmForAudioSource },
            { interface.requestProcessingAlgorithmForAudioSource },
        ) else {
            return Err(Error::malformed(
                call,
                "the plug-in implements getProcessingAlgorithmsCount and not all of the other three processing algorithm calls",
            ));
        };
        // SAFETY: the plug-in's function with its own controller ref.
        let count = self.call(call, || unsafe { count(instance.controller) })?;
        let count = usize::try_from(count).map_err(|_| {
            Error::malformed(
                call,
                format_args!("the plug-in answered the processing algorithm count {count}"),
            )
        })?;
        if count > i32::MAX as usize {
            return Err(Error::malformed(call, "the algorithm count overflows"));
        }
        Ok((count > 0).then_some(Algorithms {
            controller: instance.controller,
            count,
            properties,
            for_source,
            request,
        }))
    }

    /// The properties of the algorithm at `index`, copied out of the plug-in's struct.
    fn algorithm_properties(
        &self,
        call: &'static str,
        algorithms: &Algorithms,
        index: i32,
    ) -> Result<AlgorithmProperties, Error> {
        // SAFETY: the plug-in's function with its own controller ref and an index below its count.
        let raw = self.call(call, || unsafe {
            (algorithms.properties)(algorithms.controller, index)
        })?;
        if raw.is_null() {
            return Err(Error::malformed(
                call,
                format_args!("the plug-in gave no properties for the algorithm {index}"),
            ));
        }
        // SAFETY: the plug-in returned a non-null struct, whose `structSize` is its first field.
        let size = unsafe { raw.cast::<usize>().read_unaligned() };
        if size < sys::kARAProcessingAlgorithmPropertiesMinSize {
            return Err(Error::malformed(
                call,
                format_args!(
                    "the algorithm {index}'s structSize {size} is below the first revision's"
                ),
            ));
        }
        // SAFETY: `size` bytes are readable by the plug-in's `structSize`.
        let raw = unsafe { read_versioned(raw, size) };
        let id = { raw.persistentID };
        let name = { raw.name };
        let persistent_id = read_text(id, call, "an algorithm's persistent id")?;
        let persistent_id = PersistentIdBuf::new(persistent_id).map_err(|source| {
            Error::with_source(
                ErrorKind::Malformed,
                call,
                format_args!("the algorithm {index}'s persistent id is not one"),
                source,
            )
        })?;
        let name = read_text(name as *const c_char, call, "an algorithm's name")?;
        Ok(AlgorithmProperties {
            persistent_id,
            name,
        })
    }
}

/// The processing algorithms a plug-in offers, in the order of its list ("the host should present the
/// algorithms to the user in the order of this list"). Each item is the algorithm's [`AlgorithmIndex`] and its
/// properties, or why the plug-in's answer for it was refused ([`Malformed`](ErrorKind::Malformed)).
///
/// It borrows the [`DocumentController`].
pub struct ProcessingAlgorithms<'c> {
    record: &'c Record,
    algorithms: Option<Algorithms>,
    next: usize,
}

impl Iterator for ProcessingAlgorithms<'_> {
    type Item = Result<(AlgorithmIndex, AlgorithmProperties), Error>;

    fn next(&mut self) -> Option<Self::Item> {
        const CALL: &str = "read a processing algorithm";
        let algorithms = self.algorithms?;
        if self.next >= algorithms.count {
            return None;
        }
        let index = i32::try_from(self.next).expect("a count of an i32 is below i32::MAX");
        self.next += 1;
        let record = self.record;
        let item = record
            .ensure_open(CALL)
            .and_then(|()| record.ensure_no_readers(CALL))
            .and_then(|()| record.algorithm_properties(CALL, &algorithms, index))
            .map(|properties| (AlgorithmIndex(index), properties));
        Some(item)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.algorithms.map_or(0, |found| found.count - self.next);
        (left, Some(left))
    }
}

impl std::fmt::Debug for ProcessingAlgorithms<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessingAlgorithms")
            .field("count", &self.algorithms.map_or(0, |found| found.count))
            .field("next", &self.next)
            .finish()
    }
}

impl ExactSizeIterator for ProcessingAlgorithms<'_> {}
impl std::iter::FusedIterator for ProcessingAlgorithms<'_> {}

impl DocumentController {
    /// `getProcessingAlgorithmsCount` and `getProcessingAlgorithmProperties`: the algorithms the plug-in offers
    /// for analysis, in its order. Empty for a plug-in that does not offer algorithm selection through the host.
    ///
    /// The header sets no edit-cycle or ordering rule for these two calls beyond the model thread every
    /// controller call is made on; the controller handle is `!Send`.
    ///
    /// # Errors
    ///
    /// [`Busy`](ErrorKind::Busy) while a content reader is open, [`Gone`](ErrorKind::Gone) while the controller
    /// closes, [`Malformed`](ErrorKind::Malformed) for a plug-in that implements the count and not all of the
    /// other three calls or answers a negative count.
    pub fn processing_algorithms(&self) -> Result<ProcessingAlgorithms<'_>, Error> {
        const CALL: &str = "list the processing algorithms";
        let record = &*self.record;
        record.ensure_open(CALL)?;
        record.ensure_no_readers(CALL)?;
        Ok(ProcessingAlgorithms {
            record,
            algorithms: record.algorithms(CALL)?,
            next: 0,
        })
    }

    /// `getProcessingAlgorithmForAudioSource`: the algorithm the plug-in currently uses for `source`.
    ///
    /// After an analysis the host can read which algorithm was used, particularly after it asked for one with
    /// [`Edit::request_algorithm`] and the plug-in could not satisfy it (or the user changed it in the
    /// plug-in's UI). **Do not call it while [`analysis_incomplete`](Self::analysis_incomplete) is true**: until
    /// the first analysis completes the answer "may be an abstract default" ("the returned value is likely
    /// stale"). The binding does not refuse it; the header words it as advice.
    ///
    /// # Errors
    ///
    /// [`Unsupported`](ErrorKind::Unsupported) for a plug-in that offers no algorithms,
    /// [`NotFound`](ErrorKind::NotFound) for an unknown source, [`Busy`](ErrorKind::Busy) while a content
    /// reader is open, [`Gone`](ErrorKind::Gone) while the controller closes,
    /// [`Malformed`](ErrorKind::Malformed) for an index outside the plug-in's list or a plug-in that breaks
    /// the "implemented together" rule.
    pub fn algorithm_for(&self, source: AudioSourceId) -> Result<AlgorithmIndex, Error> {
        const CALL: &str = "get the processing algorithm of an audio source";
        let record = &*self.record;
        record.ensure_open(CALL)?;
        record.ensure_no_readers(CALL)?;
        let algorithms = offered(record, CALL)?;
        let plugin_ref = record.content_ref(CALL, source)?;
        // SAFETY: the plug-in's function with its own controller ref and the source ref it gave.
        let index = record.call(CALL, || unsafe {
            (algorithms.for_source)(algorithms.controller, from_raw(plugin_ref))
        })?;
        match usize::try_from(index) {
            Ok(position) if position < algorithms.count => Ok(AlgorithmIndex(index)),
            _ => Err(Error::malformed(
                CALL,
                format_args!(
                    "the plug-in answered the algorithm {index} of {} offered",
                    algorithms.count
                ),
            )),
        }
    }
}

impl Edit<'_> {
    /// `requestProcessingAlgorithmForAudioSource`: asks that any future analysis of `source` use the algorithm
    /// at `index`, both the one the host requests with `request_analysis` and the ones the plug-in does on
    /// demand.
    ///
    /// It "typically results in a model graph edit", so the header has it "guarded by beginEditing() and
    /// endEditing()": it is a method of the edit cycle. The plug-in "is not required to heed this request":
    /// read [`algorithm_for`](DocumentController::algorithm_for) after the analysis to learn what it used.
    ///
    /// # Errors
    ///
    /// [`Unsupported`](ErrorKind::Unsupported) for a plug-in that offers no algorithms,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for an index past the plug-in's list,
    /// [`NotFound`](ErrorKind::NotFound) for an unknown source, [`Busy`](ErrorKind::Busy) while a content reader
    /// is open, [`Malformed`](ErrorKind::Malformed) for a plug-in that breaks the "implemented together" rule.
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn request_algorithm(
        &mut self,
        source: AudioSourceId,
        index: AlgorithmIndex,
    ) -> Result<(), Error> {
        const CALL: &str = "request a processing algorithm for an audio source";
        let record = &*self.controller.record;
        record.ensure_open(CALL)?;
        record.ensure_no_readers(CALL)?;
        let algorithms = offered(record, CALL)?;
        if index.get() >= algorithms.count {
            return Err(Error::invalid(
                CALL,
                format_args!(
                    "the algorithm {} is past the {} the plug-in offers",
                    index.get(),
                    algorithms.count
                ),
            ));
        }
        let plugin_ref = record.content_ref(CALL, source)?;
        // SAFETY: the plug-in's function with its own controller ref, the source ref it gave and an index below
        // its count.
        record.call(CALL, || unsafe {
            (algorithms.request)(algorithms.controller, from_raw(plugin_ref), index.0);
        })
    }
}

/// The algorithm calls of a plug-in that offers algorithms; [`Unsupported`](ErrorKind::Unsupported) for one that does not.
fn offered(record: &Record, call: &'static str) -> Result<Algorithms, Error> {
    record.algorithms(call)?.ok_or_else(|| {
        Error::new(
            ErrorKind::Unsupported,
            call,
            "the plug-in does not offer processing algorithm selection",
        )
    })
}
