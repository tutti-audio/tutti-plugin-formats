//! The editor view role: what the app selects and hides.

use tutti_ara_sys as sys;

use super::{ExtensionInstance, Instance};
use crate::controller_state::{array_ptr, from_raw};
use crate::error::{Error, ErrorKind};
use crate::model::{range_ptr, range_raw};
use crate::value::{PlaybackRegionId, PlaybackTime, RegionSequenceId, TimeRange};

/// What the app selected, for an editor view.
///
/// Lists are ordered by importance (the most important first), and an empty selection is valid. Built with
/// [`new`](Self::new) and the `with_*` methods, as the property types are.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ViewSelection {
    pub(crate) regions: Vec<PlaybackRegionId>,
    pub(crate) sequences: Vec<RegionSequenceId>,
    pub(crate) time_range: Option<TimeRange<PlaybackTime>>,
}

impl ViewSelection {
    /// The empty selection.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The selected playback regions.
    #[must_use]
    pub fn with_regions(mut self, regions: impl IntoIterator<Item = PlaybackRegionId>) -> Self {
        self.regions = regions.into_iter().collect();
        self
    }

    /// The selected region sequences.
    #[must_use]
    pub fn with_sequences(mut self, sequences: impl IntoIterator<Item = RegionSequenceId>) -> Self {
        self.sequences = sequences.into_iter().collect();
        self
    }

    /// The selected span of the song.
    #[must_use]
    pub fn with_time_range(mut self, range: TimeRange<PlaybackTime>) -> Self {
        self.time_range = Some(range);
        self
    }
}

/// The plug-in's editor view: told what the app selected and hid.
///
/// "The calls should only be made while the plug-in is showing its UI, or before" (`ARAInterface.h`
/// line 3585): the app sends the selection when the editor is opened (or reopened) and when it changes.
pub struct EditorView<'a> {
    pub(super) bound: &'a mut ExtensionInstance,
}

impl std::fmt::Debug for EditorView<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditorView").finish_non_exhaustive()
    }
}

impl EditorView<'_> {
    fn parts(
        instance: &Instance,
        call: &'static str,
    ) -> Result<(usize, sys::ARAEditorViewInterface), Error> {
        instance
            .extension
            .get()
            .and_then(|extension| extension.editor_view)
            .ok_or_else(|| Error::in_call(ErrorKind::Gone, call, "the bind did not finish"))
    }

    /// `notifySelection`: replaces the previous selection. A selected object the app has since destroyed is
    /// not an error for the plug-in ("selected objects may be deleted without updating the selection"), but
    /// the call names only objects the controller holds.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an id the controller does not hold,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a time range the header does not allow,
    /// [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
    pub fn notify_selection(&mut self, selection: &ViewSelection) -> Result<(), Error> {
        const CALL: &str = "notify an editor view of the selection";
        let instance = self.bound.live(CALL)?;
        let (view, table) = Self::parts(&instance, CALL)?;
        let function = { table.notifySelection }
            .ok_or_else(|| Error::malformed(CALL, "the editor view has no notifySelection"))?;
        let range = range_raw(CALL, selection.time_range)?;
        let (regions, sequences) = {
            let tables = instance.state.tables.lock();
            let regions = selection
                .regions
                .iter()
                .map(|id| {
                    tables
                        .regions
                        .live(*id)
                        .map(|(_, entry)| from_raw(entry.plugin_ref))
                        .ok_or_else(|| {
                            Error::in_call(
                                ErrorKind::NotFound,
                                CALL,
                                format_args!(
                                    "the controller holds no playback region {}",
                                    id.get()
                                ),
                            )
                        })
                })
                .collect::<Result<Vec<sys::ARAPlaybackRegionRef>, _>>()?;
            let sequences = selection
                .sequences
                .iter()
                .map(|id| {
                    tables
                        .sequences
                        .live(*id)
                        .map(|(_, entry)| from_raw(entry.plugin_ref))
                        .ok_or_else(|| {
                            Error::in_call(
                                ErrorKind::NotFound,
                                CALL,
                                format_args!(
                                    "the controller holds no region sequence {}",
                                    id.get()
                                ),
                            )
                        })
                })
                .collect::<Result<Vec<sys::ARARegionSequenceRef>, _>>()?;
            (regions, sequences)
        };
        let raw = sys::ARAViewSelection {
            structSize: size_of::<sys::ARAViewSelection>(),
            playbackRegionRefsCount: regions.len(),
            playbackRegionRefs: array_ptr(&regions),
            regionSequenceRefsCount: sequences.len(),
            regionSequenceRefs: array_ptr(&sequences),
            timeRange: range_ptr(&range),
        };
        instance.state.call(CALL, || {
            // SAFETY: the plug-in's function with the view ref it gave; the selection and the arrays it points
            // to live through the call, and the plug-in copies what it keeps ("the data is only valid during
            // the call").
            unsafe { function(from_raw(view), &raw const raw) }
        })
    }

    /// `notifyHideRegionSequences`: the sequences the editor hides; it un-hides what was hidden before.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for a sequence the controller does not hold,
    /// [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
    pub fn notify_hide_sequences(&mut self, sequences: &[RegionSequenceId]) -> Result<(), Error> {
        const CALL: &str = "notify an editor view of the hidden region sequences";
        let instance = self.bound.live(CALL)?;
        let (view, table) = Self::parts(&instance, CALL)?;
        let function = { table.notifyHideRegionSequences }.ok_or_else(|| {
            Error::malformed(CALL, "the editor view has no notifyHideRegionSequences")
        })?;
        let refs = {
            let tables = instance.state.tables.lock();
            sequences
                .iter()
                .map(|id| {
                    tables
                        .sequences
                        .live(*id)
                        .map(|(_, entry)| from_raw(entry.plugin_ref))
                        .ok_or_else(|| {
                            Error::in_call(
                                ErrorKind::NotFound,
                                CALL,
                                format_args!(
                                    "the controller holds no region sequence {}",
                                    id.get()
                                ),
                            )
                        })
                })
                .collect::<Result<Vec<sys::ARARegionSequenceRef>, _>>()?
        };
        instance.state.call(CALL, || {
            // SAFETY: as for `notify_selection`.
            unsafe { function(from_raw(view), refs.len(), array_ptr(&refs)) }
        })
    }
}
