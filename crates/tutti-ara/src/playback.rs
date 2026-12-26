use tutti_ara_sys as sys;
use tutti_units::Seconds;

use crate::host::with_state;
use crate::table::Kind;
use crate::value::{PlaybackTime, TimeRange};

/// Something the plug-in asks the host to do with playback, such as when the user presses play in
/// its window.
///
/// Offer the service with
/// [`with_playback_requests`](crate::HostServicesBuilder::with_playback_requests) and read the
/// requests as [`Event::PlaybackRequest`](crate::Event). The header: "The functions in this
/// interface may be called concurrently, but not from render-threads. The host may choose to ignore
/// any of these requests." One made on a marked audio thread is dropped and counted.
///
/// The current playback position reaches the plug-in through its plug-in format, not through ARA.
///
/// # Examples
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// use tutti_ara::{Event, PlaybackRequest};
///
/// # let main = main_thread();
/// let services = HostServices::builder(NoAudio).with_playback_requests(16).build();
/// let mut controller = controller_with(main, services);
/// for event in controller.events() {
///     if let Event::PlaybackRequest(request) = event {
///         match request {
///             PlaybackRequest::Start => println!("press play"),
///             PlaybackRequest::SetPosition(at) => println!("go to {} s", at.get()),
///             other => println!("{other:?}"),
///         }
///     }
/// }
/// # Ok::<(), tutti_ara::Error>(())
/// ```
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
    SetCycle(TimeRange<PlaybackTime>),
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
    with_state(controller.addr(), Kind::ControllerPlayback, (), |state| {
        let Some(request) = make() else {
            state.counters.bad_arguments.add(1);
            return;
        };
        // The queue's lock is released before the app is notified.
        let queued = state.pending.lock().push_request(request);
        if !queued {
            state.counters.playback_requests_lost.add(1);
        } else if let Some(notify) = &state.services.playback_notify {
            notify();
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
            PlaybackRequest::SetCycle(TimeRange::new(Seconds::new(start), Seconds::new(duration)))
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
