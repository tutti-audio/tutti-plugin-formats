//! The extension views a main-thread [`Plugin`] hands out.

use std::sync::Arc;

use tutti_rt_main_thread::MainThreadMarker;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{IComponent, IEditController};

use crate::callbacks::MainState;
use crate::error::Error;
use crate::ext::automation_state::PluginAutomationState;
use crate::ext::channel_context::PluginChannelContext;
use crate::ext::controller::PluginParams;
use crate::ext::data_exchange::{DataDispatch, DataJob, DataQueues};
use crate::ext::gui::PluginGui;
use crate::ext::messaging::PluginMessaging;
use crate::ext::midi_mapping::{PluginMidiLearn, PluginMidiMapping};
use crate::ext::note_expression::{PluginKeyswitches, PluginNoteExpressions, PluginPhysicalUi};
use crate::ext::param_names::{PluginParamFunction, PluginRemapParam};
use crate::ext::prefetch::PluginPrefetchable;
use crate::ext::representation::PluginXmlRepresentation;
use crate::ext::state::PluginState;
use crate::ext::unit::{PluginProgramData, PluginUnitData, PluginUnits};
use crate::host_state::HostState;
use crate::main_cell::MainCell;

use super::states::Main;
use super::{Inner, Plugin};

/// What a view of the controller, the state or the connection needs of a plugin, borrowed from it.
#[derive(Clone, Copy)]
pub(crate) struct Parts<'a> {
    pub(crate) component: &'a ComPtr<IComponent>,
    pub(crate) controller: Option<&'a ComPtr<IEditController>>,
    pub(crate) host_state: &'a Arc<HostState>,
    pub(crate) edits: &'a MainCell<MainState>,
    pub(crate) main: MainThreadMarker,
}

impl Inner {
    fn parts(&self) -> Parts<'_> {
        Parts {
            component: self.component(),
            controller: self.controller.as_ref().map(|c| &c.ptr),
            host_state: &self.host_state,
            edits: &self.state,
            main: self.main,
        }
    }
}

impl<S: Main> Plugin<S> {
    /// The edit controller's parameters, `None` when the plugin has no controller. See
    /// [Controller](#controller).
    pub fn params(&mut self) -> Option<PluginParams<'_, S>> {
        PluginParams::new(self.inner.parts())
    }

    /// The plugin's units and programs, `None` when its controller has no `IUnitInfo`. See
    /// [Units](#unit).
    pub fn units(&mut self) -> Option<PluginUnits<'_, S>> {
        PluginUnits::new(self.inner.parts())
    }

    /// The plugin's note expressions, `None` when its controller has no `INoteExpressionController`. See
    /// [Note expression](#note-expression).
    pub fn note_expressions(&mut self) -> Option<PluginNoteExpressions<'_, S>> {
        PluginNoteExpressions::new(self.inner.parts())
    }

    /// The plugin's key switches, `None` when its controller has no `IKeyswitchController`. See
    /// [Note expression](#note-expression).
    pub fn keyswitches(&mut self) -> Option<PluginKeyswitches<'_, S>> {
        PluginKeyswitches::new(self.inner.parts())
    }

    /// The plugin's physical UI mapping, `None` when its controller has no
    /// `INoteExpressionPhysicalUIMapping`. See [Note expression](#note-expression).
    pub fn physical_ui(&mut self) -> Option<PluginPhysicalUi<'_, S>> {
        PluginPhysicalUi::new(self.inner.parts())
    }

    /// The plugin's MIDI controller mapping, `None` when its controller has neither `IMidiMapping` nor
    /// `IMidiMapping2`. See [MIDI mapping](#midi-mapping).
    pub fn midi_mapping(&mut self) -> Option<PluginMidiMapping<'_, S>> {
        PluginMidiMapping::new(self.inner.parts())
    }

    /// The plugin's MIDI learn, `None` when its controller has neither `IMidiLearn` nor `IMidiLearn2`. See
    /// [MIDI mapping](#midi-mapping).
    pub fn midi_learn(&mut self) -> Option<PluginMidiLearn<'_, S>> {
        PluginMidiLearn::new(self.inner.parts())
    }

    /// The plugin's channel context listener, `None` when its controller has no `IInfoListener`. See
    /// [Channel context](#channel-context).
    pub fn channel_context(&mut self) -> Option<PluginChannelContext<'_, S>> {
        PluginChannelContext::new(self.inner.parts())
    }

    /// The plugin's XML representation, `None` when its controller has no `IXmlRepresentationController`.
    /// See [Representation](#representation).
    pub fn xml_representation(&mut self) -> Option<PluginXmlRepresentation<'_, S>> {
        PluginXmlRepresentation::new(self.inner.parts())
    }

    /// The plugin's automation state listener, `None` when its controller has no `IAutomationState`. See
    /// [Automation state](#automation-state).
    pub fn automation_state(&mut self) -> Option<PluginAutomationState<'_, S>> {
        PluginAutomationState::new(self.inner.parts())
    }

    /// The plugin's prefetch support, `None` when its component has no `IPrefetchableSupport`. See
    /// [Prefetch](#prefetch).
    pub fn prefetchable(&mut self) -> Option<PluginPrefetchable<'_, S>> {
        PluginPrefetchable::new(self.inner.parts())
    }

    /// The plugin's parameters by function, `None` when its controller has no `IParameterFunctionName`. See
    /// [Param names](#param-names).
    pub fn param_function(&mut self) -> Option<PluginParamFunction<'_, S>> {
        PluginParamFunction::new(self.inner.parts())
    }

    /// The plugin's compatible parameters, `None` when its controller has no `IRemapParamID`. See
    /// [Param names](#param-names).
    pub fn remap_param(&mut self) -> Option<PluginRemapParam<'_, S>> {
        PluginRemapParam::new(self.inner.parts())
    }

    /// The data of the plugin's programs, `None` when its component has no `IProgramListData`. See
    /// [Units](#unit).
    pub fn program_data(&mut self) -> Option<PluginProgramData<'_, S>> {
        PluginProgramData::new(self.inner.parts())
    }

    /// The data of the plugin's units, `None` when its component has no `IUnitData`. See
    /// [Units](#unit).
    pub fn unit_data(&mut self) -> Option<PluginUnitData<'_, S>> {
        PluginUnitData::new(self.inner.parts())
    }

    /// Runs the item at `index` of the context menu that waits for a choice, and ends that menu. `index` is into
    /// the list [`HostMenu::popup`](crate::HostMenu::popup) was given when it answered
    /// [`Popup::Later`](crate::Popup::Later). A host item runs as
    /// [`run_host_item`](crate::HostMenu::run_host_item), a plugin item as its target's `executeMenuItem`. The
    /// target may call the host from inside, and may ask for another menu. See
    /// [Context menu](#context-menu).
    ///
    /// # Errors
    ///
    /// All "run a context menu item". [`ErrorKind::Gone`] when no menu is waiting (it was run, dismissed or
    /// replaced, or the view was destroyed); [`ErrorKind::NotFound`] for an index outside the list;
    /// [`ErrorKind::InvalidInput`] for a disabled item, a separator or a group's start or end. The menu still
    /// waits after those two. For an answer other than `kResultOk` the kind the `tresult` names
    /// ([`ErrorKind::Refused`] for `kResultFalse`, also for a host item that did not run or panicked); the
    /// menu has ended. [`ErrorKind::Busy`] from inside one of the plugin's own host callbacks.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{ErrorKind, Main, Plugin};
    ///
    /// /// What the app's own menu answered, some frames after `popup`.
    /// fn picked<S: Main>(plugin: &mut Plugin<S>, choice: Option<usize>) -> Result<(), tutti_vst3::Error> {
    ///     let Some(index) = choice else {
    ///         plugin.dismiss_menu();
    ///         return Ok(());
    ///     };
    ///     match plugin.run_menu_item(index) {
    ///         // The plugin's view closed while the menu was on screen.
    ///         Err(error) if error.kind() == ErrorKind::Gone => Ok(()),
    ///         result => result,
    ///     }
    /// }
    /// # let _ = picked::<tutti_vst3::Active>;
    /// ```
    ///
    /// [`ErrorKind::Gone`]: crate::error::ErrorKind::Gone
    /// [`ErrorKind::NotFound`]: crate::error::ErrorKind::NotFound
    /// [`ErrorKind::InvalidInput`]: crate::error::ErrorKind::InvalidInput
    /// [`ErrorKind::Refused`]: crate::error::ErrorKind::Refused
    /// [`ErrorKind::Busy`]: crate::error::ErrorKind::Busy
    pub fn run_menu_item(&mut self, index: usize) -> Result<(), Error> {
        let inner = &*self.inner;
        crate::menu::run(&inner.state, &inner.host_state, inner.main, index)
    }

    /// Ends the context menu that waits for a choice, running nothing. Without one it does nothing.
    pub fn dismiss_menu(&mut self) {
        let inner = &*self.inner;
        crate::menu::dismiss(&inner.state, &inner.host_state, inner.main);
    }

    /// The plugin's editor, `None` when the plugin has no edit controller. See [GUI](#gui).
    pub fn gui(&mut self) -> Option<PluginGui<'_, S>> {
        let inner = &mut *self.inner;
        let controller = &inner.controller.as_ref()?.ptr;
        let parts = Parts {
            component: inner.component.as_ref()?,
            controller: Some(controller),
            host_state: &inner.host_state,
            edits: &inner.state,
            main: inner.main,
        };
        Some(PluginGui::new(parts, controller, &mut inner.gui))
    }

    /// The plugin's run loop, driven by the app. See [Run loop](#run-loop).
    #[cfg(target_os = "linux")]
    #[cfg_attr(docsrs, doc(cfg(target_os = "linux")))]
    pub fn run_loop(&mut self) -> crate::ext::run_loop::RunLoop<'_, S> {
        crate::ext::run_loop::RunLoop::new(self.inner.run.tables())
    }

    /// The plugin's state: the component's blob and the controller's. See [State](#state).
    pub fn state(&mut self) -> PluginState<'_, S> {
        PluginState::new(self.inner.parts(), self.inner.class.id)
    }

    /// The connection to the plugin's two halves. See [Messaging](#messaging).
    pub fn messaging(&mut self) -> PluginMessaging<'_, S> {
        PluginMessaging::new(self.inner.parts())
    }

    /// Hands the data-exchange blocks the plugin sent to the receivers of the queues that asked for the main
    /// thread: the number of blocks and queues. Call it when [`Notices::changed`] holds
    /// [`Changed::DATA_BLOCKS`](crate::Changed::DATA_BLOCKS), or whenever convenient: with nothing
    /// waiting it does nothing. The receivers run on this thread, inside this call. A queue whose receiver
    /// asked for a background thread is delivered by a [`DataJob`] ([`data_job`](Self::data_job)).
    /// See [Data exchange](#data-exchange).
    ///
    /// [`Notices::changed`]: crate::host::Notices::changed
    pub fn dispatch_data(&mut self) -> DataDispatch {
        self.inner.exchange.dispatch()
    }

    /// The delivery of the blocks the queues whose receivers asked for a background thread have waiting, as an
    /// inert value the app runs on a thread of its choice ([`DataJob::run`]); `None` when no such queue has a
    /// block waiting. The binding starts no thread. It makes a job and takes nothing from the plugin.
    ///
    /// A second job made before the first ran covers the same blocks: whichever runs first delivers them
    /// and the other finds none. See [Data exchange](#data-exchange).
    pub fn data_job(&mut self) -> Option<DataJob> {
        let queues = self.inner.exchange.background_pending();
        (!queues.is_empty()).then(|| DataJob::new(queues, self.inner.module.clone()))
    }

    /// The queues the plugin has open, with what each asked for and how many blocks wait. See
    /// [Data exchange](#data-exchange).
    #[must_use]
    pub fn data_queues(&self) -> DataQueues<'_> {
        DataQueues::new(&self.inner.exchange)
    }
}
