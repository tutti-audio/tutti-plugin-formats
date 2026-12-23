//! What the plugin answers about itself: latency, tail, render, note names, voices, remote controls, preset
//! loading and parameter indications.

use std::path::Path;

use tutti_clap::{
    AutomationState, ErrorKind, Id, PortIndex, PresetLocation, RenderMode, VoiceInfoFlags,
    rgb::RGBA8,
};
use tutti_clap_test_plugin::{ext, fault, kind};
use tutti_midi1::MidiChannel;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_param::ParamId;
use tutti_units::{Latency, Samples, Tail};

use crate::fixture::{INSTRUMENT, Lib, activate, make};
use crate::process::start_here;

fn plain() -> (Lib, tutti_clap::Plugin) {
    let lib = Lib::plain();
    let plugin = make(&lib.entry(), INSTRUMENT);
    (lib, plugin)
}

fn pack(bytes: &[u8]) -> i64 {
    let mut word = [0u8; 8];
    for (w, b) in word.iter_mut().zip(bytes) {
        *w = *b;
    }
    i64::from_le_bytes(word)
}

#[test]
fn latency_is_the_activated_plugins_frames() {
    let (lib, plugin) = plain();
    lib.set_latency_tail(128, 0);
    let (mut plugin, _processor) = activate(plugin);
    assert_eq!(plugin.latency().unwrap().get(), Latency::from(128));
    lib.set_latency_tail(u32::MAX, 0);
    assert_eq!(plugin.latency().unwrap().get(), Latency::MAX);
    lib.set_exts(ext::ALL & !ext::LATENCY, 0);
    assert!(plugin.latency().is_none());
}

#[test]
fn tail_maps_clap_frames_and_int32_max_is_unbounded() {
    let (lib, plugin) = plain();
    let (mut plugin, mut processor) = activate(plugin);
    let cases = [
        (0, Tail::None),
        (1, Tail::Finite(Samples::new(1))),
        (4800, Tail::Finite(Samples::new(4800))),
        (
            i32::MAX as u32 - 1,
            Tail::Finite(Samples::new(i32::MAX as usize - 1)),
        ),
        (i32::MAX as u32, Tail::Unbounded),
        (u32::MAX, Tail::Unbounded),
    ];
    for (raw, expected) in cases {
        lib.set_latency_tail(0, raw);
        assert_eq!(plugin.tail().unwrap().get(), expected, "main thread, {raw}");
        let mut audio = start_here(&mut plugin, &mut processor, &lib);
        assert_eq!(audio.tail().unwrap().get(), expected, "audio thread, {raw}");
    }
    lib.set_exts(ext::ALL & !ext::TAIL, 0);
    let mut without = make(&lib.entry(), INSTRUMENT);
    assert!(without.tail().is_none(), "no extension: no answer");
}

/// The plugin is asked for `params` and `tail` once, when it is made: its later answers change nothing, for the
/// plugin that had them and for the one that did not.
#[test]
fn params_and_tail_are_looked_up_once() {
    let (lib, mut with) = plain();
    lib.set_exts(ext::ALL & !ext::PARAMS & !ext::TAIL, 0);
    let mut without = make(&lib.entry(), INSTRUMENT);
    assert!(with.params().is_some());
    assert!(with.tail().is_some());
    let (mut with, mut processor) = activate(with);
    assert!(with.params().is_some());
    assert!(with.tail().is_some());
    {
        let mut audio = start_here(&mut with, &mut processor, &lib);
        assert!(audio.params().is_some());
        assert!(audio.tail().is_some());
    }
    lib.set_exts(ext::ALL, 0);
    assert!(without.params().is_none());
    assert!(without.tail().is_none());
}

#[test]
fn tail_is_also_read_from_an_inactive_plugin() {
    let (lib, mut plugin) = plain();
    lib.set_latency_tail(0, 96_000);
    assert_eq!(
        plugin.tail().unwrap().get(),
        Tail::Finite(Samples::new(96_000))
    );
}

#[test]
fn render_mode_is_set_and_its_refusal_is_an_error() {
    let (lib, mut plugin) = plain();
    assert!(!plugin.render().unwrap().has_hard_realtime_requirement());
    plugin.render().unwrap().set(RenderMode::Offline).unwrap();
    plugin.render().unwrap().set(RenderMode::Realtime).unwrap();
    let modes: Vec<_> = lib
        .of_kind(kind::RENDER_SET)
        .iter()
        .map(|r| r.i[0])
        .collect();
    assert_eq!(modes, [1, 0]);

    lib.set_fault(fault::RENDER_HARD_REALTIME | fault::RENDER_REFUSES);
    assert!(plugin.render().unwrap().has_hard_realtime_requirement());
    let error = plugin
        .render()
        .unwrap()
        .set(RenderMode::Offline)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(
        error.reason(),
        "set the render mode: the plugin could not apply the render mode"
    );
}

#[test]
fn note_names_use_none_for_every_and_refuse_a_value_out_of_range() {
    let (lib, mut plugin) = plain();
    let names = plugin.note_name().unwrap();
    assert_eq!(names.note_names().len(), 3);
    let mut walk = names.note_names();
    let kick = walk.next().unwrap().unwrap();
    assert_eq!(kick.name, "Kick");
    assert_eq!((kick.port, kick.channel), (None, None));
    assert_eq!(kick.key, NoteNumber::new(36));
    let snare = walk.next().unwrap().unwrap();
    assert_eq!(snare.port, PortIndex::new(0));
    assert_eq!(snare.key, NoteNumber::new(38));
    assert_eq!(snare.channel, MidiChannel::new(9));
    let all = walk.next().unwrap().unwrap();
    assert_eq!((all.port, all.key, all.channel), (None, None, None));
    assert!(walk.next().is_none());

    lib.set_fault(fault::NOTE_NAME_BAD_KEY);
    let names = plugin.note_name().unwrap();
    let walk: Vec<_> = names.note_names().collect();
    assert_eq!(walk.len(), 3, "the walk goes on past a bad name");
    assert_eq!(
        walk[1].as_ref().unwrap_err().kind(),
        ErrorKind::Malformed,
        "key 200 is no note number"
    );
    assert!(walk[0].is_ok());
}

#[test]
fn voice_info_breaking_its_range_is_refused() {
    let (lib, plugin) = plain();
    let (mut plugin, _processor) = activate(plugin);
    let info = plugin.voice_info().unwrap().get().unwrap();
    assert_eq!((info.voice_count, info.voice_capacity), (4, 8));
    assert_eq!(info.flags, VoiceInfoFlags::SUPPORTS_OVERLAPPING_NOTES);
    lib.set_fault(fault::VOICE_COUNT_ZERO);
    assert_eq!(plugin.voice_info().unwrap().get(), None, "1 <= voice_count");
    lib.set_fault(fault::VOICE_COUNT_ABOVE_CAPACITY);
    assert_eq!(
        plugin.voice_info().unwrap().get(),
        None,
        "voice_count <= voice_capacity"
    );
}

#[test]
fn a_remote_controls_page_maps_unused_controls_to_none() {
    let (lib, mut plugin) = plain();
    let pages = plugin.remote_controls().unwrap();
    assert_eq!(pages.pages().len(), 2);
    let mut walk = pages.pages();
    let page = walk.next().unwrap().unwrap();
    assert_eq!(page.section_name, "Main");
    assert_eq!(page.page_name, "Perf");
    assert_eq!(page.page_id, Id::new(1).unwrap());
    assert_eq!(
        page.param_ids,
        [
            Some(ParamId::new(7)),
            Some(ParamId::new(9)),
            None,
            Some(ParamId::new(11)),
            None,
            None,
            None,
            None
        ]
    );
    assert!(!page.is_for_preset);
    let preset = walk.next().unwrap().unwrap();
    assert!(preset.is_for_preset);
    assert_eq!(preset.param_ids.iter().flatten().count(), 1);
    assert!(walk.next().is_none());

    lib.set_fault(fault::REMOTE_BAD_PAGE_ID);
    let pages = plugin.remote_controls().unwrap();
    let walk: Vec<_> = pages.pages().collect();
    assert_eq!(walk.len(), 2);
    assert_eq!(
        walk[1].as_ref().unwrap_err().kind(),
        ErrorKind::Malformed,
        "a page's id is never CLAP_INVALID_ID"
    );
    assert!(walk[0].is_ok());
}

#[test]
fn remote_controls_preset_load_and_param_indication_work_through_their_compat_ids() {
    let (lib, mut plugin) = plain();
    lib.set_exts(
        ext::ALL,
        ext::REMOTE_CONTROLS | ext::PRESET_LOAD | ext::PARAM_INDICATION,
    );
    assert_eq!(plugin.remote_controls().unwrap().pages().len(), 2);
    assert_eq!(
        plugin
            .remote_controls()
            .unwrap()
            .pages()
            .next()
            .unwrap()
            .unwrap()
            .page_name,
        "Perf"
    );
    plugin
        .preset_load()
        .unwrap()
        .from_location(PresetLocation::File(Path::new("/a/b.fxp")), None)
        .unwrap();
    assert_eq!(lib.of_kind(kind::PRESET_LOAD)[0].i[2], pack(b"/a/b.fxp"));
    let indication = plugin.param_indication().unwrap();
    indication
        .set_automation(ParamId::new(9), AutomationState::Playing, None)
        .unwrap();
    indication
        .set_mapping(ParamId::new(9), true, None, None, None)
        .unwrap();
    let records = lib.records();
    assert_eq!(records[0].kind, kind::PARAM_AUTOMATION);
    assert_eq!(records[0].i[..2], [9, 2]);
    assert_eq!(records[1].kind, kind::PARAM_MAPPING);
    assert_eq!(records[1].i[..2], [9, 1]);
}

#[test]
fn a_param_indication_with_no_functions_is_refused_not_ignored() {
    let (lib, mut plugin) = plain();
    lib.set_fault(fault::PARAM_INDICATION_EMPTY);
    let indication = plugin.param_indication().unwrap();
    let error = indication
        .set_mapping(ParamId::new(7), true, None, None, None)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert_eq!(
        error.reason(),
        "set a parameter mapping: the plugin has no set_mapping"
    );
    let error = indication
        .set_automation(ParamId::new(7), AutomationState::None, None)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert_eq!(
        error.reason(),
        "set a parameter automation: the plugin has no set_automation"
    );
}

#[test]
fn a_preset_is_loaded_from_a_file_with_its_key_or_from_the_plugin_with_no_location() {
    let (lib, mut plugin) = plain();
    let presets = plugin.preset_load().unwrap();
    presets
        .from_location(PresetLocation::File(Path::new("/a/b.fxp")), Some("bank-7"))
        .unwrap();
    presets.from_location(PresetLocation::Plugin, None).unwrap();
    let records = lib.of_kind(kind::PRESET_LOAD);
    let file = &records[0];
    assert_eq!((file.i[0], file.i[1]), (0, 1), "kind file, a location");
    assert_eq!(file.i[2], pack(b"/a/b.fxp"));
    assert_eq!((file.i[3], file.i[4]), (1, pack(b"bank-7")));
    let inside = &records[1];
    assert_eq!(
        (inside.i[0], inside.i[1], inside.i[3]),
        (1, 0, 0),
        "kind plugin: a null location and no key"
    );
}

#[test]
fn a_preset_the_plugin_refuses_or_a_string_with_a_nul_is_an_error() {
    let (lib, mut plugin) = plain();
    lib.set_fault(fault::PRESET_REFUSES);
    let error = plugin
        .preset_load()
        .unwrap()
        .from_location(PresetLocation::Plugin, None)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    let _ = lib.records();
    for (location, key) in [
        (PresetLocation::File(Path::new("/a\0b")), None),
        (PresetLocation::Plugin, Some("k\0")),
    ] {
        let error = plugin
            .preset_load()
            .unwrap()
            .from_location(location, key)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
    }
    assert!(
        lib.of_kind(kind::PRESET_LOAD).is_empty(),
        "the plugin was not called with either"
    );
}

#[cfg(unix)]
#[test]
fn a_path_that_is_not_utf8_reaches_the_plugin_byte_for_byte_on_unix() {
    use std::os::unix::ffi::OsStrExt;
    let (lib, mut plugin) = plain();
    let path = Path::new(std::ffi::OsStr::from_bytes(b"/p/\xFF\xFE.x"));
    plugin
        .preset_load()
        .unwrap()
        .from_location(PresetLocation::File(path), None)
        .unwrap();
    assert_eq!(
        lib.of_kind(kind::PRESET_LOAD)[0].i[2],
        pack(b"/p/\xFF\xFE.x")
    );
}

#[test]
fn a_mapping_indication_carries_its_colour_label_and_description() {
    let (lib, mut plugin) = plain();
    let color = RGBA8 {
        r: 1,
        g: 2,
        b: 3,
        a: 255,
    };
    let indication = plugin.param_indication().unwrap();
    indication
        .set_mapping(
            ParamId::new(7),
            true,
            Some(color),
            Some("Knob 1"),
            Some("CC 74"),
        )
        .unwrap();
    indication
        .set_mapping(ParamId::new(9), false, None, None, None)
        .unwrap();
    let records = lib.of_kind(kind::PARAM_MAPPING);
    assert_eq!(
        records[0].i[..5],
        [7, 1, 0xFF01_0203, pack(b"Knob 1"), pack(b"CC 74")]
    );
    assert_eq!(
        records[1].i[..5],
        [9, 0, -1, -1, -1],
        "no colour, label or description is null"
    );

    let _ = lib.records();
    for (label, description) in [(Some("a\0"), None), (None, Some("b\0"))] {
        let error = indication
            .set_mapping(ParamId::new(7), true, None, label, description)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
    }
    assert!(
        lib.of_kind(kind::PARAM_MAPPING).is_empty(),
        "the plugin was not called"
    );
}

#[test]
fn an_automation_indication_carries_its_state_and_colour() {
    let (lib, mut plugin) = plain();
    let indication = plugin.param_indication().unwrap();
    let color = RGBA8 {
        r: 255,
        g: 0,
        b: 7,
        a: 128,
    };
    for (state, raw) in [
        (AutomationState::None, 0),
        (AutomationState::Present, 1),
        (AutomationState::Playing, 2),
        (AutomationState::Recording, 3),
        (AutomationState::Overriding, 4),
    ] {
        indication
            .set_automation(ParamId::new(11), state, Some(color))
            .unwrap();
        indication
            .set_automation(ParamId::new(11), state, None)
            .unwrap();
        let records = lib.of_kind(kind::PARAM_AUTOMATION);
        assert_eq!(records[0].i[..3], [11, raw, 0x80FF_0007]);
        assert_eq!(records[1].i[..3], [11, raw, -1]);
    }
}

#[test]
fn a_fixed_size_name_with_no_nul_is_read_to_the_end_of_its_field_and_no_further() {
    let (lib, mut plugin) = plain();
    lib.set_unterminated_names(true);
    // CLAP_NAME_SIZE (256) bytes of `a`; the module path is CLAP_PATH_SIZE (1024).
    let name = "a".repeat(256);
    let port = plugin
        .audio_ports()
        .unwrap()
        .port(0, tutti_clap::Direction::Output)
        .unwrap();
    assert_eq!(port.name, name);
    let infos: Vec<_> = plugin.params().unwrap().iter().collect();
    let first = infos[0].as_ref().unwrap();
    assert_eq!(first.name, name);
    assert_eq!(first.module, "a".repeat(1024));
    let note = plugin
        .note_name()
        .unwrap()
        .note_names()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(note.name, name);
    let page = plugin
        .remote_controls()
        .unwrap()
        .pages()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!((page.section_name, page.page_name), (name.clone(), name));
}
