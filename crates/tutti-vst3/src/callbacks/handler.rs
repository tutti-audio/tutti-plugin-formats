//! The component handler and its extension interfaces.

use std::cell::Cell;
use std::ffi::CStr;
use std::sync::Arc;

use tutti_rt_lock::Mutex;
use tutti_units::{Losses, Normalized};
use tutti_vst3_sys::Class;
use tutti_vst3_sys::Steinberg::Vst::{
    IComponentHandler, IComponentHandler2, IComponentHandler2Trait, IComponentHandler3,
    IComponentHandler3Trait, IComponentHandlerBusActivation, IComponentHandlerBusActivationTrait,
    IComponentHandlerSystemTime, IComponentHandlerSystemTimeTrait, IComponentHandlerTrait,
    IProgress, IProgressTrait, IUnitHandler, IUnitHandler2, IUnitHandler2Trait, IUnitHandlerTrait,
    ParamID, ParamValue, UnitID,
};
use tutti_vst3_sys::Steinberg::{
    FIDString, IPlugView, TBool, int32, int64, kInvalidArgument, kNotImplemented, kResultFalse,
    kResultOk, tchar, tresult, uint32,
};

use crate::bus::{Direction, MediaType};
use crate::host::{
    Changed, HostEvent, HostExtensions, MenuHost, ProgressKind, RestartFlags, system_time,
};
use crate::host_state::{HostState, Word};
use crate::id::{ProgramListId, UnitId, param_id};
use crate::main_cell::MainCell;

use super::raised::Raised;

/// What only the main thread touches of a handler.
pub(crate) struct MainState {
    /// The parameter the app's own `set_value` is setting, while it runs: a `performEdit` of that
    /// parameter then is the controller echoing it. An edit of another parameter (a dependent one
    /// the controller moved) is the plugin's own and is recorded.
    pub(crate) setting: Cell<Option<u32>>,
    next_progress: u64,
    /// The address of the view the instance has, 0 for none: `createContextMenu` names it.
    pub(crate) view: usize,
    /// The app's answer to `createContextMenu`, when it gave one.
    pub(crate) menu_host: Option<MenuHost>,
    /// The menus lent to the plugin.
    pub(crate) menus: crate::menu::Registry,
}

impl MainState {
    pub(crate) fn new() -> Self {
        Self {
            setting: Cell::new(None),
            next_progress: 1,
            view: 0,
            menu_host: None,
            menus: crate::menu::Registry::default(),
        }
    }
}

pub(crate) struct Handler {
    host_state: Arc<HostState>,
    extensions: HostExtensions,
    pub(crate) state: Arc<MainCell<MainState>>,
    pub(crate) raised: Mutex<Raised>,
}

impl Handler {
    pub(crate) fn new(
        host_state: Arc<HostState>,
        extensions: HostExtensions,
        state: Arc<MainCell<MainState>>,
        commands: usize,
        slack: usize,
    ) -> Self {
        Self {
            host_state,
            extensions,
            state,
            raised: Mutex::new_initialized(Raised::new(commands, slack)),
        }
    }

    /// Runs `f` on the main-only state under the guard, and wakes the app when it answers
    /// `kResultOk`; `refusal` when it cannot run. The wake runs inside too, so that a plugin the
    /// app drops from it is not torn down under its call.
    fn on_main(&self, refusal: tresult, f: impl FnOnce(&mut MainState) -> tresult) -> tresult {
        self.host_state.guarded(refusal, || {
            self.state
                .with(&self.host_state, |st| self.woken(f(st)))
                .unwrap_or(refusal)
        })
    }

    /// Runs `f` under the guard on any thread but a realtime one. The header asks for the UI
    /// thread, and a JUCE plugin with no editor open on Linux calls from a thread it runs its
    /// messages on.
    fn off_realtime(&self, f: impl FnOnce() -> tresult) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            if self.host_state.threads.is_realtime() {
                self.host_state.refuse_thread();
                return kResultFalse;
            }
            f()
        })
    }

    /// Runs `f` on what the plugin raised, from any thread but a realtime one, and wakes the app
    /// when it answers `kResultOk`.
    fn record(&self, f: impl FnOnce(&mut Raised) -> tresult) -> tresult {
        self.off_realtime(|| {
            if self.host_state.threads.main.is_current() {
                return self.on_main(kResultFalse, |_| f(&mut self.raised.lock()));
            }
            let answer = f(&mut self.raised.lock());
            self.woken(answer)
        })
    }

    /// Queues `event`, from any thread but a realtime one.
    fn command(&self, event: HostEvent) -> tresult {
        self.record(|raised| {
            raised.push(&self.host_state, event);
            kResultOk
        })
    }

    /// Raises `bits`, from any thread but a realtime one.
    fn raise(&self, word: Word, bits: u32) -> tresult {
        let raise = || {
            self.wake(self.host_state.notices.raise_bits(word, bits));
            kResultOk
        };
        self.off_realtime(|| {
            if self.host_state.threads.main.is_current() {
                // Inside the state for the wake, as `on_main`.
                return self
                    .state
                    .with(&self.host_state, |_| raise())
                    .unwrap_or(kResultFalse);
            }
            raise()
        })
    }

    /// `answer`, after a wake when it is `kResultOk`.
    fn woken(&self, answer: tresult) -> tresult {
        if answer == kResultOk {
            self.wake(self.host_state.notices.wake_due());
        }
        answer
    }

    fn offered(&self, flag: HostExtensions) -> bool {
        self.extensions.contains(flag)
    }

    /// Whether the app is setting `id` right now, on this thread.
    fn is_setting(&self, id: u32) -> bool {
        self.host_state.threads.is_main_context()
            && self.state.with(&self.host_state, |st| st.setting.get()) == Some(Some(id))
    }

    fn wake(&self, due: bool) {
        if due {
            self.host_state.notify();
        }
    }
}

impl Class for Handler {
    type Interfaces = (
        IComponentHandler,
        IComponentHandler2,
        IComponentHandler3,
        IComponentHandlerBusActivation,
        IProgress,
        IComponentHandlerSystemTime,
        IUnitHandler,
        IUnitHandler2,
    );
}

impl IComponentHandlerTrait for Handler {
    unsafe fn beginEdit(&self, id: ParamID) -> tresult {
        match param_id(id) {
            Some(id) => self.command(HostEvent::BeginEdit(id)),
            None => kInvalidArgument,
        }
    }

    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        if param_id(id).is_none() {
            return kInvalidArgument;
        }
        if self.is_setting(id) {
            // The controller echoing the app's own `set_value`: not an edit, so nothing is lost.
            return kResultOk;
        }
        self.record(|raised| {
            if raised.edit(&self.host_state, id, value) {
                kResultOk
            } else {
                kInvalidArgument
            }
        })
    }

    unsafe fn endEdit(&self, id: ParamID) -> tresult {
        let Some(pid) = param_id(id) else {
            return kInvalidArgument;
        };
        self.record(|raised| {
            let last = raised.last(id).and_then(Normalized::new);
            raised.push(&self.host_state, HostEvent::EndEdit { id: pid, last });
            kResultOk
        })
    }

    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        self.raise(
            Word::Restart,
            RestartFlags::from_bits_retain(flags as u32).bits(),
        )
    }
}

impl IComponentHandler2Trait for Handler {
    unsafe fn setDirty(&self, state: TBool) -> tresult {
        if !self.offered(HostExtensions::COMPONENT_HANDLER_2) {
            return kNotImplemented;
        }
        if state == 0 {
            return kResultOk;
        }
        self.raise(Word::Changed, Changed::STATE_DIRTY.bits())
    }

    unsafe fn requestOpenEditor(&self, name: FIDString) -> tresult {
        if !self.offered(HostExtensions::COMPONENT_HANDLER_2) {
            return kNotImplemented;
        }
        self.off_realtime(|| {
            let name = if name.is_null() {
                "editor".to_owned()
            } else {
                // SAFETY: non-null, NUL-terminated by the header's contract.
                unsafe { CStr::from_ptr(name) }
                    .to_string_lossy()
                    .into_owned()
            };
            self.command(HostEvent::OpenEditor { name })
        })
    }

    unsafe fn startGroupEdit(&self) -> tresult {
        if !self.offered(HostExtensions::COMPONENT_HANDLER_2) {
            return kNotImplemented;
        }
        self.command(HostEvent::StartGroupEdit)
    }

    unsafe fn finishGroupEdit(&self) -> tresult {
        if !self.offered(HostExtensions::COMPONENT_HANDLER_2) {
            return kNotImplemented;
        }
        self.command(HostEvent::FinishGroupEdit)
    }
}

impl IComponentHandler3Trait for Handler {
    unsafe fn createContextMenu(
        &self,
        view: *mut IPlugView,
        param: *const ParamID,
    ) -> *mut tutti_vst3_sys::Steinberg::Vst::IContextMenu {
        self.host_state.guarded(std::ptr::null_mut(), || {
            if !self
                .extensions
                .contains(HostExtensions::COMPONENT_HANDLER_3)
            {
                return std::ptr::null_mut();
            }
            let param = if param.is_null() {
                None
            } else {
                // SAFETY: non-null, the plugin's id.
                match param_id(unsafe { *param }) {
                    Some(id) => Some(id),
                    None => return std::ptr::null_mut(),
                }
            };
            let host_state = &self.host_state;
            self.state
                .with(host_state, |s| {
                    // Only the view the binding made may ask (or the whole instance, with a null view).
                    if !view.is_null() && view as usize != s.view {
                        return std::ptr::null_mut();
                    }
                    let Some(host) = s.menu_host.clone() else {
                        return std::ptr::null_mut();
                    };
                    let Ok(mut host) = host.try_borrow_mut() else {
                        host_state.refused.busy.add(1);
                        return std::ptr::null_mut();
                    };
                    let Some(builder) = host.create_menu(host_state.id, param) else {
                        return std::ptr::null_mut();
                    };
                    drop(host);
                    s.menus.make(
                        host_state,
                        host_state.threads.main,
                        Arc::downgrade(&self.state),
                        crate::menu::MenuState::new(host_state, builder),
                    )
                })
                .unwrap_or(std::ptr::null_mut())
        })
    }
}

impl IComponentHandlerBusActivationTrait for Handler {
    unsafe fn requestBusActivation(
        &self,
        media: i32,
        dir: i32,
        index: int32,
        state: TBool,
    ) -> tresult {
        if !self.offered(HostExtensions::BUS_ACTIVATION) {
            return kNotImplemented;
        }
        self.on_main(kResultFalse, |_| {
            let media = match media {
                0 => MediaType::Audio,
                1 => MediaType::Event,
                _ => return kInvalidArgument,
            };
            let direction = match dir {
                0 => Direction::Input,
                1 => Direction::Output,
                _ => return kInvalidArgument,
            };
            let Ok(index) = usize::try_from(index) else {
                return kInvalidArgument;
            };
            self.raised.lock().push(
                &self.host_state,
                HostEvent::RequestBusActivation {
                    media,
                    direction,
                    index,
                    state: state != 0,
                },
            );
            kResultOk
        })
    }
}

impl IProgressTrait for Handler {
    unsafe fn start(&self, kind: uint32, text: *const tchar, out_id: *mut u64) -> tresult {
        if !self.offered(HostExtensions::PROGRESS) {
            return kNotImplemented;
        }
        self.on_main(kResultFalse, |st| {
            if out_id.is_null() {
                return kInvalidArgument;
            }
            let description = if text.is_null() {
                None
            } else {
                let mut units = Vec::new();
                let mut at = 0;
                // SAFETY: NUL-terminated by the header's contract.
                unsafe {
                    while *text.add(at) != 0 {
                        units.push(*text.add(at));
                        at += 1;
                    }
                }
                match crate::text::utf16(&units) {
                    Some(s) => Some(s),
                    None => return kInvalidArgument,
                }
            };
            let id = st.next_progress;
            st.next_progress += 1;
            let kind = ProgressKind::from(kind);
            // SAFETY: non-null, the plugin's.
            unsafe { out_id.write(id) };
            self.raised.lock().push(
                &self.host_state,
                HostEvent::ProgressStart {
                    id,
                    kind,
                    text: description,
                },
            );
            kResultOk
        })
    }

    unsafe fn update(&self, id: u64, value: ParamValue) -> tresult {
        if !self.offered(HostExtensions::PROGRESS) {
            return kNotImplemented;
        }
        self.on_main(kResultFalse, |_| match Normalized::new(value) {
            Some(value) => {
                self.raised
                    .lock()
                    .push(&self.host_state, HostEvent::ProgressUpdate { id, value });
                kResultOk
            }
            None => {
                self.host_state.lost.edits.add(Losses::refused(1));
                kInvalidArgument
            }
        })
    }

    unsafe fn finish(&self, id: u64) -> tresult {
        if !self.offered(HostExtensions::PROGRESS) {
            return kNotImplemented;
        }
        self.on_main(kResultFalse, |_| {
            self.raised
                .lock()
                .push(&self.host_state, HostEvent::ProgressFinish { id });
            kResultOk
        })
    }
}

impl IComponentHandlerSystemTimeTrait for Handler {
    unsafe fn getSystemTime(&self, out: *mut int64) -> tresult {
        if !self.offered(HostExtensions::SYSTEM_TIME) {
            return kNotImplemented;
        }
        self.host_state.guarded(kResultFalse, || {
            if !self.host_state.threads.is_main_context() {
                self.host_state.refuse_thread();
                return kResultFalse;
            }
            if out.is_null() {
                return kInvalidArgument;
            }
            // SAFETY: non-null, the plugin's.
            unsafe { out.write(system_time()) };
            kResultOk
        })
    }
}

impl IUnitHandlerTrait for Handler {
    unsafe fn notifyUnitSelection(&self, unit: UnitID) -> tresult {
        if !self.offered(HostExtensions::UNIT_HANDLER) {
            return kNotImplemented;
        }
        self.on_main(kResultFalse, |_| match UnitId::new(unit) {
            Some(unit) => {
                let due = self.host_state.notices.store_unit(unit);
                self.wake(due);
                kResultOk
            }
            None => kInvalidArgument,
        })
    }

    unsafe fn notifyProgramListChange(&self, list: int32, program: int32) -> tresult {
        if !self.offered(HostExtensions::UNIT_HANDLER) {
            return kNotImplemented;
        }
        self.on_main(kResultFalse, |_| {
            let Some(list) = ProgramListId::new(list) else {
                return kInvalidArgument;
            };
            let program = match program {
                -1 => None,
                n => match u32::try_from(n) {
                    Ok(n) => Some(n),
                    Err(_) => return kInvalidArgument,
                },
            };
            self.raised.lock().push(
                &self.host_state,
                HostEvent::ProgramListChange { list, program },
            );
            let due = self
                .host_state
                .notices
                .raise_bits(Word::Changed, Changed::PROGRAM_LIST.bits());
            self.wake(due);
            kResultOk
        })
    }
}

impl IUnitHandler2Trait for Handler {
    unsafe fn notifyUnitByBusChange(&self) -> tresult {
        if !self.offered(HostExtensions::UNIT_HANDLER) {
            return kNotImplemented;
        }
        self.on_main(kResultFalse, |_| {
            let due = self
                .host_state
                .notices
                .raise_bits(Word::Changed, Changed::UNIT_BY_BUS.bits());
            self.wake(due);
            kResultOk
        })
    }
}
