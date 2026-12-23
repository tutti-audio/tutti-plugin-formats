//! The `clap_host_transport_control` the binding gives a plugin (`ext/draft`).

use clap_sys::ext::draft::transport_control::clap_host_transport_control;
use clap_sys::fixedpoint::clap_beattime;
use clap_sys::host::clap_host;
use tutti_units::Bpm;

use super::{block, queue_command};
use crate::codec::{beat_exact, beat_length_exact};
use crate::events::{SignatureNumber, TimeSignature};
use crate::ext::transport_control::TransportRequest;
use crate::host::HostEvent;

pub(super) static TRANSPORT_CONTROL: clap_host_transport_control = clap_host_transport_control {
    request_start: Some(request_start),
    request_stop: Some(request_stop),
    request_continue: Some(request_continue),
    request_pause: Some(request_pause),
    request_toggle_play: Some(request_toggle_play),
    request_jump: Some(request_jump),
    request_loop_region: Some(request_loop_region),
    request_toggle_loop: Some(request_toggle_loop),
    request_enable_loop: Some(request_enable_loop),
    request_record: Some(request_record),
    request_toggle_record: Some(request_toggle_record),
    request_tempo: Some(request_tempo),
    request_time_signature: Some(request_time_signature),
};

/// Queues a transport request, or counts it lost when the call is where main-thread state is out of reach,
/// the queue is full, or `make` finds the arguments out of CLAP's range.
fn transport(host: *const clap_host, make: impl FnOnce() -> Option<TransportRequest>) {
    // SAFETY: the plugin passes the `clap_host` it was given.
    if let Some(block) = unsafe { block(host) } {
        queue_command(block, || make().map(HostEvent::Transport));
    }
}

unsafe extern "C" fn request_start(host: *const clap_host) {
    transport(host, || Some(TransportRequest::Start));
}

unsafe extern "C" fn request_stop(host: *const clap_host) {
    transport(host, || Some(TransportRequest::Stop));
}

unsafe extern "C" fn request_continue(host: *const clap_host) {
    transport(host, || Some(TransportRequest::Continue));
}

unsafe extern "C" fn request_pause(host: *const clap_host) {
    transport(host, || Some(TransportRequest::Pause));
}

unsafe extern "C" fn request_toggle_play(host: *const clap_host) {
    transport(host, || Some(TransportRequest::TogglePlay));
}

unsafe extern "C" fn request_toggle_loop(host: *const clap_host) {
    transport(host, || Some(TransportRequest::ToggleLoop));
}

unsafe extern "C" fn request_toggle_record(host: *const clap_host) {
    transport(host, || Some(TransportRequest::ToggleRecord));
}

unsafe extern "C" fn request_jump(host: *const clap_host, position: clap_beattime) {
    transport(host, || beat_exact(position).map(TransportRequest::Jump));
}

unsafe extern "C" fn request_loop_region(
    host: *const clap_host,
    start: clap_beattime,
    duration: clap_beattime,
) {
    transport(host, || {
        Some(TransportRequest::LoopRegion {
            start: beat_exact(start)?,
            duration: beat_length_exact(duration)?,
        })
    });
}

unsafe extern "C" fn request_enable_loop(host: *const clap_host, enabled: bool) {
    transport(host, || Some(TransportRequest::EnableLoop(enabled)));
}

unsafe extern "C" fn request_record(host: *const clap_host, recording: bool) {
    transport(host, || Some(TransportRequest::Record(recording)));
}

unsafe extern "C" fn request_tempo(host: *const clap_host, tempo: f64) {
    transport(host, || Bpm::new(tempo).map(TransportRequest::Tempo));
}

unsafe extern "C" fn request_time_signature(host: *const clap_host, num: u16, denom: u16) {
    transport(host, || {
        Some(TransportRequest::TimeSignature(TimeSignature::new(
            SignatureNumber::new(num)?,
            SignatureNumber::new(denom)?,
        )))
    });
}
