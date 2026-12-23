//! `PluginFactory`: descriptors read out as owned text, and the ways `create_plugin` refuses.

use tutti_clap::{ErrorKind, plugin_feature};

use crate::fixture::{EFFECT, INSTRUMENT, Lib, host};

#[test]
fn the_factory_lists_the_plugins_with_their_descriptors() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let factory = entry.plugin_factory().unwrap();
    let mut descriptors = factory.descriptors();
    assert_eq!(descriptors.len(), 3);
    let instrument = descriptors.next().unwrap().unwrap();
    assert_eq!(instrument.id, INSTRUMENT);
    assert_eq!(instrument.vendor.as_deref(), Some("tutti"));
    assert_eq!(instrument.version.as_deref(), Some("1.0"));
    assert!(
        instrument
            .features
            .iter()
            .any(|f| f == plugin_feature::INSTRUMENT)
    );
    assert!(
        instrument
            .features
            .iter()
            .any(|f| f == plugin_feature::STEREO)
    );
    assert!(instrument.has_feature(&instrument.features[0]));
    assert!(!instrument.has_feature(&instrument.features[0].to_uppercase()));
    assert!(!instrument.has_feature(tutti_clap::plugin_feature::AUDIO_EFFECT));
    let effect = descriptors.next().unwrap().unwrap();
    assert_eq!(descriptors.len(), 1);
    assert_eq!(effect.id, EFFECT);
    assert!(effect.url.is_some(), "the effect gives a url");
    assert!(
        effect
            .features
            .iter()
            .any(|f| f == plugin_feature::AUDIO_EFFECT)
    );
}

#[test]
fn the_descriptors_end_at_the_count_and_stay_ended() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let factory = entry.plugin_factory().unwrap();
    let mut descriptors = factory.descriptors();
    assert_eq!(descriptors.by_ref().count(), 3);
    assert!(descriptors.next().is_none());
    assert!(descriptors.next().is_none(), "fused");
    assert_eq!(factory.descriptors().clone().len(), 3);
}

#[test]
fn a_descriptor_that_is_not_utf8_is_an_error_never_repaired() {
    let lib = Lib::named("bad-name");
    let entry = lib.entry();
    let factory = entry.plugin_factory().unwrap();
    let mut descriptors = factory.descriptors().skip(2);
    let error = descriptors.next().unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert!(descriptors.next().is_none());
}

#[test]
fn only_the_descriptor_the_path_breaks_is_an_error() {
    let lib = Lib::named("bad-name");
    let entry = lib.entry();
    let factory = entry.plugin_factory().unwrap();
    let results: Vec<bool> = factory.descriptors().map(|d| d.is_ok()).collect();
    assert_eq!(results, [true, true, false]);
}

#[test]
fn every_descriptor_is_valid_unless_the_path_asks_otherwise() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let factory = entry.plugin_factory().unwrap();
    assert!(factory.descriptors().all(|d| d.is_ok()));
}

#[test]
fn an_unlisted_plugin_id_is_not_found() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let error = entry
        .plugin_factory()
        .unwrap()
        .create_plugin(&host(), "no.such.plugin")
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
}

/// `create_plugin` answers null for an unknown id and for a plugin it could not make (plugin-factory.h):
/// the factory's own list tells them apart.
#[test]
fn a_listed_plugin_the_factory_does_not_make_is_refused() {
    let lib = Lib::plain();
    lib.set_ids_fault(tutti_clap_test_plugin::ids_fault::CREATE_NULL);
    let entry = lib.entry();
    let factory = entry.plugin_factory().unwrap();
    let error = factory.create_plugin(&host(), INSTRUMENT).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    let error = factory
        .create_plugin(&host(), "no.such.plugin")
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
}

#[test]
fn an_id_with_a_nul_is_refused_before_the_factory_is_called() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let _ = lib.records();
    let error = entry
        .plugin_factory()
        .unwrap()
        .create_plugin(&host(), "tutti.test.instrument\0x")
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

#[test]
fn a_plugin_gives_the_entry_of_its_library() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let path = entry.path().to_owned();
    let plugin = crate::fixture::make(&entry, EFFECT);
    drop(entry);
    assert_eq!(plugin.entry().path(), path);
    let again = crate::fixture::make(plugin.entry(), EFFECT);
    assert_eq!(again.descriptor().id, EFFECT);
}
