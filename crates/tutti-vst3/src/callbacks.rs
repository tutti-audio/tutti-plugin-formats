//! Private: the COM objects the host gives a plugin: the context passed to `initialize`, the component
//! handler, the connection proxies, and the messages and attribute lists `createInstance` makes.
//!
//! Each is a `ComWrapper` of a payload that is `Send + Sync`: a plugin may call or release any of them from any
//! thread, and the last `release` drops the payload on its thread. A `!Send` part lives in a [`MainCell`],
//! reachable only on the main thread. Every method runs its body under the instance's panic guard.

mod attributes;
mod context;
mod handler;
mod proxy;
mod raised;

pub(crate) use attributes::{Attributes, Item, LentList, LentMessage, Own};
pub(crate) use context::{ContextObject, FactoryContext, HostContext, Plain, WithExchange};
pub(crate) use handler::{Handler, MainState};
pub(crate) use proxy::ConnectionProxy;
use raised::Raised;

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString, c_void};
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use tutti_param::ParamId;
use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::{MainThreadId, MainThreadMarker};
use tutti_rt_metrics::SharedCounter;
use tutti_rt_panic::PanicCounter;
use tutti_rt_scope::RealtimeScope;
use tutti_units::{Losses, Normalized};
use tutti_vst3_sys::Steinberg::Vst::{
    DataExchangeBlock, IAttributeList, IAttributeListTrait, IAudioProcessor, IComponentHandler,
    IComponentHandler2, IComponentHandler2Trait, IComponentHandler3, IComponentHandler3Trait,
    IComponentHandlerBusActivation, IComponentHandlerBusActivationTrait,
    IComponentHandlerSystemTime, IComponentHandlerSystemTimeTrait, IComponentHandlerTrait,
    IConnectionPoint, IConnectionPointTrait, IDataExchangeHandler, IDataExchangeHandlerTrait,
    IHostApplication, IHostApplicationTrait, IMessage, IMessageTrait, IPlugInterfaceSupport,
    IPlugInterfaceSupportTrait, IProgress, IProgressTrait, IUnitHandler, IUnitHandler2,
    IUnitHandler2Trait, IUnitHandlerTrait, ParamID, ParamValue, String128, UnitID,
};
use tutti_vst3_sys::Steinberg::{
    FIDString, FUnknown, IPlugView, TBool, TUID, int32, int64, kInvalidArgument, kNotImplemented,
    kResultFalse, kResultOk, tchar, tresult, uint32,
};
use tutti_vst3_sys::{Class, ComPtr, ComWrapper, InterfaceList, PinnedWrapper};

use crate::bus::{Direction, MediaType};
use crate::exchange::Exchange;
use crate::host::{
    Changed, HostEvent, HostExtensions, MenuHost, ProgressKind, RestartFlags, system_time,
};
use crate::host_state::{HostState, Word};
use crate::id::{ProgramListId, UnitId, param_id};
use crate::main_cell::MainCell;
use crate::parking::{Fate, retire, standing};
use crate::text;
use crate::tresult::{Reading, read};
