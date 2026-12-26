//! The editor view role: what the app selects and hides.

use tutti_ara_sys as sys;

use super::{ExtensionInstance, Instance};
use crate::controller_state::{array_ptr, from_raw};
use crate::error::{Error, ErrorKind};
use crate::model::{range_ptr, range_raw};
use crate::value::{PlaybackRegionId, PlaybackTime, RegionSequenceId, TimeRange};

/// What the user has selected in your application, for the plug-in's editor to show.
///
/// Lists are ordered by importance (the most important first), and an empty selection is valid.
/// Build one with [`new`](Self::new) and the `with_*` methods.
///
/// # Examples
///
/// ```
/// use tutti_ara::tutti_units::Seconds;
/// use tutti_ara::{PlaybackRegionId, RegionSequenceId, TimeRange, ViewSelection};
///
/// let selection = ViewSelection::new()
///     .with_regions([PlaybackRegionId::new(1)])
///     .with_sequences([RegionSequenceId::new(1)])
///     .with_time_range(TimeRange::new(Seconds::new(8.0), Seconds::new(2.0)));
/// assert_ne!(selection, ViewSelection::new());
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ViewSelection {
    pub(crate) regions: Vec<PlaybackRegionId>,
    pub(crate) sequences: Vec<RegionSequenceId>,
    pub(crate) time_range: Option<TimeRange<PlaybackTime>>,
}

impl ViewSelection {
    /// Creates the empty selection.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the selected playback regions.
    ///
    /// See [`ViewSelection`] for an example.
    #[must_use]
    pub fn with_regions(mut self, regions: impl IntoIterator<Item = PlaybackRegionId>) -> Self {
        self.regions = regions.into_iter().collect();
        self
    }

    /// Sets the selected region sequences.
    ///
    /// See [`ViewSelection`] for an example.
    #[must_use]
    pub fn with_sequences(mut self, sequences: impl IntoIterator<Item = RegionSequenceId>) -> Self {
        self.sequences = sequences.into_iter().collect();
        self
    }

    /// Sets the selected span of the song.
    ///
    /// See [`ViewSelection`] for an example.
    #[must_use]
    pub fn with_time_range(mut self, range: TimeRange<PlaybackTime>) -> Self {
        self.time_range = Some(range);
        self
    }
}

/// The plug-in's editor window, told what you selected and hid.
///
/// "The calls should only be made while the plug-in is showing its UI, or before" (`ARAInterface.h`
/// line 3585): send the selection when the editor is opened (or reopened) and when it changes.
/// [`ExtensionInstance::editor_view`] makes the view.
///
/// # Examples
///
/// ```no_run
/// use tutti_ara::{EditorView, Error, RegionSequenceId, ViewSelection};
///
/// fn focus(mut view: EditorView<'_>, hidden: RegionSequenceId) -> Result<(), Error> {
///     view.notify_selection(&ViewSelection::new())?;
///     view.notify_hide_sequences(&[hidden])
/// }
/// ```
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

    /// Tells the editor the current selection, which replaces the previous one (`notifySelection`).
    ///
    /// A selected object you destroy afterwards is not an error for the plug-in ("selected objects
    /// may be deleted without updating the selection"), but the call names only objects the
    /// controller holds.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](ErrorKind::NotFound) for an id the controller does not hold,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a time range the header does not allow, and
    /// [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
    ///
    /// # Examples
    ///
    /// See [`EditorView`] for an example.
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

    /// Tells the editor which region sequences your application hides
    /// (`notifyHideRegionSequences`).
    ///
    /// The list replaces the previous one, so a sequence left out is shown again.
    ///
    /// # Errors
    ///
    /// Returns [`NotFound`](ErrorKind::NotFound) for a sequence the controller does not hold, and
    /// [`Gone`](ErrorKind::Gone) for a destroyed instance or a closing controller.
    ///
    /// # Examples
    ///
    /// See [`EditorView`] for an example.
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
