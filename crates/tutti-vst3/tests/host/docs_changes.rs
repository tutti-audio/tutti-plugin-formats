//! The claims of the parameter change guide (`tutti_vst3::param_changes`) that no other test pins.

use tutti_vst3::{ChangeCapacity, ErrorKind, OutChanges};
use tutti_vst3_test_plugin::{GAIN_CLASS, kind};

use crate::blocks::{self, GAIN, Io, Opts, point, queue};
use crate::fixture::{FRAMES, rig};

/// A queue's points are sorted, not strictly increasing: two points at one offset make a jump.
#[test]
fn two_points_at_one_offset_are_a_jump_and_not_refused() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    let mut io = Io::<f32>::new(FRAMES);
    let jump = [point(5, 0.25), point(5, 0.75)];
    let queues = [queue(GAIN, &jump)];
    blocks::gain(
        &mut audio,
        &mut io,
        Opts {
            changes: &queues,
            ..Opts::default()
        },
    )
    .unwrap();
}

/// A block of no frames takes offset 0 and no other.
#[test]
fn a_flush_takes_offset_zero_and_refuses_a_later_offset() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    let mut out = OutChanges::with_capacity(ChangeCapacity::new(4, 8));
    let at_zero = [point(0, 0.25)];
    audio
        .start_processing()
        .unwrap()
        .flush(&[queue(GAIN, &at_zero)], &mut out)
        .unwrap();
    let later = [point(1, 0.25)];
    let error = audio
        .start_processing()
        .unwrap()
        .flush(&[queue(GAIN, &later)], &mut out)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    drop(audio);
    assert_eq!(
        rig.lib.of_kind(kind::PROCESS).len(),
        1,
        "only the first flush reached the plugin"
    );
}
