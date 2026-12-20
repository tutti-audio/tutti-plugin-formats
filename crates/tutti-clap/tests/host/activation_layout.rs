//! What activation checks of the audio ports a plugin declares, and what `process` refuses of an in-place
//! pair the plugin did not declare.

use tutti_buffers::{ChannelCount, PlanesMut};
use tutti_clap::ErrorKind;
use tutti_clap::audio_buffer::{AudioBufferMut, AudioInput};
use tutti_clap::process::Process;
use tutti_clap_test_plugin::{kind, ports_fault};
use tutti_units::Samples;

use crate::fixture::{EFFECT, FRAMES, INSTRUMENT, Lib, activate, capacity, make};
use crate::process::start_here;

fn try_activate(
    plugin: tutti_clap::plugin::Plugin<tutti_clap::plugin::Inactive>,
) -> Result<(), tutti_clap::Failed<tutti_clap::plugin::Inactive>> {
    plugin
        .activate(
            tutti_units::SampleRate::new(48_000.0).unwrap(),
            Samples::new(1),
            tutti_buffers::MaxBlock::new(Samples::new(FRAMES)).unwrap(),
            capacity(),
        )
        .map(|_| ())
}

#[test]
fn a_port_with_more_channels_than_a_buffer_holds_is_refused_at_activate_as_malformed() {
    let lib = Lib::plain();
    let entry = lib.entry();
    // `ChannelCount` is a `u16`: this many is the most a buffer can hold, and one more is not a buffer.
    for (channels, fits) in [
        (0, true),
        (1, true),
        (u32::from(u16::MAX), true),
        (u32::from(u16::MAX) + 1, false),
        (u32::MAX, false),
    ] {
        lib.set_port_shape(channels, u64::MAX);
        let _ = lib.records();
        let plugin = make(&entry, INSTRUMENT);
        match (fits, try_activate(plugin)) {
            (true, Ok(())) => {}
            (false, Err(error)) => {
                assert_eq!(error.error().kind(), ErrorKind::Malformed, "{channels}");
                assert!(
                    error.error().reason().starts_with("activate: "),
                    "{}",
                    error.error()
                );
                assert!(
                    lib.of_kind(kind::ACTIVATE).is_empty(),
                    "{channels}: the plugin was never activated"
                );
                // The plugin comes back inactive and can be activated once its ports are sane.
                lib.set_port_shape(2, u64::MAX);
                let _ = activate(error.into_inner());
            }
            (fits, result) => panic!("{channels} channels: fits {fits}, got {:?}", result.err()),
        }
    }
}

#[test]
fn an_audio_ports_extension_that_cannot_be_read_is_malformed_at_activate() {
    for (fault, what) in [
        (ports_fault::GET_REFUSES, "a port it counted is refused"),
        (ports_fault::NO_GET, "the extension has no `get`"),
    ] {
        let lib = Lib::plain();
        let entry = lib.entry();
        lib.set_ports_fault(fault);
        let error = try_activate(make(&entry, INSTRUMENT)).unwrap_err();
        assert_eq!(error.error().kind(), ErrorKind::Malformed, "{what}");
        assert!(
            lib.of_kind(kind::ACTIVATE).is_empty(),
            "{what}: the plugin was never activated"
        );
        lib.set_ports_fault(0);
        let _ = activate(error.into_inner());
    }
}

#[test]
fn an_in_place_input_is_refused_unless_the_pair_names_each_other() {
    // The effect's input is 10 and its output 20, and the output names the input.
    for (pair, what) in [
        (999, "an output that does not exist"),
        (10, "itself"),
        (u64::from(u32::MAX), "no port"),
        (30, "another id"),
    ] {
        let lib = Lib::plain();
        lib.set_port_shape(2, pair);
        let entry = lib.entry();
        let (mut plugin, mut processor) = activate(make(&entry, EFFECT));
        let mut audio = start_here(&mut plugin, &mut processor, &lib);
        let mut data = [0f32; 2 * FRAMES];
        let mut out = [AudioBufferMut::from(
            PlanesMut::new(&mut data, ChannelCount::STEREO).unwrap(),
        )];
        let error = audio
            .process(
                Process::<f32>::new(Samples::new(FRAMES))
                    .audio_inputs(&[AudioInput::InPlace])
                    .audio_outputs(&mut out),
            )
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "pair names {what}");
        assert!(
            lib.of_kind(kind::PROCESS).is_empty(),
            "pair names {what}: the plugin was not called"
        );
    }
}
