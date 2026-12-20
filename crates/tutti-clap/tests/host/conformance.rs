//! CLAP 1.2.10 rules the binding keeps that a header states: what a plugin's note end may carry, where the
//! reads of a port are allowed, and what a descriptor, a timer and an invalidation source must hold.

use tutti_clap::ErrorKind;
use tutti_clap::events::EventBody;
use tutti_clap::events::EventCapacity;
use tutti_clap::ext::audio_ports::Direction;
use tutti_clap::host::HostExtensions;
use tutti_clap::process::OutEvents;
use tutti_clap_test_plugin::{fault, kind, mode, op};
use tutti_units::Losses;

use crate::events::pushed;
use crate::fixture::{FRAMES, INSTRUMENT, Lib, activate, host, make, make_with};
use crate::process::rig;

fn results(lib: &Lib) -> Vec<i64> {
    lib.of_kind(kind::PUSH_RESULT)
        .iter()
        .map(|r| r.i[0])
        .collect()
}

#[test]
fn a_note_end_is_taken_whatever_its_time_and_stored_at_the_event_before_it() {
    let mut rig = rig(INSTRUMENT);
    rig.lib.set_mode(mode::PUSH_NOTE_ENDS);
    let mut out = OutEvents::with_capacity(EventCapacity::new(16, 256));
    pushed(&mut rig, FRAMES, &mut out);
    // The plugin pushed: a note end at 40 (first), a note on at 5, note ends at 2 and at 1000 (past the block),
    // a note on at 7 and a note on with a wildcard channel.
    assert_eq!(results(&rig.lib), [1, 1, 1, 1, 1, 0]);
    let stored: Vec<(usize, bool)> = out
        .iter()
        .map(|e| {
            (
                e.offset.get(),
                matches!(e.value.body, EventBody::NoteEnd(_)),
            )
        })
        .collect();
    assert_eq!(
        stored,
        [(0, true), (5, false), (5, true), (5, true), (7, false)],
        "a note end sits at the event before it, or 0; the list stays ordered"
    );
    assert_eq!(
        rig.processor.counts().events_lost,
        Losses::refused(1),
        "only the invalid note on is a loss"
    );
}

#[test]
fn a_note_end_in_a_flush_of_no_frames_is_taken_too() {
    let mut rig = rig(INSTRUMENT);
    rig.lib.set_mode(mode::PUSH_NOTE_ENDS);
    let mut out = OutEvents::with_capacity(EventCapacity::new(16, 256));
    // A block of 1 frame: the note on at 5 and 7 are refused (past it), the note ends are not.
    pushed(&mut rig, 1, &mut out);
    assert_eq!(results(&rig.lib), [1, 0, 1, 1, 0, 0]);
    assert_eq!(out.len(), 3);
    assert!(out.iter().all(|e| e.offset.get() == 0));
}

#[test]
fn audio_and_note_port_reads_are_available_on_an_active_plugin_for_a_names_rescan() {
    let lib = Lib::plain();
    let (mut plugin, _processor) = activate(make(&lib.entry(), INSTRUMENT));
    let ports = plugin.audio_ports().unwrap();
    assert_eq!(ports.ports(Direction::Output).len(), 1);
    assert_eq!(ports.port(0, Direction::Output).unwrap().name, "p");
    let notes = plugin.note_ports().unwrap();
    assert!(notes.ports(Direction::Input).len() >= 1);
    assert!(notes.port(0, Direction::Input).is_ok());
}

#[test]
fn the_surround_channel_map_is_readable_on_an_active_plugin() {
    let lib = Lib::plain();
    let (mut plugin, _processor) = activate(make(&lib.entry(), INSTRUMENT));
    let mut map = [0xAAu8; 4];
    let stored = plugin
        .surround()
        .unwrap()
        .channel_map(Direction::Output, 0, &mut map)
        .unwrap();
    assert_eq!((stored, &map[..2]), (2, &[0, 1][..]));
}

#[test]
fn a_timer_of_period_zero_is_refused_and_registers_nothing() {
    let lib = Lib::plain();
    let host = host().with_extensions(HostExtensions::TIMER_SUPPORT);
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    assert_eq!(lib.host_call(1, op::TIMER_REGISTER, 0), -2);
    assert!(plugin.timers().is_empty());
    assert!(
        lib.host_call(1, op::TIMER_REGISTER, 1) >= 0,
        "1 ms is a timer"
    );
    assert_eq!(plugin.timers().len(), 1);
}

#[test]
fn a_descriptor_with_a_blank_id_or_name_or_an_old_version_is_refused() {
    for (bit, expected, what) in [
        (
            fault::DESCRIPTOR_BLANK_NAME,
            ErrorKind::Malformed,
            "blank name",
        ),
        (fault::DESCRIPTOR_BLANK_ID, ErrorKind::Malformed, "blank id"),
        (
            fault::DESCRIPTOR_OLD_VERSION,
            ErrorKind::Incompatible,
            "clap_version 0.9.0",
        ),
    ] {
        let lib = Lib::plain();
        lib.set_fault(bit);
        let entry = lib.entry();
        let factory = entry.plugin_factory().unwrap();
        let mut descriptors = factory.descriptors();
        let error = descriptors.next().unwrap().expect_err(what);
        assert_eq!(error.kind(), expected, "{what}");
        assert_eq!(
            descriptors
                .next()
                .unwrap()
                .expect("the other descriptors are read")
                .id,
            tutti_clap_test_plugin::EFFECT_ID.to_str().unwrap()
        );
    }
}
