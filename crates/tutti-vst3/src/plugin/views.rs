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
    /// Returns the plugin's parameters, or `None` when it has no edit controller.
    ///
    /// A *parameter* is a setting of the plugin, such as a gain knob. See
    /// [`PluginParams`].
    pub fn params(&mut self) -> Option<PluginParams<'_, S>> {
        PluginParams::new(self.inner.parts())
    }

    /// Returns the plugin's units and programs, or `None` when its controller has no `IUnitInfo`.
    ///
    /// A *unit* is a named group of parameters, and a *program* a preset built into the plugin. See
    /// [`PluginUnits`].
    pub fn units(&mut self) -> Option<PluginUnits<'_, S>> {
        PluginUnits::new(self.inner.parts())
    }

    /// Returns the note expressions, or `None` when the controller has no
    /// `INoteExpressionController`.
    ///
    /// A *note expression* changes one sounding note, such as its pitch. See
    /// [`PluginNoteExpressions`].
    pub fn note_expressions(&mut self) -> Option<PluginNoteExpressions<'_, S>> {
        PluginNoteExpressions::new(self.inner.parts())
    }

    /// Returns the key switches, or `None` when the controller has no `IKeyswitchController`.
    ///
    /// A *key switch* is a note that changes how an instrument plays. See
    /// [`PluginKeyswitches`].
    pub fn keyswitches(&mut self) -> Option<PluginKeyswitches<'_, S>> {
        PluginKeyswitches::new(self.inner.parts())
    }

    /// Returns which hand gesture drives which note expression.
    ///
    /// `None` when the controller has no `INoteExpressionPhysicalUIMapping`. See
    /// [`PluginPhysicalUi`].
    pub fn physical_ui(&mut self) -> Option<PluginPhysicalUi<'_, S>> {
        PluginPhysicalUi::new(self.inner.parts())
    }

    /// Returns which parameter each MIDI controller moves.
    ///
    /// `None` when the controller has neither `IMidiMapping` nor `IMidiMapping2`. See
    /// [`PluginMidiMapping`].
    pub fn midi_mapping(&mut self) -> Option<PluginMidiMapping<'_, S>> {
        PluginMidiMapping::new(self.inner.parts())
    }

    /// Returns the way to tell the plugin of live MIDI input, so it can learn a controller.
    ///
    /// `None` when the controller has neither `IMidiLearn` nor `IMidiLearn2`. See
    /// [`PluginMidiLearn`].
    pub fn midi_learn(&mut self) -> Option<PluginMidiLearn<'_, S>> {
        PluginMidiLearn::new(self.inner.parts())
    }

    /// Returns the way to tell the plugin about its channel strip, such as its name and color.
    ///
    /// `None` when the controller has no `IInfoListener`. See
    /// [`PluginChannelContext`].
    pub fn channel_context(&mut self) -> Option<PluginChannelContext<'_, S>> {
        PluginChannelContext::new(self.inner.parts())
    }

    /// Returns the plugin's XML description for a remote control.
    ///
    /// `None` when the controller has no `IXmlRepresentationController`. See
    /// [`PluginXmlRepresentation`].
    pub fn xml_representation(&mut self) -> Option<PluginXmlRepresentation<'_, S>> {
        PluginXmlRepresentation::new(self.inner.parts())
    }

    /// Returns the way to tell the plugin whether automation is being read or written.
    ///
    /// `None` when the controller has no `IAutomationState`. See
    /// [`PluginAutomationState`].
    pub fn automation_state(&mut self) -> Option<PluginAutomationState<'_, S>> {
        PluginAutomationState::new(self.inner.parts())
    }

    /// Returns whether the plugin can be processed ahead of time (*prefetched*).
    ///
    /// `None` when the component has no `IPrefetchableSupport`. See [`PluginPrefetchable`].
    pub fn prefetchable(&mut self) -> Option<PluginPrefetchable<'_, S>> {
        PluginPrefetchable::new(self.inner.parts())
    }

    /// Returns the way to find a parameter by the job it does.
    ///
    /// `None` when the controller has no `IParameterFunctionName`. See
    /// [`PluginParamFunction`].
    pub fn param_function(&mut self) -> Option<PluginParamFunction<'_, S>> {
        PluginParamFunction::new(self.inner.parts())
    }

    /// Returns which parameter replaces one of an older plugin.
    ///
    /// `None` when the controller has no `IRemapParamID`. See [`PluginRemapParam`].
    pub fn remap_param(&mut self) -> Option<PluginRemapParam<'_, S>> {
        PluginRemapParam::new(self.inner.parts())
    }

    /// Returns the data of the plugin's programs, to save and load.
    ///
    /// `None` when the component has no `IProgramListData`. See [`PluginProgramData`].
    pub fn program_data(&mut self) -> Option<PluginProgramData<'_, S>> {
        PluginProgramData::new(self.inner.parts())
    }

    /// Returns the data of the plugin's units, to save and load.
    ///
    /// `None` when the component has no `IUnitData`. See [`PluginUnitData`].
    pub fn unit_data(&mut self) -> Option<PluginUnitData<'_, S>> {
        PluginUnitData::new(self.inner.parts())
    }

    /// Runs the item at `index` of the context menu that is waiting for a choice, and closes the
    /// menu.
    ///
    /// A menu waits when your [`HostMenu::popup`](crate::HostMenu::popup) answered
    /// [`Popup::Later`](crate::Popup::Later), and `index` is into the list it was given. A host
    /// item runs as [`run_host_item`](crate::HostMenu::run_host_item), a plugin item as its
    /// target's `executeMenuItem`. The target may call the host from inside, and may ask for
    /// another menu. See [`HostContextMenu`](crate::HostContextMenu).
    ///
    /// # Errors
    ///
    /// The reason starts "run a context menu item".
    ///
    /// - [`ErrorKind::Gone`] if no menu is waiting: it was run, dismissed or replaced, or the view
    ///   was destroyed.
    /// - [`ErrorKind::NotFound`] for an index outside the list.
    /// - [`ErrorKind::InvalidInput`] for a disabled item, a separator or the start or end of a
    ///   group. The menu still waits after this error and after `NotFound`.
    /// - For an answer other than `kResultOk`, the kind the `tresult` names ([`ErrorKind::Refused`]
    ///   for `kResultFalse`, also for a host item that did not run or panicked). The menu has
    ///   ended.
    /// - [`ErrorKind::Busy`] from inside one of the plugin's own host callbacks.
    ///
    /// # Examples
    ///
    /// Running the choice some frames after `popup`:
    ///
    /// ```
    /// use tutti_vst3::{ErrorKind, Main, Plugin};
    ///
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

    /// Closes the context menu that is waiting for a choice, without running anything.
    ///
    /// It does nothing when no menu waits.
    pub fn dismiss_menu(&mut self) {
        let inner = &*self.inner;
        crate::menu::dismiss(&inner.state, &inner.host_state, inner.main);
    }

    /// Returns the plugin's editor window, or `None` when it has no edit controller.
    ///
    /// See [`PluginGui`].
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

    /// Returns the plugin's run loop: the timers and file descriptors your app drives for it.
    ///
    /// See [`RunLoop`](crate::ext::run_loop::RunLoop).
    #[cfg(target_os = "linux")]
    #[cfg_attr(docsrs, doc(cfg(target_os = "linux")))]
    pub fn run_loop(&mut self) -> crate::ext::run_loop::RunLoop<'_, S> {
        crate::ext::run_loop::RunLoop::new(self.inner.run.tables())
    }

    /// Returns the way to save and load the plugin's state, its settings as bytes.
    ///
    /// There are two blobs, the component's and the controller's. See [`PluginState`].
    pub fn state(&mut self) -> PluginState<'_, S> {
        PluginState::new(self.inner.parts(), self.inner.class.id)
    }

    /// Returns the way to send messages to the plugin's two halves.
    ///
    /// See [`PluginMessaging`].
    pub fn messaging(&mut self) -> PluginMessaging<'_, S> {
        PluginMessaging::new(self.inner.parts())
    }

    /// Delivers the data blocks the plugin sent, on this thread, and returns how many.
    ///
    /// A plugin's processor can send blocks of data to its controller (*data exchange*). Call this
    /// when [`Notices::changed`] contains [`Changed::DATA_BLOCKS`](crate::Changed::DATA_BLOCKS), or
    /// whenever convenient: with nothing waiting it does nothing. The receivers run inside this
    /// call. A queue whose receiver asked for a background thread is delivered by a [`DataJob`]
    /// ([`data_job`](Self::data_job)). See [`DataExchangeLimit`](crate::DataExchangeLimit).
    ///
    /// [`Notices::changed`]: crate::host::Notices::changed
    pub fn dispatch_data(&mut self) -> DataDispatch {
        self.inner.exchange.dispatch()
    }

    /// Returns the delivery of blocks for queues that asked for a background thread, to run on a
    /// thread of your choice ([`DataJob::run`]).
    ///
    /// Returns `None` when no such queue has a block waiting. The binding starts no thread, and
    /// making the job takes nothing from the plugin. A second job made before the first ran covers
    /// the same blocks: whichever runs first delivers them, and the other finds none. See
    /// [`DataExchangeLimit`](crate::DataExchangeLimit).
    pub fn data_job(&mut self) -> Option<DataJob> {
        let queues = self.inner.exchange.background_pending();
        (!queues.is_empty()).then(|| DataJob::new(queues, self.inner.module.clone()))
    }

    /// Returns the data-exchange queues the plugin has open, with what each asked for and how many
    /// blocks wait. See [`DataExchangeLimit`](crate::DataExchangeLimit).
    #[must_use]
    pub fn data_queues(&self) -> DataQueues<'_> {
        DataQueues::new(&self.inner.exchange)
    }
}
