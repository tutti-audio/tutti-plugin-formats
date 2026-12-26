//! Reading content from the plug-in: what is available, the reader over its events, and the
//! analysis of it.

use std::marker::PhantomData;
use std::sync::atomic::Ordering;

use tutti_ara_sys as sys;

use super::{Availability, ContentEvent, ContentGrade, ContentTarget, MAX_ITEMS, Which, sealed};
use crate::controller::{DocumentController, callback};
use crate::controller_state::{ControllerState, from_raw};
use crate::error::{Error, ErrorKind};
use crate::model::{range_ptr, range_raw};
use crate::value::{AudioModificationId, AudioSourceId, ContentTypeId, TimeRange};

impl ControllerState {
    pub(crate) fn content_ref<T: ContentTarget>(
        &self,
        call: &'static str,
        target: T,
    ) -> Result<usize, Error> {
        target.plugin_ref(&self.tables.lock()).ok_or_else(|| {
            let (what, id) = target.describe();
            Error::in_call(
                ErrorKind::NotFound,
                call,
                format_args!("the controller holds no {what} {id}"),
            )
        })
    }

    /// [`content_ref`](Self::content_ref) of an object whose content may be read: not one
    /// deactivated for the undo history (`ARAInterface.h`, `deactivateAudioSourceForUndoHistory`
    /// and `deactivateAudioModificationForUndoHistory`).
    pub(crate) fn readable_ref<T: ContentTarget>(
        &self,
        call: &'static str,
        target: T,
    ) -> Result<usize, Error> {
        let plugin_ref = self.content_ref(call, target)?;
        if target.deactivated(&self.tables.lock()) {
            let (what, _) = target.describe();
            return Err(Error::invalid(
                call,
                format_args!("the {what} is deactivated for the undo history"),
            ));
        }
        Ok(plugin_ref)
    }

    fn is_content_available(
        &self,
        call: &'static str,
        which: Which,
        plugin_ref: usize,
        content: i32,
    ) -> Result<bool, Error> {
        let answer = match which {
            Which::Source => {
                let (c, f) = callback!(self, call, isAudioSourceContentAvailable)?;
                // SAFETY: the plug-in's function with its own controller ref and the ref it gave.
                self.call(call, || unsafe { f(c, from_raw(plugin_ref), content) })?
            }
            Which::Modification => {
                let (c, f) = callback!(self, call, isAudioModificationContentAvailable)?;
                // SAFETY: as above.
                self.call(call, || unsafe { f(c, from_raw(plugin_ref), content) })?
            }
            Which::Region => {
                let (c, f) = callback!(self, call, isPlaybackRegionContentAvailable)?;
                // SAFETY: as above.
                self.call(call, || unsafe { f(c, from_raw(plugin_ref), content) })?
            }
        };
        Ok(answer != 0)
    }

    fn content_grade(
        &self,
        call: &'static str,
        which: Which,
        plugin_ref: usize,
        content: i32,
    ) -> Result<i32, Error> {
        Ok(match which {
            Which::Source => {
                let (c, f) = callback!(self, call, getAudioSourceContentGrade)?;
                // SAFETY: as above.
                self.call(call, || unsafe { f(c, from_raw(plugin_ref), content) })?
            }
            Which::Modification => {
                let (c, f) = callback!(self, call, getAudioModificationContentGrade)?;
                // SAFETY: as above.
                self.call(call, || unsafe { f(c, from_raw(plugin_ref), content) })?
            }
            Which::Region => {
                let (c, f) = callback!(self, call, getPlaybackRegionContentGrade)?;
                // SAFETY: as above.
                self.call(call, || unsafe { f(c, from_raw(plugin_ref), content) })?
            }
        })
    }

    fn create_content_reader(
        &self,
        call: &'static str,
        which: Which,
        plugin_ref: usize,
        content: i32,
        range: &Option<sys::ARAContentTimeRange>,
    ) -> Result<usize, Error> {
        let range = range_ptr(range);
        Ok(match which {
            Which::Source => {
                let (c, f) = callback!(self, call, createAudioSourceContentReader)?;
                // SAFETY: the plug-in's function, its refs, and a range valid for the call.
                self.call(call, || unsafe {
                    f(c, from_raw(plugin_ref), content, range)
                })?
                .addr()
            }
            Which::Modification => {
                let (c, f) = callback!(self, call, createAudioModificationContentReader)?;
                // SAFETY: as above.
                self.call(call, || unsafe {
                    f(c, from_raw(plugin_ref), content, range)
                })?
                .addr()
            }
            Which::Region => {
                let (c, f) = callback!(self, call, createPlaybackRegionContentReader)?;
                // SAFETY: as above.
                self.call(call, || unsafe {
                    f(c, from_raw(plugin_ref), content, range)
                })?
                .addr()
            }
        })
    }

    /// Destroys the content reader the app has open, if there is one.
    pub(crate) fn destroy_open_reader(&self) {
        const CALL: &str = "destroy a content reader";
        let reader = self.open_reader.swap(0, Ordering::AcqRel);
        if reader == 0 {
            return;
        }
        if let Ok((c, f)) = callback!(self, CALL, destroyContentReader) {
            // SAFETY: the plug-in's function with the reader it gave, destroyed once.
            let _ = self.call(CALL, || unsafe { f(c, from_raw(reader)) });
        }
    }
}

impl DocumentController {
    /// Asks whether the plug-in has information of type `E` about `target`, and how good it is.
    ///
    /// A plug-in may have found the notes of a recording, its tempo, its key. Returns `None` while
    /// it has not.
    ///
    /// The result is what [`content_reader`](Self::content_reader) takes. It calls
    /// `isXContentAvailable`, then `getXContentGrade`.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](ErrorKind::NotFound) for an object the controller does not hold,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a source or modification set aside for undo,
    /// [`Busy`](ErrorKind::Busy) while a content reader is open,
    /// [`Malformed`](ErrorKind::Malformed) for a grade the header does not list or a plug-in
    /// missing the function, and [`Panicked`](ErrorKind::Panicked) if the plug-in panicked.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::Note;
    ///
    /// # let main = main_thread();
    /// let controller = song(main)?;
    /// // The test plug-in found no notes; a pitch editor would answer `Some`.
    /// assert!(controller.content::<Note, _>(TAKE)?.is_none());
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub fn content<E: ContentEvent, T: ContentTarget>(
        &self,
        target: T,
    ) -> Result<Option<Availability<T, E>>, Error> {
        const CALL: &str = "query the content";
        let state = &*self.state;
        state.ensure_open(CALL)?;
        state.ensure_no_readers(CALL)?;
        let plugin_ref = state.readable_ref(CALL, target)?;
        let content = E::TYPE.to_raw();
        if !state.is_content_available(CALL, T::which(), plugin_ref, content)? {
            return Ok(None);
        }
        let raw = state.content_grade(CALL, T::which(), plugin_ref, content)?;
        let grade = ContentGrade::try_from(raw).map_err(|_| {
            Error::malformed(CALL, format_args!("the plug-in answered the grade {raw}"))
        })?;
        Ok(Some(Availability {
            target,
            grade,
            _event: PhantomData,
        }))
    }

    /// Returns an iterator over the events that [`content`](Self::content) said the plug-in has.
    ///
    /// `range` limits them to a stretch of time: "all events that at least partially intersect with
    /// the range", though the plug-in may give more; `None` gives all. A source or a modification
    /// takes a range of [`ModificationTime`](crate::ModificationTime), a region one of
    /// [`PlaybackTime`](crate::PlaybackTime).
    ///
    /// It takes an [`Availability`] because, in the header's words, making a reader "should only be
    /// called after availability has been confirmed".
    ///
    /// The reader borrows the controller mutably, so no other call can be made while it lives, as
    /// the header requires: "no other call to this document controller may be made in-between".
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](ErrorKind::NotFound) for an object the controller does not hold,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a bad range or a deactivated source or
    /// modification, [`Refused`](ErrorKind::Refused) if the plug-in gave no reader,
    /// [`Malformed`](ErrorKind::Malformed) for a negative event count or one above 1,048,576, and
    /// [`Busy`](ErrorKind::Busy) while a reader that was forgotten is open.
    ///
    /// # Examples
    ///
    /// Listing the notes of the chorus, between 8 s and 10 s of the song:
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::Note;
    ///
    /// # let main = main_thread();
    /// let mut controller = song(main)?;
    /// if let Some(notes) = controller.content::<Note, _>(CHORUS)? {
    ///     let range = TimeRange::new(Seconds::new(8.0), Seconds::new(2.0));
    ///     for note in controller.content_reader(notes, Some(range))? {
    ///         let note = note?;
    ///         println!("{} s: {:?}", note.start.get(), note.pitch);
    ///     }
    /// }
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub fn content_reader<E: ContentEvent, T: ContentTarget>(
        &mut self,
        availability: Availability<T, E>,
        range: Option<TimeRange<T::Domain>>,
    ) -> Result<ContentReader<'_, E>, Error> {
        const CALL: &str = "create a content reader";
        let target = availability.target;
        let state = &*self.state;
        state.ensure_open(CALL)?;
        state.ensure_no_readers(CALL)?;
        let plugin_ref = state.readable_ref(CALL, target)?;
        let range = range_raw(CALL, range)?;
        let reader =
            state.create_content_reader(CALL, T::which(), plugin_ref, E::TYPE.to_raw(), &range)?;
        if reader == 0 || reader == usize::MAX {
            return Err(Error::in_call(
                ErrorKind::Refused,
                CALL,
                "the plug-in gave no content reader",
            ));
        }
        state.open_reader.store(reader, Ordering::Release);
        // From here the guard destroys the reader, whatever happens.
        let mut guard = ContentReader {
            state,
            reader,
            count: 0,
            next: 0,
            _event: PhantomData,
            _not_send: std::ptr::null(),
        };
        const COUNT: &str = "count the events of a content reader";
        let (c, f) = callback!(state, COUNT, getContentReaderEventCount)?;
        // SAFETY: the plug-in's function with the reader it gave.
        let count = state.call(COUNT, || unsafe { f(c, from_raw(reader)) })?;
        guard.count = usize::try_from(count)
            .ok()
            .filter(|&count| count <= MAX_ITEMS)
            .ok_or_else(|| {
                Error::malformed(
                    COUNT,
                    format_args!("the plug-in answered the event count {count}"),
                )
            })?;
        Ok(guard)
    }

    /// Returns whether an analysis for `E` that was asked for has not finished yet.
    ///
    /// The header has you ask after a change notice for the source
    /// (`isAudioSourceContentAnalysisIncomplete`).
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](ErrorKind::NotFound) for an unknown source,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a deactivated one, and
    /// [`Busy`](ErrorKind::Busy) while a content reader is open.
    ///
    /// # Examples
    ///
    /// See [`request_analysis`](Self::request_analysis).
    pub fn analysis_incomplete<E: ContentEvent>(
        &self,
        source: AudioSourceId,
    ) -> Result<bool, Error> {
        const CALL: &str = "query whether the analysis is incomplete";
        let state = &*self.state;
        state.ensure_open(CALL)?;
        state.ensure_no_readers(CALL)?;
        let plugin_ref = state.readable_ref(CALL, source)?;
        let (c, f) = callback!(state, CALL, isAudioSourceContentAnalysisIncomplete)?;
        // SAFETY: the plug-in's function with its own controller ref and the ref it gave.
        let answer = state.call(CALL, || unsafe {
            f(c, from_raw(plugin_ref), E::TYPE.to_raw())
        })?;
        Ok(answer != 0)
    }

    /// Returns whether the plug-in's settings leave the recording's sound as it is.
    ///
    /// If so, bypassing or removing the plug-in would not change what is heard, though a playback
    /// region may still stretch or shift it. Some hosts, such as Pro Tools, show this as an
    /// indicator.
    ///
    /// `false` may be wrong: "it is valid for plug-in implementations to deliver false negatives",
    /// to save the cost of keeping track. A change of the answer arrives as a content change of the
    /// modification without
    /// [`SIGNAL_REMAINS_UNCHANGED`](crate::ContentUpdateFlags::SIGNAL_REMAINS_UNCHANGED).
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](ErrorKind::NotFound) for an unknown modification,
    /// [`Busy`](ErrorKind::Busy) while a content reader is open, [`Gone`](ErrorKind::Gone) while
    /// the controller closes, and [`Malformed`](ErrorKind::Malformed) if the plug-in lacks the
    /// call.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// # let main = main_thread();
    /// let controller = song(main)?;
    /// // The test plug-in answers that it may have changed the sound.
    /// assert!(!controller.preserves_source_signal(TUNED)?);
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub fn preserves_source_signal(
        &self,
        modification: AudioModificationId,
    ) -> Result<bool, Error> {
        const CALL: &str = "query whether the modification preserves the source signal";
        let state = &*self.state;
        state.ensure_open(CALL)?;
        state.ensure_no_readers(CALL)?;
        let plugin_ref = state.content_ref(CALL, modification)?;
        let (c, f) = callback!(state, CALL, isAudioModificationPreservingAudioSourceSignal)?;
        // SAFETY: the plug-in's function with its own controller ref and the ref it gave.
        let answer = state.call(CALL, || unsafe { f(c, from_raw(plugin_ref)) })?;
        Ok(answer != 0)
    }

    /// Asks the plug-in to analyse a recording, for the kinds of information in `types`.
    ///
    /// All kinds go in one call, as the header prefers. Progress arrives in
    /// [`Notices`](crate::Notices), and the result as a content change of the source.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidInput`](ErrorKind::InvalidInput) for an empty list, a kind the factory does
    /// not list in [`analyzeable_content_types`](crate::FactoryInfo::analyzeable_content_types) ("a
    /// non-empty subset"), or a deactivated source; [`NotFound`](ErrorKind::NotFound) for an
    /// unknown source; and [`Busy`](ErrorKind::Busy) while a content reader is open.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::{ContentTypeId, ErrorKind, TempoEntry};
    ///
    /// # let main = main_thread();
    /// let mut controller = song(main)?;
    /// controller.request_analysis(TAKE, &[ContentTypeId::TempoEntries])?;
    /// println!("still working: {}", controller.analysis_incomplete::<TempoEntry>(TAKE)?);
    ///
    /// // This plug-in does not analyse chords.
    /// let chords = controller.request_analysis(TAKE, &[ContentTypeId::SheetChords]);
    /// assert_eq!(chords.unwrap_err().kind(), ErrorKind::InvalidInput);
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    pub fn request_analysis(
        &mut self,
        source: AudioSourceId,
        types: &[ContentTypeId],
    ) -> Result<(), Error> {
        const CALL: &str = "request an analysis";
        let state = &*self.state;
        state.ensure_open(CALL)?;
        state.ensure_no_readers(CALL)?;
        if types.is_empty() {
            return Err(Error::invalid(CALL, "the content types are not empty"));
        }
        let offered = state.factory.info().analyzeable_content_types();
        if let Some(missing) = types.iter().find(|ty| !offered.contains(ty)) {
            return Err(Error::invalid(
                CALL,
                format_args!("the plug-in does not analyse {missing:?}"),
            ));
        }
        let plugin_ref = state.readable_ref(CALL, source)?;
        let raw: Vec<sys::ARAContentType> = types.iter().map(|ty| ty.to_raw() as _).collect();
        let (c, f) = callback!(state, CALL, requestAudioSourceContentAnalysis)?;
        // SAFETY: the plug-in's function and the ref it gave; the types are valid for the call only, which
        // is all the header asks.
        state.call(CALL, || unsafe {
            f(c, from_raw(plugin_ref), raw.len(), raw.as_ptr());
        })
    }
}

/// The events a plug-in has about one object, in its order.
///
/// Each item is the event, or the error that says why it could not be read. The reader is destroyed
/// when it is dropped. It borrows the [`DocumentController`], so no model call can be made while it
/// lives. `mem::forget` of a reader leaves it open: [`edit`](DocumentController::edit),
/// [`store`](DocumentController::store) and most other calls then return
/// [`Busy`](crate::ErrorKind::Busy). When the plug-in's controller is destroyed, the reader goes first.
///
/// See [`DocumentController::content_reader`] for an example.
///
/// # Examples
///
/// ```
/// use tutti_ara::{ContentReader, Error, Note};
///
/// fn count_pitched(notes: ContentReader<'_, Note>) -> Result<usize, Error> {
///     let mut pitched = 0;
///     for note in notes {
///         pitched += usize::from(note?.pitch.is_some());
///     }
///     Ok(pitched)
/// }
/// ```
pub struct ContentReader<'c, E> {
    state: &'c ControllerState,
    reader: usize,
    count: usize,
    next: usize,
    _event: PhantomData<fn() -> E>,
    /// A raw pointer, which keeps the reader on the model thread, as the controller's own does.
    _not_send: *const (),
}

impl<E: ContentEvent> Iterator for ContentReader<'_, E> {
    type Item = Result<E, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        const CALL: &str = "read a content event";
        if self.next >= self.count {
            return None;
        }
        let index = self.next;
        self.next += 1;
        let state = self.state;
        let event = callback!(state, CALL, getContentReaderDataForEvent).and_then(|(c, f)| {
            let index = i32::try_from(index).expect("an event count is an i32");
            // SAFETY: the plug-in's function with the reader it gave and an index below its count.
            state.call(CALL, || unsafe { f(c, from_raw(self.reader), index) })
        });
        Some(event.and_then(|pointer| {
            if pointer.is_null() {
                Err(Error::malformed(
                    CALL,
                    format_args!("the plug-in gave no event {index}"),
                ))
            } else {
                // SAFETY: the pointer is the event the plug-in returned for this reader's type, valid until
                // the next call, which is made after this copy.
                unsafe { sealed::Event::read(pointer.cast()) }.ok_or_else(|| {
                    Error::malformed(
                        CALL,
                        format_args!("the plug-in's event {index} holds a value the types refuse"),
                    )
                })
            }
        }))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.count - self.next;
        (left, Some(left))
    }
}

impl<E: ContentEvent> ExactSizeIterator for ContentReader<'_, E> {}
impl<E: ContentEvent> std::iter::FusedIterator for ContentReader<'_, E> {}

impl<E> Drop for ContentReader<'_, E> {
    fn drop(&mut self) {
        self.state.destroy_open_reader();
    }
}

impl<E> std::fmt::Debug for ContentReader<'_, E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContentReader")
            .field("events", &self.count)
            .field("next", &self.next)
            .finish()
    }
}
