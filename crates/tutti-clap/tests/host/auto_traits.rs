//! The positive half of the crate's thread contract: the types that must be `Send` (and `Sync`) stay so. The
//! negative half is the `compile_fail` doctests of the crate docs' "Threads" section.

use tutti_clap::entry::Entry;
use tutti_clap::factory::plugin_factory::PluginFactory;
use tutti_clap::factory::preset_discovery::{Created, PresetDiscoveryFactory, Provider, Ready};
use tutti_clap::plugin::{Descriptor, InstanceId, Processor};
use tutti_clap::version::Version;
use tutti_clap::{Error, ErrorKind, Operation};

fn assert_send<T: Send>() {}
fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn the_library_and_its_factories_cross_threads() {
    assert_send_sync::<Entry>();
    assert_send_sync::<PluginFactory<'static>>();
    assert_send_sync::<PresetDiscoveryFactory<'static>>();
}

#[test]
fn the_audio_half_moves_to_the_audio_thread() {
    assert_send_sync::<Processor>();
}

#[test]
fn a_provider_is_send_and_not_sync_by_its_state() {
    assert_send::<Provider<Created>>();
    assert_send::<Provider<Ready>>();
}

#[test]
fn plain_data_and_the_error_cross_threads() {
    assert_send_sync::<Error>();
    assert_send_sync::<ErrorKind>();
    assert_send_sync::<Operation>();
    assert_send_sync::<Descriptor>();
    assert_send_sync::<InstanceId>();
    assert_send_sync::<Version>();
}

#[cfg(feature = "unstable-drafts")]
#[test]
fn the_draft_handles_state_their_threads() {
    use tutti_clap::ext::background_activation::{
        ActivateJob, Activated, DeactivateJob, Deactivated,
    };
    use tutti_clap::ext::background_state_context::{LoadJob, SaveJob};
    use tutti_clap::ext::scratch_memory::ScratchPool;
    use tutti_clap::factory::plugin_invalidation::PluginInvalidationFactory;
    use tutti_clap::factory::plugin_state_converter::PluginStateConverterFactory;

    assert_send_sync::<ScratchPool>();
    assert_send_sync::<PluginInvalidationFactory<'static>>();
    assert_send_sync::<PluginStateConverterFactory<'static>>();
    assert_send_sync::<Activated>();
    assert_send_sync::<Deactivated>();
    assert_send::<ActivateJob>();
    assert_send::<DeactivateJob>();
    assert_send_sync::<SaveJob<Vec<u8>>>();
    assert_send_sync::<LoadJob<std::io::Cursor<Vec<u8>>>>();
}
