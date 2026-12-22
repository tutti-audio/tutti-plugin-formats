//! Inactive ports (audio-ports-activation.h: "Audio buffers must still be provided if the audio port is
//! deactivated. In such case, they shall be filled with 0 ... and the constant_mask shall be set"): a block
//! carries the active ports only and the binding gives the others its own zeros. And the sample width, which
//! is checked at activation against the active ports (audio-ports.h: "32 bits support is required for both
//! host and plugins. 64 bits audio is optional.").

use tutti_buffers::{ChannelCount, Float, MaxBlock, Planes, PlanesMut};
use tutti_clap::{
    AudioBuffer, AudioBufferMut, AudioInput, AudioPortsRescan, AudioThread, Direction, ErrorKind,
    Id, Inactive, Plugin, Process, SampleSize,
};
use tutti_clap_test_plugin::{Record, fault, kind, op, ports_fault};
use tutti_units::{SampleRate, Samples};

use crate::fixture::{
    EFFECT, FRAMES, INSTRUMENT, Lib, activate, activate_for, capacity, host, make,
};
use crate::process::start_here;

fn switch(plugin: &mut Plugin<Inactive>, direction: Direction, active: bool) {
    plugin
        .audio_ports_activation()
        .expect("the extension")
        .set_active(direction, 0, active, SampleSize::F32)
        .expect("the plugin takes port 0");
}

/// A block of `F` with a stereo input of `input` and a stereo output, either left out with `None`.
fn block<F: Float>(
    audio: &mut AudioThread<'_>,
    input: Option<&[F]>,
    output: Option<&mut [F]>,
) -> Result<(), ErrorKind> {
    let inputs = input.map(|data| {
        [AudioInput::Buffer(AudioBuffer::from(
            Planes::new(data, ChannelCount::STEREO).unwrap(),
        ))]
    });
    let mut outputs = output.map(|data| {
        [AudioBufferMut::from(
            PlanesMut::new(data, ChannelCount::STEREO).unwrap(),
        )]
    });
    let mut process = Process::<F>::new(Samples::new(FRAMES))
        .audio_inputs(inputs.as_ref().map_or(&[], |slots| &slots[..]));
    if let Some(outputs) = outputs.as_mut() {
        process = process.audio_outputs(outputs);
    }
    audio
        .start_processing()
        .unwrap()
        .process(process)
        .map(drop)
        .map_err(|e| e.kind())
}

/// The buffer record of the input (`true`) or output port, and its channels' records.
fn seen(records: &[Record], input: bool) -> (Record, Vec<Record>) {
    let is = |r: &&Record| r.i[0] == i64::from(input);
    let buffer = *records
        .iter()
        .filter(|r| r.kind == kind::BUFFER)
        .find(is)
        .expect("the port's buffer");
    let channels = records
        .iter()
        .filter(|r| r.kind == kind::CHANNEL)
        .filter(is)
        .copied()
        .collect();
    (buffer, channels)
}

#[test]
fn an_inactive_input_is_given_zeros_marked_constant() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), EFFECT);
    switch(&mut plugin, Direction::Input, false);
    let (mut plugin, mut processor) = activate(plugin);
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    let mut out = [1.0f32; 2 * FRAMES];
    block(&mut audio, None, Some(&mut out)).unwrap();
    let (buffer, channels) = seen(&lib.records(), true);
    assert_eq!(
        (buffer.i[2], buffer.i[4]),
        (2, 0b11),
        "two constant channels"
    );
    assert_ne!(buffer.i[5], 0, "32-bit data");
    assert_eq!(channels.len(), 2);
    assert!(channels.iter().all(|c| c.f == [0.0, 0.0]), "zeros");
    assert_eq!(out, [0.0; 2 * FRAMES], "the effect doubled zeros");
    assert_eq!(
        block(&mut audio, Some(&[0.0f32; 2 * FRAMES]), Some(&mut out)),
        Err(ErrorKind::InvalidInput),
        "a buffer for a port that is off"
    );
}

#[test]
fn an_inactive_output_is_zeroed_before_every_block() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    switch(&mut plugin, Direction::Output, false);
    let (mut plugin, mut processor) = activate(plugin);
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    // The instrument writes 0.25 and 0.5 into whatever it is given, after its records are taken.
    for _ in 0..2 {
        block::<f32>(&mut audio, None, None).unwrap();
        let (buffer, channels) = seen(&lib.records(), false);
        assert_eq!((buffer.i[2], buffer.i[4]), (2, 0b11));
        assert_eq!(channels.len(), 2);
        assert!(channels.iter().all(|c| c.f == [0.0, 0.0]), "{channels:?}");
    }
    let mut out = [0.0f32; 2 * FRAMES];
    assert_eq!(
        block(&mut audio, None, Some(&mut out)),
        Err(ErrorKind::InvalidInput)
    );
}

#[test]
fn an_in_place_input_cannot_share_an_inactive_output() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), EFFECT);
    switch(&mut plugin, Direction::Output, false);
    let (mut plugin, mut processor) = activate(plugin);
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    let error = audio
        .start_processing()
        .unwrap()
        .process(Process::<f32>::new(Samples::new(FRAMES)).audio_inputs(&[AudioInput::InPlace]))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(lib.of_kind(kind::PROCESS).is_empty());
}

fn try_activate<F: Float>(plugin: Plugin<Inactive>) -> Result<(), ErrorKind> {
    plugin
        .activate::<F>(
            SampleRate::new(48_000.0).unwrap(),
            Samples::new(1),
            MaxBlock::new(Samples::new(FRAMES)).unwrap(),
            capacity(),
        )
        .map(drop)
        .map_err(|failed| failed.error().kind())
}

#[test]
fn an_f64_activation_needs_the_flag_of_the_active_ports_only() {
    let lib = Lib::plain();
    let entry = lib.entry();
    lib.set_ports_fault(ports_fault::WIDE_OUTPUT);
    let mut plugin = make(&entry, EFFECT);
    assert_eq!(
        try_activate::<f64>(make(&entry, EFFECT)),
        Err(ErrorKind::Unsupported),
        "the active input is 32-bit only"
    );
    assert!(lib.of_kind(kind::ACTIVATE).is_empty(), "not called");

    switch(&mut plugin, Direction::Input, false);
    let (mut plugin, mut processor) = activate_for::<f64>(plugin);
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    let mut out = [1.0f64; 2 * FRAMES];
    block(&mut audio, None, Some(&mut out)).unwrap();
    let records = lib.records();
    let (input, _) = seen(&records, true);
    assert!(
        input.i[5] != 0 && input.i[6] == 0,
        "the 32-bit port got 32-bit zeros in an f64 block"
    );
    let (output, _) = seen(&records, false);
    assert!(output.i[5] == 0 && output.i[6] != 0, "data64");
    assert_eq!(out, [0.0; 2 * FRAMES]);
}

#[test]
fn an_activations_width_is_checked_on_each_block_and_32_bit_is_always_taken() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    assert_eq!(
        block(&mut audio, None, Some(&mut [0.0f64; 2 * FRAMES])),
        Err(ErrorKind::InvalidInput),
        "activated for 32-bit"
    );
    assert!(lib.of_kind(kind::PROCESS).is_empty());
    drop(audio);
    let (mut plugin, mut processor) = activate_for::<f64>(make(&entry, INSTRUMENT));
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    block(&mut audio, None, Some(&mut [0.0f32; 2 * FRAMES])).unwrap();
}

#[test]
fn a_switch_on_the_audio_thread_changes_the_block_and_outlives_the_activation() {
    let lib = Lib::plain();
    lib.set_fault(fault::CAN_ACTIVATE_WHILE_PROCESSING);
    let (mut plugin, mut processor) = activate(make(&lib.entry(), INSTRUMENT));
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    let mut out = [0.0f32; 2 * FRAMES];
    block(&mut audio, None, Some(&mut out)).unwrap();
    let off = |audio: &mut AudioThread<'_>, active| {
        audio
            .audio_ports_activation()
            .unwrap()
            .set_active(Direction::Output, 0, active, SampleSize::F32)
            .unwrap();
    };
    off(&mut audio, false);
    block::<f32>(&mut audio, None, None).unwrap();
    drop(audio);
    let (mut plugin, mut processor) = activate(plugin.deactivate().unwrap());
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    block::<f32>(&mut audio, None, None).unwrap();
    off(&mut audio, true);
    block(&mut audio, None, Some(&mut out)).unwrap();
    assert_eq!(out[FRAMES], 0.5, "channel 1 holds 0.25 * 2");
}

#[test]
fn a_32_bit_port_cannot_be_switched_on_in_an_f64_activation() {
    let lib = Lib::plain();
    lib.set_fault(fault::CAN_ACTIVATE_WHILE_PROCESSING);
    lib.set_ports_fault(ports_fault::WIDE_OUTPUT);
    let mut plugin = make(&lib.entry(), EFFECT);
    switch(&mut plugin, Direction::Input, false);
    let (mut plugin, mut processor) = activate_for::<f64>(plugin);
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    let refused = audio
        .audio_ports_activation()
        .unwrap()
        .set_active(Direction::Input, 0, true, SampleSize::F64)
        .unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::Unsupported);
    assert!(lib.of_kind(kind::SET_ACTIVE).is_empty(), "not called");
}

/// Whether the next activation still leaves the instrument's output off.
fn output_is_off(plugin: Plugin<Inactive>) -> bool {
    let (mut plugin, mut processor) = activate(plugin);
    let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
    block::<f32>(&mut audio, None, None).is_ok()
}

#[test]
fn a_new_port_list_or_configuration_starts_with_every_port_active() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let mut plugin = make(&entry, INSTRUMENT);
    switch(&mut plugin, Direction::Output, false);
    assert!(output_is_off(plugin), "the record is kept by default");

    let mut plugin = make(&entry, INSTRUMENT);
    switch(&mut plugin, Direction::Output, false);
    plugin
        .audio_ports_config()
        .unwrap()
        .select(Id::new(200).unwrap())
        .unwrap();
    assert!(!output_is_off(plugin), "after select");

    let lib = Lib::plain();
    let mut plugin = lib
        .entry()
        .plugin_factory()
        .unwrap()
        .create_plugin(
            &host().with_audio_ports(AudioPortsRescan::LIST),
            INSTRUMENT,
            None,
        )
        .unwrap();
    switch(&mut plugin, Direction::Output, false);
    lib.host_call(
        1,
        op::AUDIO_PORTS_RESCAN,
        i64::from(AudioPortsRescan::LIST.bits()),
    );
    assert!(!output_is_off(plugin), "after rescan(LIST)");
}
