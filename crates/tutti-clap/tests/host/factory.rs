//! `PluginFactory`: descriptors read out as owned text, and the ways `create_plugin` refuses.

use tutti_clap::ErrorKind;
use tutti_clap::plugin_features;

use crate::fixture::{EFFECT, INSTRUMENT, Lib, host};

#[test]
fn the_factory_lists_the_plugins_with_their_descriptors() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let factory = entry.plugin_factory().unwrap();
    assert_eq!(factory.plugin_count(), 3);
    let instrument = factory.plugin_descriptor(0).unwrap().unwrap();
    assert_eq!(instrument.id, INSTRUMENT);
    assert_eq!(instrument.vendor.as_deref(), Some("tutti"));
    assert_eq!(instrument.version.as_deref(), Some("1.0"));
    assert!(
        instrument
            .features
            .iter()
            .any(|f| f == plugin_features::INSTRUMENT)
    );
    assert!(
        instrument
            .features
            .iter()
            .any(|f| f == plugin_features::STEREO)
    );
    let effect = factory.plugin_descriptor(1).unwrap().unwrap();
    assert_eq!(effect.id, EFFECT);
    assert!(effect.url.is_some(), "the effect gives a url");
    assert!(
        effect
            .features
            .iter()
            .any(|f| f == plugin_features::AUDIO_EFFECT)
    );
}

#[test]
fn a_descriptor_past_the_count_is_none() {
    let lib = Lib::plain();
    let entry = lib.entry();
    assert_eq!(
        entry
            .plugin_factory()
            .unwrap()
            .plugin_descriptor(99)
            .unwrap(),
        None
    );
}

#[test]
fn a_descriptor_that_is_not_utf8_is_an_error_never_repaired() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let error = entry
        .plugin_factory()
        .unwrap()
        .plugin_descriptor(2)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
}

#[test]
fn an_unknown_plugin_id_is_refused() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let error = entry
        .plugin_factory()
        .unwrap()
        .create_plugin(&host(), "no.such.plugin", None)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
}

#[test]
fn an_id_with_a_nul_is_refused_before_the_factory_is_called() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let _ = lib.records();
    let error = entry
        .plugin_factory()
        .unwrap()
        .create_plugin(&host(), "tutti.test.instrument\0x", None)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(
        lib.records()
            .iter()
            .all(|r| r.kind != tutti_clap_test_plugin::kind::CREATE),
        "the plugin was not asked to create anything"
    );
}

#[test]
fn a_created_plugin_is_initialized_and_describes_itself() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let plugin = crate::fixture::make(&entry, EFFECT);
    assert_eq!(plugin.descriptor().id, EFFECT);
    let kinds: Vec<u32> = lib.records().iter().map(|r| r.kind).collect();
    use tutti_clap_test_plugin::kind;
    let create = kinds.iter().position(|k| *k == kind::CREATE).unwrap();
    let init = kinds.iter().position(|k| *k == kind::PLUGIN_INIT).unwrap();
    assert!(create < init, "init follows create: {kinds:?}");
}
