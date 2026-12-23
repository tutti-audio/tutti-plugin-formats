//! Off Linux there is no run loop: these types hold nothing and do nothing, so that the host's objects are
//! made and ended the same way everywhere.

use tutti_rt_main_thread::{MainThreadId, MainThreadMarker};
use tutti_vst3_sys::Class;
use tutti_vst3_sys::Steinberg::IPlugFrame;
use tutti_vst3_sys::Steinberg::Vst::{
    IDataExchangeHandler, IHostApplication, IPlugInterfaceSupport,
};

use crate::callbacks::{Faces, Plain, WithExchange};
use crate::frame::Frame;
use crate::host_state::HostState;

/// What a face of the run loop registers with: there is none.
pub(crate) enum Registrar {}

#[derive(Clone)]
pub(crate) struct Registrations;

impl Registrations {
    pub(crate) fn new(_offered: bool) -> Self {
        Self
    }

    pub(crate) fn context_registrar(&self) -> Option<Registrar> {
        None
    }

    pub(crate) fn view_registrar(&self, _serial: u64) -> Option<Registrar> {
        None
    }

    pub(crate) fn end_view(&self, _host_state: &HostState, _serial: u64) {}

    pub(crate) fn end_all(&self, _host_state: &HostState) {}
}

pub(crate) struct RegistrarCell;

impl RegistrarCell {
    pub(crate) fn new(_main: MainThreadId, _registrar: Option<Registrar>) -> Self {
        Self
    }

    pub(crate) fn rearm(&self, _main: MainThreadMarker, _registrar: Option<Registrar>) {}

    pub(crate) fn release(&self, _host_state: &HostState) {}

    pub(crate) fn end(&self, _main: MainThreadMarker) {}
}

impl Faces for Plain {
    type List = (IHostApplication, IPlugInterfaceSupport);
}

impl Faces for WithExchange {
    type List = (
        IHostApplication,
        IPlugInterfaceSupport,
        IDataExchangeHandler,
    );
}

impl Class for Frame {
    type Interfaces = (IPlugFrame,);
}
