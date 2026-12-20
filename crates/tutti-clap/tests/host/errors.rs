//! The error types' shapes: what `Display` says, what `source` returns, what a wrapper hands back, and the
//! CLAP version an incompatible error carries.

use std::error::Error as StdError;

use tutti_buffers::MaxBlock;
use tutti_clap::version::Version;
use tutti_clap::{Error, ErrorKind, IncompatibleVersion};
use tutti_units::{SampleRate, Samples};

use crate::fixture::{Holder, INSTRUMENT, Lib, activate, capacity, make};
use tutti_clap_test_plugin::fault;

fn refused_activation() -> tutti_clap::Failed<tutti_clap::plugin::Inactive> {
    let lib = Lib::plain();
    let entry = lib.entry();
    let plugin = make(&entry, INSTRUMENT);
    lib.set_fail_activate(true);
    plugin
        .activate(
            SampleRate::new(48_000.0).unwrap(),
            Samples::new(1),
            MaxBlock::new(Samples::new(64)).unwrap(),
            capacity(),
        )
        .unwrap_err()
}

#[test]
fn a_wrapper_says_what_failed_and_its_source_is_the_cause_never_both_in_one() {
    let failed = refused_activation();
    assert_eq!(failed.to_string(), "the plugin was not activated");
    let cause = failed.source().expect("the cause");
    assert_eq!(cause.to_string(), failed.error().to_string());
    assert_ne!(failed.to_string(), cause.to_string());
    assert!(
        cause.source().is_none(),
        "the refusal has no cause of its own"
    );
}

#[test]
fn into_parts_keeps_a_send_sync_error() {
    fn is_send_sync<T: Send + Sync + 'static>(_: &T) {}
    let (_plugin, error) = refused_activation().into_parts();
    is_send_sync(&error);
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert!(error.reason().starts_with("activate: "), "{}", error);
    let boxed: Box<dyn StdError + Send + Sync> = error.into();
    assert!(boxed.to_string().starts_with("activate: "));
}

#[test]
fn into_parts_gives_the_plugin_back_with_the_cause() {
    let (plugin, error) = refused_activation().into_parts();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(
        plugin.descriptor().id,
        tutti_clap_test_plugin::INSTRUMENT_ID.to_str().unwrap()
    );
}

#[test]
fn a_refused_close_names_busy_and_hands_the_plugin_back() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (plugin, processor) = activate(make(&entry, INSTRUMENT));
    let holder = Holder::hold(processor);
    let closed = plugin.close().unwrap_err();
    assert_eq!(closed.to_string(), "the plugin was not closed");
    let cause = closed.source().expect("the cause");
    assert!(cause.to_string().starts_with("close the plugin: "));
    assert_eq!(closed.error().kind(), ErrorKind::Busy);
    let _processor = holder.release();
    let (plugin, error) = closed.into_parts();
    assert!(
        error.reason().starts_with("close the plugin: "),
        "{}",
        error
    );
    plugin.close().unwrap();
}

#[test]
fn display_is_the_reason() {
    let (_plugin, error) = refused_activation().into_parts();
    assert!(!error.reason().is_empty());
    assert_eq!(error.to_string(), error.reason());
}

#[test]
fn an_incompatible_descriptor_carries_the_plugins_clap_version() {
    let lib = Lib::plain();
    lib.set_fault(fault::DESCRIPTOR_OLD_VERSION);
    let entry = lib.entry();
    let error = entry
        .plugin_factory()
        .unwrap()
        .descriptors()
        .next()
        .unwrap()
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Incompatible);
    let old = Version {
        major: 0,
        minor: 9,
        revision: 0,
    };
    assert_eq!(error.plugin_version(), Some(old));
    let source = error.source().expect("the version is the source");
    assert_eq!(
        source.downcast_ref::<IncompatibleVersion>(),
        Some(&IncompatibleVersion::new(old))
    );
}

#[test]
fn an_error_of_another_kind_has_no_plugin_version() {
    let (_plugin, error) = refused_activation().into_parts();
    assert_eq!(error.plugin_version(), None);
}

#[test]
fn error_kinds_read_as_words() {
    assert_eq!(ErrorKind::Malformed.to_string(), "malformed");
    assert_eq!(ErrorKind::Refused.to_string(), "refused");
    let _: fn(&Error) -> &str = Error::reason;
}
