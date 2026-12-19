//! What the public values print as: the names CLAP uses, so a host's log lines read the same everywhere.

use tutti_clap::events::{NoteId, PortIndex};
use tutti_clap::ext::audio_ports::{Direction, PortType};
use tutti_clap::ext::gui::WindowApi;
use tutti_clap::ext::note_ports::NoteDialect;
use tutti_clap::ext::render::RenderMode;
use tutti_clap::ext::surround::SurroundChannel;
use tutti_clap::id::Id;
use tutti_clap::process::ProcessStatus;
use tutti_clap::timestamp::Timestamp;

use crate::fixture::Lib;

#[test]
fn ids_print_their_number() {
    assert_eq!(Id::new(7).unwrap().to_string(), "7");
    assert_eq!(NoteId::new(12).unwrap().to_string(), "12");
    assert_eq!(PortIndex::new(3).unwrap().to_string(), "3");
}

#[test]
fn an_instance_id_prints_its_number_and_two_plugins_differ() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let a = crate::fixture::make(&entry, crate::fixture::INSTRUMENT);
    let b = crate::fixture::make(&entry, crate::fixture::INSTRUMENT);
    assert_eq!(a.id().to_string(), a.id().get().to_string());
    assert_ne!(a.id().to_string(), b.id().to_string());
}

#[test]
fn a_timestamp_prints_seconds_or_unknown() {
    assert_eq!(Timestamp::new(86_400).to_string(), "86400");
    assert_eq!(Timestamp::UNKNOWN.to_string(), "unknown");
}

#[test]
fn the_closed_enums_print_clap_names() {
    assert_eq!(Direction::Input.to_string(), "input");
    assert_eq!(Direction::Output.to_string(), "output");
    assert_eq!(
        ProcessStatus::ContinueIfNotQuiet.to_string(),
        "continue if not quiet"
    );
    assert_eq!(RenderMode::Offline.to_string(), "offline");
    assert_eq!(NoteDialect::MidiMpe.to_string(), "midi mpe");
    assert_eq!(SurroundChannel::LFE.to_string(), "LFE");
}

#[test]
fn a_descriptor_prints_name_id_and_version() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let descriptor = entry
        .plugin_factory()
        .unwrap()
        .descriptors()
        .next()
        .unwrap()
        .unwrap();
    let text = descriptor.to_string();
    assert!(
        text.starts_with(&format!("{} ({})", descriptor.name, descriptor.id)),
        "{text}"
    );
}

#[test]
fn a_name_is_one_value_whichever_way_it_is_spelled() {
    for (name, known) in [
        ("win32", WindowApi::Win32),
        ("cocoa", WindowApi::Cocoa),
        ("uikit", WindowApi::UiKit),
        ("x11", WindowApi::X11),
        ("wayland", WindowApi::Wayland),
        ("webview", WindowApi::Webview),
    ] {
        assert_eq!(WindowApi::from(name), known);
        assert_eq!(known.to_string(), name);
        assert_eq!(known.as_ref(), name);
    }
    assert_eq!(WindowApi::from("vendor").to_string(), "vendor");
    for (name, known) in [
        ("mono", PortType::Mono),
        ("stereo", PortType::Stereo),
        ("surround", PortType::Surround),
        ("ambisonic", PortType::Ambisonic),
    ] {
        assert_eq!(PortType::from(name), known);
        assert_eq!(known.to_string(), name);
        assert_eq!(known.as_ref(), name);
    }
    assert_eq!(PortType::from("vendor.quad").to_string(), "vendor.quad");
}

#[test]
fn an_extension_views_debug_names_the_plugin_it_belongs_to() {
    let lib = Lib::plain();
    let mut plugin = crate::fixture::make(&lib.entry(), crate::fixture::INSTRUMENT);
    let text = format!("{:?}", plugin.params().unwrap());
    assert!(text.contains("plugin: 0x"), "{text}");
    let text = format!("{:?}", plugin.audio_ports().unwrap());
    assert!(text.contains("plugin: 0x"), "{text}");
}
