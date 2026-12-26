use std::ffi::c_char;

use tutti_ara_sys as sys;

use crate::content::MAX_ITEMS;
use crate::controller::{DocumentController, Edit};
use crate::controller_state::{ControllerState, from_raw, read_versioned};
use crate::error::{Error, ErrorKind};
use crate::factory::read_text;
use crate::value::{AudioSourceId, PersistentIdBuf};

/// A position in the plug-in's list of analysis algorithms.
///
/// Only the plug-in's list makes one, through
/// [`processing_algorithms`](DocumentController::processing_algorithms) or
/// [`algorithm_for`](DocumentController::algorithm_for), so a request names an algorithm the
/// plug-in listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct AlgorithmIndex(i32);

/// A negative number is no index.
#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for AlgorithmIndex {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(rename = "AlgorithmIndex")]
        struct Raw(i32);

        let Raw(index) = Raw::deserialize(deserializer)?;
        if index < 0 {
            return Err(serde::de::Error::custom(format_args!(
                "the processing algorithm index {index} is negative"
            )));
        }
        Ok(Self(index))
    }
}

impl AlgorithmIndex {
    /// Returns the position in the list, from 0.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// # let main = main_thread();
    /// let controller = song(main)?;
    /// for algorithm in controller.processing_algorithms()? {
    ///     let (index, properties) = algorithm?;
    ///     println!("{}: {}", index.get(), properties.name);
    /// }
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    #[must_use]
    pub fn get(self) -> usize {
        // The index is below an `i32` count, which is not negative.
        self.0.unsigned_abs() as usize
    }
}

/// What the plug-in says about one of its analysis algorithms.
///
/// # Examples
///
/// ```
/// use tutti_ara::AlgorithmProperties;
///
/// fn menu_entry(algorithm: &AlgorithmProperties) -> String {
///     format!("{} ({})", algorithm.name, algorithm.persistent_id)
/// }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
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

impl ControllerState {
    // The header makes the group optional: "If this optional method is not implemented or the call
    // returns 0, then the plug-in does not support algorithm selection through the host and the
    // other related functions below must not be called", and each of the other three "must be
    // implemented if getProcessingAlgorithmsCount() is implemented".
    /// The algorithm calls and the count, or `None` for a plug-in that offers no algorithms (no
    /// count call, or a count of 0).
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
        if count > MAX_ITEMS {
            return Err(Error::malformed(
                call,
                format_args!("the plug-in answered the processing algorithm count {count}"),
            ));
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

/// The plug-in's analysis algorithms, in its order.
///
/// "The host should present the algorithms to the user in the order of this list." Each item is an
/// [`AlgorithmIndex`] and its properties, or the reason the plug-in's answer was refused
/// ([`Malformed`](ErrorKind::Malformed)). It borrows the [`DocumentController`].
///
/// # Examples
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// # let main = main_thread();
/// let controller = song(main)?;
/// // The test plug-in offers no choice of algorithm.
/// let algorithms = controller.processing_algorithms()?;
/// assert_eq!(algorithms.len(), 0);
/// # Ok::<(), tutti_ara::Error>(())
/// ```
pub struct ProcessingAlgorithms<'c> {
    state: &'c ControllerState,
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
        let index = i32::try_from(self.next).expect("a count is at most MAX_ITEMS");
        self.next += 1;
        let state = self.state;
        let item = state
            .ensure_open(CALL)
            .and_then(|()| state.ensure_no_readers(CALL))
            .and_then(|()| state.algorithm_properties(CALL, &algorithms, index))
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
    /// Returns the analysis algorithms the plug-in lets the host choose between.
    ///
    /// A plug-in may offer several ways to analyse a recording, such as one for a solo voice and
    /// one for chords. The list is empty for a plug-in that does not let the host choose.
    ///
    /// The calls behind this are `getProcessingAlgorithmsCount` and
    /// `getProcessingAlgorithmProperties`.
    ///
    /// # Errors
    ///
    /// Returns [`Busy`](ErrorKind::Busy) while a content reader is open, [`Gone`](ErrorKind::Gone)
    /// while the controller closes, and [`Malformed`](ErrorKind::Malformed) for a plug-in that has
    /// the count but not all of the other three calls, or answers a count that is negative or above
    /// 1,048,576.
    ///
    /// # Examples
    ///
    /// Listing what to show the user, and picking the first for the vocal take:
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// # let main = main_thread();
    /// let mut controller = song(main)?;
    /// let mut first = None;
    /// for algorithm in controller.processing_algorithms()? {
    ///     let (index, properties) = algorithm?;
    ///     println!("{}: {}", index.get(), properties.name);
    ///     first.get_or_insert(index);
    /// }
    ///
    /// if let Some(index) = first {
    ///     controller.edit()?.request_algorithm(TAKE, index)?;
    /// }
    /// # assert!(first.is_none()); // the test plug-in offers none
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub fn processing_algorithms(&self) -> Result<ProcessingAlgorithms<'_>, Error> {
        const CALL: &str = "list the processing algorithms";
        let state = &*self.state;
        state.ensure_open(CALL)?;
        state.ensure_no_readers(CALL)?;
        Ok(ProcessingAlgorithms {
            state,
            algorithms: state.algorithms(CALL)?,
            next: 0,
        })
    }

    /// Returns the algorithm the plug-in uses for `source`.
    ///
    /// Read it after an analysis, above all when you asked for one with [`Edit::request_algorithm`]
    /// and the plug-in could not oblige, or the user changed it in the plug-in's window.
    ///
    /// **Do not call it while [`analysis_incomplete`](Self::analysis_incomplete) is true**: until
    /// the first analysis completes, the answer "may be an abstract default" (the header: "the
    /// returned value is likely stale"). The header words this as advice, and the call is not
    /// refused.
    ///
    /// # Errors
    ///
    /// Returns [`Unsupported`](ErrorKind::Unsupported) for a plug-in that offers no algorithms,
    /// [`NotFound`](ErrorKind::NotFound) for an unknown source, [`Busy`](ErrorKind::Busy) while a
    /// content reader is open, [`Gone`](ErrorKind::Gone) while the controller closes, and
    /// [`Malformed`](ErrorKind::Malformed) for an index outside the plug-in's list or a plug-in
    /// missing part of this group of calls.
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
    /// let controller = song(main)?;
    /// // This plug-in has no algorithms to choose between.
    /// let error = controller.algorithm_for(TAKE).unwrap_err();
    /// assert_eq!(error.kind(), ErrorKind::Unsupported);
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub fn algorithm_for(&self, source: AudioSourceId) -> Result<AlgorithmIndex, Error> {
        const CALL: &str = "get the processing algorithm of an audio source";
        let state = &*self.state;
        state.ensure_open(CALL)?;
        state.ensure_no_readers(CALL)?;
        let algorithms = offered(state, CALL)?;
        let plugin_ref = state.content_ref(CALL, source)?;
        // SAFETY: the plug-in's function with its own controller ref and the source ref it gave.
        let index = state.call(CALL, || unsafe {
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
    /// Asks the plug-in to use the algorithm at `index` for later analyses of `source`.
    ///
    /// It covers the analyses you ask for with
    /// [`request_analysis`](DocumentController::request_analysis) and those the plug-in starts
    /// itself. It "typically results in a model graph edit", so the header says calling it "must be
    /// guarded by beginEditing() and endEditing()". The plug-in "is not required to heed this
    /// request": read [`algorithm_for`](DocumentController::algorithm_for) after the analysis.
    ///
    /// # Errors
    ///
    /// Returns [`Unsupported`](ErrorKind::Unsupported) for a plug-in that offers no algorithms,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for an index past the plug-in's list or a
    /// deactivated source, [`NotFound`](ErrorKind::NotFound) for an unknown source,
    /// [`Busy`](ErrorKind::Busy) while a content reader is open, and
    /// [`Malformed`](ErrorKind::Malformed) for a plug-in missing part of this group of calls.
    ///
    /// # Examples
    ///
    /// See [`DocumentController::processing_algorithms`].
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn request_algorithm(
        &mut self,
        source: AudioSourceId,
        index: AlgorithmIndex,
    ) -> Result<(), Error> {
        const CALL: &str = "request a processing algorithm for an audio source";
        let state = &*self.controller.state;
        state.ensure_open(CALL)?;
        state.ensure_no_readers(CALL)?;
        let algorithms = offered(state, CALL)?;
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
        let plugin_ref = state.readable_ref(CALL, source)?;
        // SAFETY: the plug-in's function with its own controller ref, the source ref it gave and an index below
        // its count.
        state.call(CALL, || unsafe {
            (algorithms.request)(algorithms.controller, from_raw(plugin_ref), index.0);
        })
    }
}

/// The algorithm calls of a plug-in that offers algorithms; [`Unsupported`](ErrorKind::Unsupported)
/// for one that does not.
fn offered(state: &ControllerState, call: &'static str) -> Result<Algorithms, Error> {
    state.algorithms(call)?.ok_or_else(|| {
        Error::in_call(
            ErrorKind::Unsupported,
            call,
            "the plug-in does not offer processing algorithm selection",
        )
    })
}
