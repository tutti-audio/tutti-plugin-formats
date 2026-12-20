//! What each public type does across threads, compared with what the crate docs' "Threads" section promises. A
//! row states `(Send, Sync)`; a change of either is a change of the contract and fails here.

use std::marker::PhantomData;

use tutti_vst3::audio_buffer::{AudioBuffer, AudioBufferMut, AudioInput};
use tutti_vst3::bus::{BusInfo, BusLayout};
use tutti_vst3::events::{Event, EventBody, Transport};
use tutti_vst3::ext::controller::{ParamInfo, ParamInfos, PluginParams};
use tutti_vst3::ext::data_exchange::{DataJob, DataQueueId, DataQueueInfo, DataQueues};
use tutti_vst3::ext::gui::{GuiNotices, PluginGui};
use tutti_vst3::ext::messaging::{Attributes, Message, PluginMessaging, Value};
use tutti_vst3::ext::midi_mapping::PluginMidiMapping;
use tutti_vst3::ext::note_expression::PluginNoteExpressions;
#[cfg(target_os = "linux")]
use tutti_vst3::ext::run_loop::{RunLoop, Timers};
use tutti_vst3::ext::state::PluginState;
use tutti_vst3::ext::unit::{PluginUnits, Units};
use tutti_vst3::factory::{ClassInfo, Factory, FactoryInfo};
use tutti_vst3::host::{Host, HostEvent, Notices};
use tutti_vst3::id::{ClassId, InterfaceId, SpeakerMask};
use tutti_vst3::module::Module;
#[cfg(feature = "moduleinfo")]
use tutti_vst3::moduleinfo::ModuleInfo;
use tutti_vst3::param_changes::{ParamPoint, ParamQueue};
use tutti_vst3::plugin::{
    Active, AudioThread, Deactivated, Edits, Here, Inactive, InstanceId, Plugin, Processor,
    RawInterface, SetUp,
};
use tutti_vst3::process::{OutChanges, OutChangesIter, OutEvents, OutEventsIter, Process};
use tutti_vst3::search::SearchEnv;
use tutti_vst3::{
    ActivateError, CloseError, ConfigureError, DeactivateError, Error, ErrorKind, Operation,
};

struct Probe<T>(PhantomData<T>);

impl<T: Send> Probe<T> {
    const SEND: bool = true;
}
trait NotSend {
    const SEND: bool = false;
}
impl<T> NotSend for Probe<T> {}

impl<T: Sync> Probe<T> {
    const SYNC: bool = true;
}
trait NotSync {
    const SYNC: bool = false;
}
impl<T> NotSync for Probe<T> {}

macro_rules! rows {
    ($($t:ty => ($send:expr, $sync:expr);)*) => {
        vec![$((stringify!($t), Probe::<$t>::SEND, Probe::<$t>::SYNC, $send, $sync)),*]
    };
}

fn check(rows: Vec<(&'static str, bool, bool, bool, bool)>) {
    let wrong: Vec<String> = rows
        .into_iter()
        .filter(|&(_, send, sync, want_send, want_sync)| (send, sync) != (want_send, want_sync))
        .map(|(name, send, sync, want_send, want_sync)| {
            format!("{name}: is (Send {send}, Sync {sync}), the contract is (Send {want_send}, Sync {want_sync})")
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_main_thread_handles_are_neither_send_nor_sync() {
    check(rows! {
        AudioThread<'static> => (false, false);
        AudioThread<'static, Here<'static>> => (false, false);
        Plugin<Inactive> => (false, false);
        Plugin<SetUp> => (false, false);
        Plugin<Active> => (false, false);
        Deactivated => (false, false);
        RawInterface<'static> => (false, false);
        Host => (false, false);
        Factory<'static> => (false, false);
        tutti_vst3::factory::ClassInfos<'static, 'static> => (false, false);
        tutti_vst3::plugin::Buses<'static> => (false, false);
        ConfigureError<Inactive> => (false, false);
        ActivateError => (false, false);
        DeactivateError => (false, false);
        CloseError<Inactive> => (false, false);
        PluginParams<'static, Active> => (false, false);
        ParamInfos<'static, 'static, Active> => (false, false);
        PluginState<'static, Active> => (false, false);
        PluginGui<'static, Active> => (false, false);
        PluginMessaging<'static, Active> => (false, false);
        PluginUnits<'static, Active> => (false, false);
        Units<'static, 'static, Active> => (false, false);
        PluginNoteExpressions<'static, Active> => (false, false);
        PluginMidiMapping<'static, Active> => (false, false);
        OutEventsIter<'static> => (false, false);
    });
}

#[test]
fn the_processor_the_errors_and_the_plain_data_cross_threads() {
    check(rows! {
        Processor => (true, true);
        Edits<'static> => (true, true);
        Module => (true, true);
        ClassInfo => (true, true);
        FactoryInfo => (true, true);
        Error => (true, true);
        ErrorKind => (true, true);
        Operation => (true, true);
        InstanceId => (true, true);
        HostEvent => (true, true);
        Notices => (true, true);
        OutChanges => (true, true);
        OutChangesIter<'static> => (true, true);
        AudioBuffer<'static, f32> => (true, true);
        AudioBufferMut<'static, f32> => (true, true);
        AudioInput<'static, f32> => (true, true);
        ParamQueue<'static> => (true, true);
        ParamPoint => (true, true);
        Event<'static> => (true, true);
        EventBody<'static> => (true, true);
        Transport => (true, true);
        DataQueues<'static> => (true, true);
        DataQueueInfo => (true, true);
        DataQueueId => (true, true);
        Message => (true, true);
        Attributes => (true, true);
        Value => (true, true);
        ParamInfo => (true, true);
        BusLayout => (true, true);
        BusInfo => (true, true);
        SpeakerMask => (true, true);
        ClassId => (true, true);
        InterfaceId => (true, true);
        SearchEnv => (true, true);
        GuiNotices => (true, true);
    });
}

#[test]
fn a_block_and_its_lists_move_to_the_audio_thread_but_are_not_shared() {
    check(rows! {
        OutEvents => (true, false);
        Process<'static, 'static, 'static, f32> => (true, false);
        DataJob => (true, false);
    });
}

#[cfg(feature = "moduleinfo")]
#[test]
fn a_parsed_module_info_crosses_threads() {
    check(rows! {
        ModuleInfo => (true, true);
    });
}

#[cfg(target_os = "linux")]
#[test]
fn the_run_loop_stays_on_the_main_thread() {
    check(rows! {
        RunLoop<'static, Active> => (false, false);
        Timers<'static> => (false, false);
    });
}
