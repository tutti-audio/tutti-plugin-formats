//! The plug-in asks the host to start, stop or move playback (`ARAPlaybackControllerInterface`).
//!
//! The header: "The functions in this interface may be called concurrently, but not from render-threads. The
//! host may choose to ignore any of these requests." So the callback
//!
//! 1. checks for a realtime scope first, before any lookup: such a request is counted in
//!    [`rt_requests`](crate::Counts::rt_requests) (process-wide, since finding the controller takes a lock) and
//!    dropped, touching neither the registry nor any table;
//! 2. otherwise finds the controller and queues the request in a queue of the capacity the app chose with
//!    [`with_playback_requests`](crate::HostServicesBuilder::with_playback_requests). A position and a cycle
//!    range are levels (the latest of each is kept, so the newest is never the one lost); start, stop and
//!    enabling the cycle are commands, kept in order, and a full queue drops the newest and counts it in
//!    [`playback_requests_lost`](crate::Counts::playback_requests_lost);
//! 3. the app drains the queue with [`events`](crate::DocumentController::events) as
//!    [`Event::PlaybackRequest`](crate::Event::PlaybackRequest), and decides what to do: the current state of
//!    playback travels through the companion API, not through ARA.

use tutti_ara_sys as sys;
use tutti_units::Seconds;

use crate::host::with_record;
use crate::table::Kind;

/// What the plug-in asked the host to do with playback.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum PlaybackRequest {
    /// Start playback.
    Start,
    /// Stop playback.
    Stop,
    /// Move the playback position, playing or stopped.
    SetPosition(Seconds),
    /// Set the playback cycle range.
    SetCycle {
        /// Where the cycle starts.
        start: Seconds,
        /// How long it lasts.
        duration: Seconds,
    },
    /// Enable or disable the playback cycle.
    EnableCycle(bool),
}

/// Runs a request callback: the realtime check comes first.
fn request(
    controller: sys::ARAPlaybackControllerHostRef,
    make: impl FnOnce() -> Option<PlaybackRequest>,
) {
    if tutti_rt_scope::RealtimeScope::is_inside() {
        crate::counts::rt_request();
        return;
    }
    with_record(controller.addr(), Kind::ControllerPlayback, (), |record| {
        let Some(request) = make() else {
            record.counters.bad_arguments.add(1);
            return;
        };
        if !record.pending.lock().push_request(request) {
            record.counters.playback_requests_lost.add(1);
        }
    });
}

unsafe extern "C" fn start(controller: sys::ARAPlaybackControllerHostRef) {
    request(controller, || Some(PlaybackRequest::Start));
}

unsafe extern "C" fn stop(controller: sys::ARAPlaybackControllerHostRef) {
    request(controller, || Some(PlaybackRequest::Stop));
}

unsafe extern "C" fn set_position(
    controller: sys::ARAPlaybackControllerHostRef,
    position: sys::ARATimePosition,
) {
    request(controller, || {
        position
            .is_finite()
            .then(|| PlaybackRequest::SetPosition(Seconds::new(position)))
    });
}

unsafe extern "C" fn set_cycle(
    controller: sys::ARAPlaybackControllerHostRef,
    start: sys::ARATimePosition,
    duration: sys::ARATimeDuration,
) {
    request(controller, || {
        (start.is_finite() && duration.is_finite() && duration >= 0.0).then(|| {
            PlaybackRequest::SetCycle {
                start: Seconds::new(start),
                duration: Seconds::new(duration),
            }
        })
    });
}

unsafe extern "C" fn enable_cycle(
    controller: sys::ARAPlaybackControllerHostRef,
    enable: sys::ARABool,
) {
    request(controller, || {
        Some(PlaybackRequest::EnableCycle(enable != 0))
    });
}

pub(crate) static PLAYBACK: sys::ARAPlaybackControllerInterface =
    sys::ARAPlaybackControllerInterface {
        structSize: sys::implemented_size::<sys::ARAPlaybackControllerInterface>(
            "requestEnableCycle",
        ),
        requestStartPlayback: Some(start),
        requestStopPlayback: Some(stop),
        requestSetPlaybackPosition: Some(set_position),
        requestSetCycleRange: Some(set_cycle),
        requestEnableCycle: Some(enable_cycle),
    };
