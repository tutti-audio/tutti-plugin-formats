use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc::TrySendError;

use crate::audio::ReadFailure;
use crate::playback::PlaybackRequest;
use crate::value::{
    AnalysisState, AudioModificationId, AudioSourceId, ContentUpdateFlags, ModificationTime,
    PlaybackRegionId, PlaybackTime, TimeRange,
};
use tutti_units::{Normalized, Seconds};

/// The state of one analysis, the latest the plug-in reported for a source.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AnalysisNotice {
    /// The audio source being analysed.
    pub source: AudioSourceId,
    /// Where the analysis stands.
    pub state: AnalysisState,
    /// How far it is.
    pub progress: Normalized,
}

/// The levels that changed since the last [`take_notices`](crate::DocumentController::take_notices): the
/// latest value of each, as a level is.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Notices {
    /// The latest analysis state of each source that reported one, in the order they first reported.
    pub analysis: Vec<AnalysisNotice>,
    /// The latest progress of storing an archive.
    pub archiving: Option<Normalized>,
    /// The latest progress of restoring an archive.
    pub unarchiving: Option<Normalized>,
    /// The reads and reader creations the app's audio access failed, oldest first (the newest
    /// [`MAX_READ_FAILURES`] are kept; [`Counts::read_failures`](crate::Counts::read_failures) counts all).
    pub read_failures: Vec<ReadFailure>,
}

impl Notices {
    /// Whether nothing changed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.analysis.is_empty()
            && self.archiving.is_none()
            && self.unarchiving.is_none()
            && self.read_failures.is_empty()
    }
}

/// The most failures of the audio access [`Notices`] keeps.
pub const MAX_READ_FAILURES: usize = 32;

/// The content of an object the plug-in reads changed: the host should treat it as modified (and saved
/// state as dirty).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ModelUpdate {
    /// The content of an audio source changed.
    AudioSource {
        /// The source.
        id: AudioSourceId,
        /// The changed range, or `None` when all of it may have changed.
        range: Option<TimeRange<ModificationTime>>,
        /// What the change leaves unchanged: empty when everything may have changed.
        remains_unchanged: ContentUpdateFlags,
    },
    /// The content of an audio modification changed.
    AudioModification {
        /// The modification.
        id: AudioModificationId,
        /// The changed range, or `None` when all of it may have changed.
        range: Option<TimeRange<ModificationTime>>,
        /// What the change leaves unchanged.
        remains_unchanged: ContentUpdateFlags,
    },
    /// The content of a playback region changed.
    PlaybackRegion {
        /// The region.
        id: PlaybackRegionId,
        /// The changed range, or `None` when all of it may have changed.
        range: Option<TimeRange<PlaybackTime>>,
        /// What the change leaves unchanged.
        remains_unchanged: ContentUpdateFlags,
    },
}

/// One thing the plug-in tells the host, drained by [`events`](crate::DocumentController::events).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Event {
    /// An object's content changed (coalesced).
    ModelUpdate(ModelUpdate),
    /// The plug-in's document data changed (2.3: `notifyDocumentDataChanged`): a host that saves "when the
    /// plug-in's state changed" saves. Once per set flag.
    DocumentDataChanged,
    /// The plug-in asked the host to change playback, which the host may ignore (see
    /// [`PlaybackRequest`]). Taken after the model updates and the document-data flag: the latest request to
    /// move the position, the latest to set the cycle range, then the other requests oldest first.
    PlaybackRequest(PlaybackRequest),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Target {
    Source(AudioSourceId),
    Modification(AudioModificationId),
    Region(PlaybackRegionId),
}

/// A changed range as `(start, end)` in seconds; `None` is everything.
type Span = Option<(f64, f64)>;

#[derive(Clone, Copy, Debug)]
struct Dirty {
    target: Target,
    span: Span,
    remains: ContentUpdateFlags,
}

impl Dirty {
    fn into_update(self) -> ModelUpdate {
        let range =
            |span: Span| span.map(|(start, end)| (Seconds::new(start), Seconds::new(end - start)));
        match self.target {
            Target::Source(id) => ModelUpdate::AudioSource {
                id,
                range: range(self.span).map(|(s, d)| TimeRange::new(s, d)),
                remains_unchanged: self.remains,
            },
            Target::Modification(id) => ModelUpdate::AudioModification {
                id,
                range: range(self.span).map(|(s, d)| TimeRange::new(s, d)),
                remains_unchanged: self.remains,
            },
            Target::Region(id) => ModelUpdate::PlaybackRegion {
                id,
                range: range(self.span).map(|(s, d)| TimeRange::new(s, d)),
                remains_unchanged: self.remains,
            },
        }
    }
}

/// The range a plug-in reported, as a span: a range that is not finite, or has a negative duration, is
/// treated as "everything" so that nothing is lost.
pub(crate) fn span_of(start: f64, duration: f64) -> Span {
    (start.is_finite() && duration.is_finite() && duration >= 0.0)
        .then_some((start, start + duration))
}

/// An update's range as a span.
fn span_in<D>(range: Option<TimeRange<D>>) -> Span {
    range.and_then(|range| span_of(range.start().get(), range.duration().get()))
}

/// The coalescing queue of one controller: what [`DocumentController::events`](crate::DocumentController::events)
/// and [`take_notices`](crate::DocumentController::take_notices) drain.
///
/// An app that receives a controller's events from another process queues them here, so that what is not yet
/// drained coalesces and drops as it does in process: one record of each object, levels replaced by later ones,
/// commands in order up to the capacity, the newest [`MAX_READ_FAILURES`] read failures.
///
/// [`Default`] takes no playback command.
#[derive(Debug, Default)]
pub struct EventQueue {
    next_seq: u64,
    order: BTreeMap<u64, Dirty>,
    index: HashMap<Target, u64>,
    document_data: bool,
    analysis: Vec<AnalysisNotice>,
    archiving: Option<Normalized>,
    unarchiving: Option<Normalized>,
    read_failures: Vec<ReadFailure>,
    /// The latest request to move the position: a level, so a newer one replaces it.
    position: Option<PlaybackRequest>,
    /// The latest request to set the cycle range: a level too.
    cycle: Option<PlaybackRequest>,
    /// The commands (start, stop, enable the cycle), in order.
    requests: std::collections::VecDeque<PlaybackRequest>,
    request_capacity: usize,
}

impl EventQueue {
    /// An empty queue holding at most `request_capacity` playback commands.
    #[must_use]
    pub fn with_request_capacity(request_capacity: usize) -> Self {
        Self {
            requests: std::collections::VecDeque::with_capacity(request_capacity),
            request_capacity,
            ..Self::default()
        }
    }

    /// Queues `event`. A model update joins the object's queued one (the union of the ranges, the
    /// intersection of what remains unchanged).
    ///
    /// # Errors
    ///
    /// [`Full`](TrySendError::Full) with the event, for a playback command past the capacity.
    pub fn push(&mut self, event: Event) -> Result<(), TrySendError<Event>> {
        match event {
            Event::ModelUpdate(update) => {
                let (target, span, remains) = match update {
                    ModelUpdate::AudioSource {
                        id,
                        range,
                        remains_unchanged,
                    } => (Target::Source(id), span_in(range), remains_unchanged),
                    ModelUpdate::AudioModification {
                        id,
                        range,
                        remains_unchanged,
                    } => (Target::Modification(id), span_in(range), remains_unchanged),
                    ModelUpdate::PlaybackRegion {
                        id,
                        range,
                        remains_unchanged,
                    } => (Target::Region(id), span_in(range), remains_unchanged),
                };
                self.mark(target, span, remains);
            }
            Event::DocumentDataChanged => self.mark_document_data(),
            Event::PlaybackRequest(request) => {
                if !self.push_request(request) {
                    return Err(TrySendError::Full(event));
                }
            }
        }
        Ok(())
    }

    /// Queues `notices`: the latest analysis state of each source, the latest archiving progress, the newest
    /// read failures.
    pub fn push_notices(&mut self, notices: Notices) {
        for notice in notices.analysis {
            self.set_analysis(notice);
        }
        if let Some(progress) = notices.archiving {
            self.set_archiving(progress);
        }
        if let Some(progress) = notices.unarchiving {
            self.set_unarchiving(progress);
        }
        for failure in notices.read_failures {
            self.push_read_failure(failure.audio_source, &failure.error);
        }
    }

    /// Drops what is queued about `source`: for the call that destroys it.
    pub fn forget_source(&mut self, source: AudioSourceId) {
        self.forget(Target::Source(source));
    }

    /// Drops what is queued about `modification`: for the call that destroys it.
    pub fn forget_modification(&mut self, modification: AudioModificationId) {
        self.forget(Target::Modification(modification));
    }

    /// Drops what is queued about `region`: for the call that destroys it.
    pub fn forget_region(&mut self, region: PlaybackRegionId) {
        self.forget(Target::Region(region));
    }

    /// Queues a request; `false` when it is a command and the queue is full (the request is dropped). A
    /// position or a cycle range is a level: it replaces the one held and is never refused.
    pub(crate) fn push_request(&mut self, request: PlaybackRequest) -> bool {
        match request {
            PlaybackRequest::SetPosition(_) => self.position = Some(request),
            PlaybackRequest::SetCycle { .. } => self.cycle = Some(request),
            _ => {
                if self.requests.len() >= self.request_capacity {
                    return false;
                }
                self.requests.push_back(request);
            }
        }
        true
    }

    /// Records that `target` changed over `span`, leaving `remains` unchanged. A record that exists is
    /// widened: the union of the spans (`None` wins), the intersection of the flags.
    pub(crate) fn mark(&mut self, target: Target, span: Span, remains: ContentUpdateFlags) {
        if let Some(seq) = self.index.get(&target)
            && let Some(dirty) = self.order.get_mut(seq)
        {
            dirty.span = match (dirty.span, span) {
                (Some((a0, a1)), Some((b0, b1))) => Some((a0.min(b0), a1.max(b1))),
                _ => None,
            };
            dirty.remains &= remains;
            return;
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        self.order.insert(
            seq,
            Dirty {
                target,
                span,
                remains,
            },
        );
        self.index.insert(target, seq);
    }

    pub(crate) fn mark_document_data(&mut self) {
        self.document_data = true;
    }

    /// The latest analysis state of `source`.
    pub(crate) fn set_analysis(&mut self, notice: AnalysisNotice) {
        match self.analysis.iter_mut().find(|n| n.source == notice.source) {
            Some(slot) => *slot = notice,
            None => self.analysis.push(notice),
        }
    }

    pub(crate) fn set_archiving(&mut self, progress: Normalized) {
        self.archiving = Some(progress);
    }

    /// Records a failure of the app's audio access, keeping the newest [`MAX_READ_FAILURES`].
    pub(crate) fn push_read_failure(
        &mut self,
        source: AudioSourceId,
        error: &crate::audio::ReadError,
    ) {
        if self.read_failures.len() == MAX_READ_FAILURES {
            self.read_failures.remove(0);
        }
        self.read_failures.push(ReadFailure {
            audio_source: source,
            error: error.clone(),
        });
    }

    pub(crate) fn set_unarchiving(&mut self, progress: Normalized) {
        self.unarchiving = Some(progress);
    }

    /// Takes the next event: the oldest model update, then the document-data change, then the playback levels
    /// and commands.
    pub fn pop(&mut self) -> Option<Event> {
        if let Some((_, dirty)) = self.order.pop_first() {
            self.index.remove(&dirty.target);
            return Some(Event::ModelUpdate(dirty.into_update()));
        }
        if std::mem::take(&mut self.document_data) {
            return Some(Event::DocumentDataChanged);
        }
        // The levels come before the commands: a plug-in that moves and then starts is served in that order.
        self.position
            .take()
            .or_else(|| self.cycle.take())
            .or_else(|| self.requests.pop_front())
            .map(Event::PlaybackRequest)
    }

    /// Takes the queued notices.
    pub fn take_notices(&mut self) -> Notices {
        Notices {
            analysis: std::mem::take(&mut self.analysis),
            archiving: self.archiving.take(),
            unarchiving: self.unarchiving.take(),
            read_failures: std::mem::take(&mut self.read_failures),
        }
    }

    /// Forgets what refers to a destroyed object, so a late record names nothing that is gone.
    pub(crate) fn forget(&mut self, target: Target) {
        if let Some(seq) = self.index.remove(&target) {
            self.order.remove(&seq);
        }
        if let Target::Source(id) = target {
            self.analysis.retain(|n| n.source != id);
            self.read_failures.retain(|f| f.audio_source != id);
        }
    }
}

/// The draining iterator of [`DocumentController::events`](crate::DocumentController::events): each `next`
/// takes the oldest event; what is not taken stays queued, as `mpsc::Receiver::try_iter` leaves it.
pub struct Events<'a> {
    pub(crate) record: &'a crate::record::Record,
}

impl Iterator for Events<'_> {
    type Item = Event;

    fn next(&mut self) -> Option<Event> {
        self.record.pending.lock().pop()
    }
}

impl std::iter::FusedIterator for Events<'_> {}

impl std::fmt::Debug for Events<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Events").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(update: &ModelUpdate) -> Option<(f64, f64)> {
        match update {
            ModelUpdate::AudioSource { range, .. }
            | ModelUpdate::AudioModification { range, .. } => {
                range.map(|r| (r.start().get(), r.duration().get()))
            }
            ModelUpdate::PlaybackRegion { range, .. } => {
                range.map(|r| (r.start().get(), r.duration().get()))
            }
        }
    }

    #[test]
    fn records_of_one_object_coalesce_into_a_union_and_an_intersection() {
        let mut pending = EventQueue::default();
        let target = Target::Source(AudioSourceId::new(1));
        let all = ContentUpdateFlags::all();
        pending.mark(target, Some((1.0, 3.0)), all);
        pending.mark(
            target,
            Some((2.0, 6.0)),
            ContentUpdateFlags::NOTE_REMAINS_UNCHANGED,
        );
        let Some(Event::ModelUpdate(update)) = pending.pop() else {
            panic!("one record")
        };
        assert_eq!(span(&update), Some((1.0, 5.0)));
        assert!(matches!(
            update,
            ModelUpdate::AudioSource { remains_unchanged, .. } if remains_unchanged == ContentUpdateFlags::NOTE_REMAINS_UNCHANGED
        ));
        assert_eq!(pending.pop(), None);
    }

    #[test]
    fn an_unbounded_range_wins_and_a_bad_range_is_everything() {
        let mut pending = EventQueue::default();
        let target = Target::Region(PlaybackRegionId::new(2));
        pending.mark(target, span_of(0.0, 1.0), ContentUpdateFlags::all());
        pending.mark(target, span_of(0.0, f64::NAN), ContentUpdateFlags::all());
        let Some(Event::ModelUpdate(update)) = pending.pop() else {
            panic!("one record")
        };
        assert_eq!(span(&update), None);
    }

    #[test]
    fn records_drain_oldest_first_then_the_document_data_flag_once() {
        let mut pending = EventQueue::default();
        pending.mark_document_data();
        pending.mark_document_data();
        pending.mark(
            Target::Source(AudioSourceId::new(1)),
            None,
            ContentUpdateFlags::empty(),
        );
        pending.mark(
            Target::Modification(AudioModificationId::new(1)),
            None,
            ContentUpdateFlags::empty(),
        );
        pending.mark(
            Target::Source(AudioSourceId::new(1)),
            None,
            ContentUpdateFlags::empty(),
        );
        assert!(matches!(
            pending.pop(),
            Some(Event::ModelUpdate(ModelUpdate::AudioSource { .. }))
        ));
        assert!(matches!(
            pending.pop(),
            Some(Event::ModelUpdate(ModelUpdate::AudioModification { .. }))
        ));
        assert_eq!(pending.pop(), Some(Event::DocumentDataChanged));
        assert_eq!(pending.pop(), None);
    }

    #[test]
    fn the_latest_analysis_state_of_a_source_replaces_the_earlier_one() {
        let mut pending = EventQueue::default();
        let source = AudioSourceId::new(4);
        let notice = |state, p| AnalysisNotice {
            source,
            state,
            progress: Normalized::new(p).unwrap(),
        };
        pending.set_analysis(notice(AnalysisState::Started, 0.0));
        pending.set_analysis(notice(AnalysisState::Updated, 0.5));
        let notices = pending.take_notices();
        assert_eq!(notices.analysis, vec![notice(AnalysisState::Updated, 0.5)]);
        assert!(pending.take_notices().is_empty());
    }

    #[test]
    fn queued_notices_join_as_the_ones_a_controller_records_do() {
        let source = AudioSourceId::new(1);
        let notice = |state, progress| AnalysisNotice {
            source,
            state,
            progress: Normalized::new(progress).unwrap(),
        };
        let failure = |number: usize| ReadFailure {
            audio_source: source,
            error: crate::audio::ReadError::new(number.to_string()),
        };
        let first = Notices {
            analysis: vec![notice(AnalysisState::Started, 0.0)],
            archiving: Normalized::new(0.25),
            unarchiving: None,
            read_failures: (0..MAX_READ_FAILURES).map(failure).collect(),
        };
        let second = Notices {
            analysis: vec![notice(AnalysisState::Updated, 0.5)],
            archiving: None,
            unarchiving: Normalized::new(0.75),
            read_failures: vec![failure(MAX_READ_FAILURES)],
        };
        let mut queue = EventQueue::default();
        queue.push_notices(first);
        queue.push_notices(second);
        let taken = queue.take_notices();
        assert_eq!(taken.analysis, [notice(AnalysisState::Updated, 0.5)]);
        assert_eq!(taken.archiving, Normalized::new(0.25));
        assert_eq!(taken.unarchiving, Normalized::new(0.75));
        let kept: Vec<_> = (1..=MAX_READ_FAILURES).map(failure).collect();
        assert_eq!(taken.read_failures, kept);
        assert!(queue.take_notices().is_empty());
    }
}
