//! A list's count is the plugin's word: one above what the binding lists is one `Err` item and the end of the
//! list, so no walk or collection of it grows with the count.

use tutti_clap::{Direction, Error, ErrorKind};
#[cfg(feature = "unstable-drafts")]
use tutti_clap_test_plugin::drafts::ext as draft_ext;
use tutti_clap_test_plugin::ids_fault;

use tutti_buffers::MaxBlock;
use tutti_units::{SampleRate, Samples};

use crate::fixture::{FRAMES, INSTRUMENT, Lib, capacity, host, make};

/// The most items the binding lists.
const MAX: u32 = 1 << 20;

fn refused<T: std::fmt::Debug>(list: &str, items: impl ExactSizeIterator<Item = Result<T, Error>>) {
    assert_eq!(items.len(), 1, "{list}");
    let items: Vec<_> = items.collect();
    match items.as_slice() {
        [Err(error)] => assert_eq!(error.kind(), ErrorKind::Malformed, "{list}: {error}"),
        other => panic!(
            "{list}: {} items, the first {:?}",
            other.len(),
            other.first()
        ),
    }
}

macro_rules! refused {
    ($items:expr) => {
        refused(stringify!($items), $items)
    };
}

#[test]
fn a_count_above_what_the_binding_lists_is_one_error_and_no_walk() {
    for claimed in [MAX + 1, u32::MAX] {
        let lib = Lib::plain();
        let entry = lib.entry();
        let mut plugin = make(&entry, INSTRUMENT);
        lib.set_count(claimed);
        refused!(entry.plugin_factory().unwrap().descriptors());
        refused!(entry.preset_discovery_factory().unwrap().descriptors());
        refused!(plugin.audio_ports().unwrap().ports(Direction::Output));
        refused!(plugin.audio_ports_config().unwrap().configs());
        refused!(plugin.note_ports().unwrap().ports(Direction::Input));
        refused!(plugin.params().unwrap().iter());
        refused!(plugin.note_name().unwrap().note_names());
        refused!(plugin.remote_controls().unwrap().pages());
        let error = plugin
            .params()
            .unwrap()
            .info(tutti_clap::tutti_param::ParamId::new(0))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Malformed, "{error}");
    }
}

#[test]
fn a_count_of_the_most_the_binding_lists_is_listed() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let mut plugin = make(&entry, INSTRUMENT);
    lib.set_count(MAX);
    assert_eq!(plugin.params().unwrap().iter().len(), MAX as usize);
}

#[test]
fn an_audio_port_count_above_what_the_binding_lists_fails_activation() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let plugin = make(&entry, INSTRUMENT);
    lib.set_count(MAX + 1);
    let error = plugin
        .activate::<f32>(
            SampleRate::new(48_000.0).unwrap(),
            Samples::new(1),
            MaxBlock::new(Samples::new(FRAMES)).unwrap(),
            capacity(),
        )
        .map(|_| ())
        .unwrap_err();
    let error = error.error();
    assert_eq!(error.kind(), ErrorKind::Malformed, "{error}");
    assert!(
        error.to_string().contains("audio ports than a host lists"),
        "{error}"
    );
}

/// The factory is asked whether it lists an id only after it could not create it: a factory that counts too
/// many lists none.
#[test]
fn a_factory_that_counts_too_many_lists_no_id() {
    let lib = Lib::plain();
    let entry = lib.entry();
    lib.set_ids_fault(ids_fault::CREATE_NULL);
    lib.set_count(u32::MAX);
    let error = entry
        .plugin_factory()
        .unwrap()
        .create_plugin(&host(), INSTRUMENT)
        .map(|_| ())
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error}");
}

#[cfg(feature = "unstable-drafts")]
#[test]
fn a_drafts_count_above_what_the_binding_lists_is_one_error_and_no_walk() {
    let lib = Lib::plain();
    lib.set_draft_exts(draft_ext::ALL);
    let entry = lib.entry();
    let mut plugin = make(&entry, INSTRUMENT);
    lib.set_count(u32::MAX);
    refused!(entry.plugin_invalidation_factory().unwrap().sources());
    refused!(
        entry
            .plugin_state_converter_factory()
            .unwrap()
            .descriptors()
    );
    refused!(plugin.resource_directory().unwrap().files());
    refused!(plugin.triggers().unwrap().iter());
    refused!(plugin.mini_curve_display().unwrap().axis_names());
}
