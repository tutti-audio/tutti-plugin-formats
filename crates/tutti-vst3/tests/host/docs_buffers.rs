//! The claims of the audio buffer guide (`tutti_vst3::audio_buffer`) that no other test pins.

use tutti_buffers::{ChannelCount, Planes, PlanesMut};
use tutti_units::Samples;
use tutti_vst3::{AudioBuffer, AudioBufferMut, AudioInput, ErrorKind, Process, SilenceFlags};
use tutti_vst3_test_plugin::{GAIN_CLASS, kind};

use crate::fixture::{FRAMES, call_of, rig};

/// An output buffer's silence flags are the app's to read after the block: the plugin is sent none.
#[test]
fn an_outputs_silence_flags_are_not_sent_to_the_plugin() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    let main = vec![0.5f32; 2 * FRAMES];
    let mut out = vec![0.0f32; 2 * FRAMES];
    let _ = rig.lib.records();
    let inputs = [AudioInput::Buffer(AudioBuffer::from(
        Planes::new(&main, ChannelCount::STEREO).unwrap(),
    ))];
    let mut outs = [AudioBufferMut::silent(
        PlanesMut::new(&mut out, ChannelCount::STEREO).unwrap(),
    )];
    assert_eq!(outs[0].silence, SilenceFlags::first_n(2));
    audio
        .start_processing()
        .unwrap()
        .process(
            Process::<f32>::new(Samples::new(FRAMES))
                .audio_inputs(&inputs)
                .audio_outputs(&mut outs),
        )
        .unwrap();
    drop(audio);
    // The output bus is `dir 1`; `c` is the flags the plugin read.
    let output = rig
        .lib
        .of_kind(kind::PROCESS_BUS)
        .into_iter()
        .find(|r| r.a & 0xFF == 1)
        .expect("the output bus");
    assert_eq!(output.c, 0);
}

/// A buffer has its bus's channel count and the block's frame count.
#[test]
fn a_buffer_of_another_shape_than_its_bus_or_the_block_is_refused_uncalled() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    let _ = rig.lib.records();
    let samples = vec![0.5f32; 2 * FRAMES];
    // The block is `FRAMES` long; the gain effect's main buses are stereo.
    let mut refused = |name: &str,
                       in_channels: ChannelCount,
                       in_frames: usize,
                       out_channels: ChannelCount,
                       out_frames: usize| {
        let input = AudioInput::Buffer(AudioBuffer::from(
            Planes::new(&samples[..in_channels.count() * in_frames], in_channels).unwrap(),
        ));
        let inputs = [input];
        let mut out = vec![0.0f32; out_channels.count() * out_frames];
        let mut outs = [AudioBufferMut::from(
            PlanesMut::new(&mut out, out_channels).unwrap(),
        )];
        let error = audio
            .start_processing()
            .unwrap()
            .process(
                Process::<f32>::new(Samples::new(FRAMES))
                    .audio_inputs(&inputs)
                    .audio_outputs(&mut outs),
            )
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{name}");
        assert_eq!(call_of(&error), "process a block", "{name}");
    };
    let (stereo, mono) = (ChannelCount::STEREO, ChannelCount::MONO);
    refused(
        "an input of another channel count",
        mono,
        FRAMES,
        stereo,
        FRAMES,
    );
    refused(
        "an input of another frame count",
        stereo,
        FRAMES / 2,
        stereo,
        FRAMES,
    );
    refused(
        "an output of another channel count",
        stereo,
        FRAMES,
        mono,
        FRAMES,
    );
    refused(
        "an output of another frame count",
        stereo,
        FRAMES,
        stereo,
        FRAMES / 2,
    );
    drop(audio);
    assert!(
        rig.lib.of_kind(kind::PROCESS).is_empty(),
        "the plugin was never called"
    );
}
