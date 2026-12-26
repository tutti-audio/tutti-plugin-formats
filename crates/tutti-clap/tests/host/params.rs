//! Parameters: the plugin's answers and the ranges they are held to, `flush` in both contexts, and cookies
//! across a rescan.

use tutti_clap::{
    Active, ErrorKind, Event, EventBody, EventCapacity, Host, HostExtensions, Midi, NoteAddress,
    OutEvents, ParamInfo, ParamInfoFlags, ParamValue, Plugin, PortIndex, RawEvent,
};
use tutti_clap_test_plugin::{PLUGIN_COOKIE, fault, ids_fault, kind, mode, op, slot};
use tutti_events::{Events, Timed};
use tutti_param::ParamId;
use tutti_units::{Losses, Samples};

use crate::events::{at, block, event};
use crate::fixture::{FRAMES, INSTRUMENT, Lib, activate, host, make, make_with};
use crate::process::start_here;

const PARAM_VALUE: i64 = 5;
const MIDI: i64 = 10;

fn gain() -> ParamId {
    ParamId::new(7)
}

fn value_event(value: f64) -> Event<'static> {
    event(EventBody::ParamValue(
        ParamValue::new(gain(), value).with_address(NoteAddress::default()),
    ))
}

#[test]
fn the_plugins_parameters_are_described_as_it_declared_them() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let params = plugin.params().expect("the plugin has parameters");
    assert_eq!(params.iter().len(), 3);
    let mut infos = params.iter();
    let first = infos.next().unwrap().unwrap();
    assert_eq!(
        (
            first.id,
            first.flags,
            first.name.as_str(),
            first.module.as_str(),
            (first.min_value, first.max_value, first.default_value)
        ),
        (
            gain(),
            ParamInfoFlags::IS_AUTOMATABLE | ParamInfoFlags::IS_MODULATABLE,
            "Gain",
            "Mix/Main",
            (0.0, 1.0, 0.5)
        )
    );
    assert!(first.cookie.is_some(), "the plugin gave a cookie");
    let mode = infos.next().unwrap().unwrap();
    assert_eq!(
        mode.flags,
        ParamInfoFlags::IS_STEPPED | ParamInfoFlags::IS_ENUM
    );
    assert_eq!(mode.cookie, None, "a null cookie is none");
    assert!(infos.next().unwrap().is_ok());
    assert!(infos.next().is_none(), "no parameter past the count");
    assert!(infos.next().is_none(), "fused");

    let by_id = params.info(gain()).expect("Gain has the id");
    assert_eq!((by_id.id, by_id.name.as_str()), (gain(), "Gain"));
    let unknown = params.info(ParamId::new(u32::MAX - 1)).unwrap_err();
    assert_eq!(unknown.kind(), ErrorKind::NotFound);
}

/// params.h: a stepped value is an integer, converted by truncating; `/` separates the module's tree.
#[test]
fn a_parameters_steps_and_module_path_are_the_headers() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let params = plugin.params().unwrap();
    let infos: Vec<_> = params.iter().map(Result::unwrap).collect();
    let (gain, mode, hidden) = (&infos[0], &infos[1], &infos[2]);
    assert_eq!(gain.step_count(), None, "Gain is not stepped");
    assert_eq!(mode.step_count(), Some(3), "0 to 3");
    assert!(mode.has_integer_bounds());
    assert_eq!(gain.module_path().collect::<Vec<_>>(), ["Mix", "Main"]);
    assert_eq!(mode.module_path().collect::<Vec<_>>(), ["Mix"]);
    assert_eq!(hidden.module_path().count(), 0);
}

#[test]
fn a_stepped_range_counts_the_integers_its_values_truncate_to() {
    let stepped = |min, max| {
        ParamInfo::new(gain(), "Mode", min, max, min).with_flags(ParamInfoFlags::IS_STEPPED)
    };
    // (min, max, steps, integer ends): trunc is toward zero, so -0.5..0.5 is the one value 0.
    for (min, max, steps, whole) in [
        (1.0, 4.0, 3, true),
        (2.0, 2.0, 0, true),
        (-2.0, 1.0, 3, true),
        (0.0, 3.5, 3, false),
        (0.5, 3.5, 3, false),
        (-0.5, 0.5, 0, false),
        (-1.5, 0.0, 1, false),
        (0.0, 5e9, 5_000_000_000, true),
        (0.0, 1e30, u64::MAX, true),
    ] {
        let info = stepped(min, max);
        assert_eq!(info.step_count(), Some(steps), "{min}..{max}");
        assert_eq!(info.has_integer_bounds(), whole, "{min}..{max}");
    }
}

#[test]
fn an_empty_name_in_a_module_path_names_no_group() {
    let info = ParamInfo::new(gain(), "Gain", 0.0, 1.0, 0.0).with_module("/a//b/");
    assert_eq!(info.module_path().collect::<Vec<_>>(), ["a", "b"]);
    assert_eq!(info.module_path().next_back(), Some("b"));
}

/// params.h: the id is the parameter's stable identifier.
#[test]
fn a_parameter_with_an_earlier_id_is_malformed_and_the_walk_goes_on() {
    let lib = Lib::plain();
    lib.set_ids_fault(ids_fault::DUPLICATE_PARAM);
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let params = plugin.params().unwrap();
    // Twice: each walk starts with no ids seen.
    for _ in 0..2 {
        let mut infos = params.iter();
        assert_eq!(infos.next().unwrap().unwrap().id, gain());
        assert!(infos.next().unwrap().is_ok());
        let mut rest = infos.clone();
        for walk in [&mut infos, &mut rest] {
            assert_eq!(
                walk.next().unwrap().unwrap_err().kind(),
                ErrorKind::Malformed
            );
            assert!(walk.next().is_none());
        }
    }
}

#[test]
fn a_parameters_value_is_read_by_id() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let params = plugin.params().unwrap();
    assert_eq!(params.value(gain()).unwrap(), 0.25);
    assert_eq!(params.value(ParamId::new(9)).unwrap(), 2.0);
    assert_eq!(
        params.value(ParamId::new(99)).unwrap_err().kind(),
        ErrorKind::Refused
    );
}

#[test]
fn value_text_is_read_from_the_plugin_and_read_back() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let params = plugin.params().unwrap();
    assert_eq!(params.value_to_text(gain(), 1.5).unwrap(), "1.50 dB");
    assert_eq!(
        params.value_to_text(gain(), 1e300).unwrap_err().kind(),
        ErrorKind::Refused,
        "a text of more than 300 digits does not fit a name field: the plugin refuses"
    );
    assert_eq!(
        params
            .value_to_text(ParamId::new(9), 1.0)
            .unwrap_err()
            .kind(),
        ErrorKind::Refused
    );

    assert_eq!(params.text_to_value(gain(), "-3.5 dB").unwrap(), -3.5);
    assert_eq!(
        params.text_to_value(gain(), "loud").unwrap_err().kind(),
        ErrorKind::Refused
    );
    assert_eq!(
        params
            .text_to_value(ParamId::new(9), "1")
            .unwrap_err()
            .kind(),
        ErrorKind::Refused
    );
    assert_eq!(
        params.text_to_value(gain(), "1\x002").unwrap_err().kind(),
        ErrorKind::InvalidInput,
        "a NUL cannot be CLAP's text: refused, not no answer"
    );
}

#[test]
fn info_that_breaks_a_range_the_header_states_is_refused() {
    for (bits, index) in [
        (fault::PARAM_BAD_DEFAULT, 1),
        (fault::PARAM_INFINITE_MAX, 2),
        (fault::PARAM_BAD_NAME, 2),
    ] {
        let lib = Lib::plain();
        let mut plugin = make(&lib.entry(), INSTRUMENT);
        let params = plugin.params().unwrap();
        assert!(
            params.iter().all(|info| info.is_ok()),
            "sane before the fault"
        );
        lib.set_fault(bits);
        let infos: Vec<_> = params.iter().collect();
        assert_eq!(infos.len(), 3, "the walk goes on past a bad parameter");
        for (i, info) in infos.iter().enumerate() {
            if i == index {
                let error = info.as_ref().unwrap_err();
                assert_eq!(error.kind(), ErrorKind::Malformed, "fault {bits}");
            } else {
                assert!(info.is_ok(), "the other parameters are fine");
            }
        }
    }
}

fn param_items() -> Vec<Timed<Event<'static>>> {
    vec![at(0, value_event(0.75)), at(3, value_event(0.5))]
}

#[test]
fn flush_on_an_inactive_plugin_delivers_exactly_its_events_and_collects_its_output() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    lib.set_mode(mode::PUSH_OUT);
    let _ = lib.records();
    let items = param_items();
    let mut out = OutEvents::with_capacity(EventCapacity::new(16, 64));
    plugin
        .params()
        .unwrap()
        .flush(Events::new(&items, Samples::new(8)).unwrap(), &mut out)
        .unwrap();
    let records = lib.records();
    let flushes: Vec<_> = records.iter().filter(|r| r.kind == kind::FLUSH).collect();
    assert_eq!(flushes.len(), 1);
    assert_eq!((flushes[0].i[0], flushes[0].i[1]), (2, 1));
    let seen: Vec<_> = records.iter().filter(|r| r.kind == kind::EVENT).collect();
    assert_eq!(seen.len(), 2);
    assert_eq!(
        (
            seen[0].i[0],
            seen[0].i[1],
            seen[0].i[slot::ID],
            seen[0].f[0]
        ),
        (PARAM_VALUE, 0, 7, 0.75)
    );
    assert_eq!((seen[1].i[1], seen[1].f[0]), (3, 0.5));
    // The plugin's five events, each inside the 8-frame block, in order.
    let times: Vec<_> = out.iter().map(|e| e.offset.get()).collect();
    assert_eq!(times, [1, 2, 3, 4, 5]);
    assert!(matches!(
        out.iter().next().unwrap().value.body,
        EventBody::ParamValue(_)
    ));
    assert_eq!(plugin.counts().flush_events_lost, Losses::ZERO);
}

#[test]
fn flush_sets_the_output_block_from_the_input_and_counts_what_falls_outside() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    lib.set_mode(mode::PUSH_OUT);
    let mut out = OutEvents::with_capacity(EventCapacity::new(16, 64));
    plugin
        .params()
        .unwrap()
        .flush(Events::new(&[], Samples::new(4)).unwrap(), &mut out)
        .unwrap();
    let times: Vec<_> = out.iter().map(|e| e.offset.get()).collect();
    assert_eq!(
        times,
        [1, 2, 3],
        "the events at 4 and 5 are at or past the block"
    );
    assert_eq!(plugin.counts().flush_events_lost, Losses::refused(2));
}

#[test]
fn a_flush_without_input_takes_what_the_plugin_writes_at_time_0() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    lib.set_mode(mode::PUSH_IN_FLUSH);
    let mut out = OutEvents::with_capacity(EventCapacity::new(16, 64));
    plugin
        .params()
        .unwrap()
        .flush(Events::default(), &mut out)
        .unwrap();
    let times: Vec<_> = out.iter().map(|e| e.offset.get()).collect();
    assert_eq!(times, [0]);
    assert_eq!(plugin.counts().flush_events_lost, Losses::ZERO);
}

#[test]
fn flush_refuses_input_beyond_the_hosts_flush_capacity_before_calling_the_plugin() {
    let lib = Lib::plain();
    let host: Host = host().with_flush_capacity(EventCapacity::new(2, 0));
    let mut plugin = make_with(&lib, &host, INSTRUMENT, None);
    let _ = lib.records();
    let mut out = OutEvents::with_capacity(EventCapacity::new(4, 0));
    let items = [
        at(0, value_event(0.1)),
        at(1, value_event(0.2)),
        at(2, value_event(0.3)),
    ];
    let too_many = plugin
        .params()
        .unwrap()
        .flush(Events::new(&items, Samples::new(8)).unwrap(), &mut out)
        .unwrap_err();
    assert_eq!(too_many.kind(), ErrorKind::InvalidInput);
    // Two fit.
    plugin
        .params()
        .unwrap()
        .flush(Events::new(&items[..2], Samples::new(8)).unwrap(), &mut out)
        .unwrap();
    // A raw payload needs raw bytes, which this host reserved none of.
    let raw = [at(
        0,
        event(EventBody::Raw(RawEvent::new(7, 99, &[1, 2, 3, 4]).unwrap())),
    )];
    let no_bytes = plugin
        .params()
        .unwrap()
        .flush(Events::new(&raw, Samples::new(8)).unwrap(), &mut out)
        .unwrap_err();
    assert_eq!(no_bytes.kind(), ErrorKind::InvalidInput);
    assert_eq!(
        lib.of_kind(kind::FLUSH).len(),
        1,
        "only the two-event flush reached the plugin"
    );
}

#[test]
fn the_default_flush_capacity_is_64_events_and_no_raw_bytes() {
    let capacity = tutti_clap::DEFAULT_FLUSH_CAPACITY;
    assert_eq!((capacity.count, capacity.raw_bytes), (64, 0));
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let items: Vec<_> = (0..64).map(|k| at(k, value_event(0.0))).collect();
    let mut out = OutEvents::with_capacity(EventCapacity::new(4, 0));
    plugin
        .params()
        .unwrap()
        .flush(Events::new(&items, Samples::new(64)).unwrap(), &mut out)
        .unwrap();
    let midi = |k| {
        at(
            k,
            event(EventBody::Midi(Midi::new(
                PortIndex::new(0).unwrap(),
                [0x90, 60, 100],
            ))),
        )
    };
    let items: Vec<_> = (0..65).map(midi).collect();
    let error = plugin
        .params()
        .unwrap()
        .flush(Events::new(&items, Samples::new(65)).unwrap(), &mut out)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
}

#[test]
fn flush_on_the_audio_thread_uses_the_activations_scratch_and_the_processors_count() {
    let lib = Lib::plain();
    let (mut plugin, mut processor) = activate(make(&lib.entry(), INSTRUMENT));
    lib.set_mode(mode::PUSH_OUT);
    let _ = lib.records();
    let items = [at(
        0,
        event(EventBody::Midi(Midi::new(
            PortIndex::new(0).unwrap(),
            [0x90, 61, 90],
        ))),
    )];
    let mut out = OutEvents::with_capacity(EventCapacity::new(16, 64));
    {
        let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
        audio
            .params()
            .unwrap()
            .flush(Events::new(&items, Samples::new(4)).unwrap(), &mut out)
            .unwrap();
    }
    let seen = lib.of_kind(kind::EVENT);
    assert_eq!((seen[0].i[0], seen[0].i[1]), (MIDI, 0));
    assert_eq!(out.len(), 3);
    assert_eq!(processor.counts().events_lost, Losses::refused(2));
    drop(plugin);
}

#[test]
fn a_cookie_from_before_a_rescan_of_everything_arrives_as_null() {
    let lib = Lib::plain();
    let host = host().with_extensions(HostExtensions::PARAMS);
    let mut plugin = make_with(&lib, &host, INSTRUMENT, None);
    let issued = plugin
        .params()
        .unwrap()
        .iter()
        .next()
        .unwrap()
        .unwrap()
        .cookie
        .unwrap();
    let (mut plugin, mut processor) = activate(plugin);
    let echo = |cookie| {
        event(EventBody::ParamValue(
            ParamValue::new(gain(), 0.25)
                .with_cookie(Some(cookie))
                .with_address(NoteAddress::default()),
        ))
    };
    let send = |plugin: &mut Plugin<Active>, processor: &mut tutti_clap::Processor, cookie| {
        let mut audio = start_here(plugin, processor, &lib);
        block(&mut audio, FRAMES, &[at(0, echo(cookie))], None).unwrap();
        lib.of_kind(kind::EVENT)[0].i[slot::EXTRA]
    };
    assert_eq!(
        send(&mut plugin, &mut processor, issued),
        PLUGIN_COOKIE as i64,
        "as issued"
    );
    // VALUES, TEXT and INFO leave cookies valid.
    lib.host_call(1, op::PARAMS_RESCAN, 0b111);
    assert_eq!(
        send(&mut plugin, &mut processor, issued),
        PLUGIN_COOKIE as i64
    );
    // ALL ends the epoch the cookie was issued in.
    lib.host_call(1, op::PARAMS_RESCAN, 0b1000);
    assert_eq!(
        send(&mut plugin, &mut processor, issued),
        0,
        "invalidated by rescan(ALL)"
    );
    // A cookie issued after it is good again.
    let fresh = plugin
        .params()
        .unwrap()
        .iter()
        .next()
        .unwrap()
        .unwrap()
        .cookie
        .unwrap();
    assert_ne!(fresh, issued);
    assert_eq!(
        send(&mut plugin, &mut processor, fresh),
        PLUGIN_COOKIE as i64
    );
}

#[test]
fn a_stale_cookie_into_an_inactive_flush_arrives_null() {
    let lib = Lib::plain();
    let mut plugin = make_with(
        &lib,
        &host().with_extensions(HostExtensions::PARAMS),
        INSTRUMENT,
        None,
    );
    let issued = plugin
        .params()
        .unwrap()
        .iter()
        .next()
        .unwrap()
        .unwrap()
        .cookie
        .unwrap();
    let mut out = OutEvents::with_capacity(EventCapacity::new(16, 64));
    let mut flush = |plugin: &mut tutti_clap::Plugin<tutti_clap::Inactive>| {
        let items = [at(
            0,
            event(EventBody::ParamValue(
                ParamValue::new(gain(), 0.25)
                    .with_cookie(Some(issued))
                    .with_address(NoteAddress::default()),
            )),
        )];
        let _ = lib.records();
        plugin
            .params()
            .unwrap()
            .flush(Events::new(&items, Samples::new(8)).unwrap(), &mut out)
            .unwrap();
        lib.of_kind(kind::EVENT)[0].i[slot::EXTRA]
    };
    assert_eq!(flush(&mut plugin), PLUGIN_COOKIE as i64, "as issued");
    lib.host_call(1, op::PARAMS_RESCAN, 0b1000);
    assert_eq!(flush(&mut plugin), 0, "stale after rescan(ALL)");
}
