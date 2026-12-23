use tutti_ara_sys as sys;
use tutti_units::Seconds;

use crate::host::with_record;
use crate::table::Kind;

/// What the plug-in asked the host to do with playback.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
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
        crate::counts::realtime_request();
        return;
    }
    with_record(controller.addr(), Kind::ControllerPlayback, (), |record| {
        let Some(request) = make() else {
            record.counters.bad_arguments.add(1);
            return;
        };
        // The queue's lock is released before the app is woken.
        let queued = record.pending.lock().push_request(request);
        if !queued {
            record.counters.playback_requests_lost.add(1);
        } else if let Some(wake) = &record.services.playback_wake {
            wake();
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
