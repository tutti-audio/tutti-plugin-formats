//! The draft factories: plugin invalidation and plugin state conversion.

use std::io::{Read, Write};
use std::path::PathBuf;

use tutti_clap::ErrorKind;
use tutti_clap::universal_plugin_id::UniversalPluginId;
use tutti_clap::version::Version;
use tutti_clap_test_plugin::drafts::fault;
use tutti_units::ParamId;

use crate::fixture::Lib;

/// The test plugin's invalidation directories, absolute on the target OS.
#[cfg(not(windows))]
const SOURCE_DIRS: [&str; 2] = ["/usr/lib/clap", "/opt/plugins"];
#[cfg(windows)]
const SOURCE_DIRS: [&str; 2] = [r"C:\Program Files\Common Files\CLAP", r"D:\plugins"];

#[test]
fn the_invalidation_sources_are_one_iterator_that_knows_its_length() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let factory = entry.plugin_invalidation_factory().unwrap();
    let sources = factory.sources();
    assert_eq!(sources.len(), 2);
    let all: Vec<_> = sources.collect::<Result<_, _>>().unwrap();
    assert_eq!(all[0].directory, PathBuf::from(SOURCE_DIRS[0]));
    assert_eq!(
        (all[0].filename_glob.as_str(), all[0].recursive_scan),
        ("*.clap", true)
    );
    assert_eq!(all[1].directory, PathBuf::from(SOURCE_DIRS[1]));
    assert_eq!(
        (all[1].filename_glob.as_str(), all[1].recursive_scan),
        ("x?.so", false)
    );
}

#[test]
fn a_source_the_factory_counted_but_did_not_give_is_an_error_not_the_end() {
    let lib = Lib::plain();
    lib.set_draft_fault(fault::SOURCE_NULL_SECOND);
    let entry = lib.entry();
    let factory = entry.plugin_invalidation_factory().unwrap();
    let mut sources = factory.sources();
    assert!(sources.next().unwrap().is_ok());
    assert_eq!(sources.len(), 1);
    assert_eq!(
        sources.next().unwrap().unwrap_err().kind(),
        ErrorKind::Malformed
    );
    assert!(sources.next().is_none());
    assert!(sources.next().is_none(), "fused");
}

#[test]
fn a_source_whose_directory_is_not_absolute_is_refused() {
    let lib = Lib::plain();
    lib.set_draft_fault(fault::SOURCE_RELATIVE_SECOND);
    let entry = lib.entry();
    let factory = entry.plugin_invalidation_factory().unwrap();
    let mut sources = factory.sources();
    assert!(sources.next().unwrap().is_ok());
    assert_eq!(
        sources.next().unwrap().unwrap_err().kind(),
        ErrorKind::Malformed,
        "plugin-invalidation.h: the directory must be absolute"
    );
}

#[test]
fn a_refresh_answers_what_the_factory_answered() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let factory = entry.plugin_invalidation_factory().unwrap();
    lib.set_draft_arg(0, 1);
    assert!(factory.refresh());
    lib.set_draft_arg(0, 0);
    assert!(!factory.refresh(), "the plugin needs to be reloaded");
}

#[test]
fn the_converters_descriptor_is_read_whole() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let factory = entry.plugin_state_converter_factory().unwrap();
    let descriptors: Vec<_> = factory.descriptors().collect::<Result<_, _>>().unwrap();
    assert_eq!(descriptors.len(), 1);
    let d = &descriptors[0];
    assert_eq!(d.id, "conv");
    assert_eq!(
        (d.name.as_str(), d.vendor.as_deref()),
        ("Converter", Some("Acme"))
    );
    assert_eq!(
        (d.version.as_deref(), d.description.as_deref()),
        (None, None)
    );
    assert_eq!(
        d.src_plugin_id,
        UniversalPluginId {
            abi: "clap".into(),
            id: "a.b".into()
        }
    );
    assert_eq!(
        d.dst_plugin_id,
        UniversalPluginId {
            abi: "vst3".into(),
            id: "C0FFEE".into()
        }
    );
    assert!(
        d.clap_version
            >= Version {
                major: 1,
                minor: 2,
                revision: 0
            }
    );
}

#[test]
fn a_converter_reverses_the_state_and_a_refusal_carries_the_converters_text() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let factory = entry.plugin_state_converter_factory().unwrap();
    assert!(factory.create("nope").is_err());
    let converter = factory.create("conv").unwrap();
    let mut out = Vec::new();
    converter.convert_state(&mut &b"abc"[..], &mut out).unwrap();
    assert_eq!(out, b"cba");
    let mut out = Vec::new();
    // More than one read's worth, to cross the converter's own buffer.
    let long: Vec<u8> = (0..100).collect();
    converter.convert_state(&mut &long[..], &mut out).unwrap();
    assert_eq!(out, long.iter().rev().copied().collect::<Vec<_>>());
    let refused = converter
        .convert_state(&mut &b""[..], &mut Vec::new())
        .unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::Refused);
    assert_eq!(
        refused.reason(),
        "convert the state: the converter refused the state, saying \"empty\""
    );
    assert_eq!(
        converter.convert_normalized_value(ParamId::new(1), 0.8),
        Some((ParamId::new(2), 0.4))
    );
    assert_eq!(
        converter.convert_normalized_value(ParamId::new(9), 0.8),
        None
    );
    assert_eq!(
        converter.convert_plain_value(ParamId::new(1), 0.8),
        None,
        "the converter has no plain call"
    );
}

struct Failing;

impl Read for Failing {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("source down"))
    }
}

struct Full;

impl Write for Full {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("disk full"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_failing_stream_comes_before_the_converters_answer_and_is_the_errors_cause() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let factory = entry.plugin_state_converter_factory().unwrap();
    let converter = factory.create("conv").unwrap();
    let read = converter
        .convert_state(&mut Failing, &mut Vec::new())
        .unwrap_err();
    assert_eq!(read.kind(), ErrorKind::Io);
    assert!(std::error::Error::source(&read).is_some_and(|s| s.to_string() == "source down"));
    let write = converter
        .convert_state(&mut &b"abc"[..], &mut Full)
        .unwrap_err();
    assert_eq!(write.kind(), ErrorKind::Io, "{write:?}");
}
