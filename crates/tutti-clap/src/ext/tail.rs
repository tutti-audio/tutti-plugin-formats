use std::marker::PhantomData;

use clap_sys::ext::tail::clap_plugin_tail;
use tutti_units::{Samples, Tail};

use crate::ext::{View, Vtable};
use crate::host_state::HostState;
use crate::plugin::{Audio, Main, PluginPtr};

/// The [`Tail`] CLAP's frame count stands for: 0 is no tail, "any value greater or equal to `INT32_MAX`
/// implies infinite tail" (tail.h) is [`Tail::Unbounded`], anything else is that many frames.
///
/// # Examples
///
/// ```
/// use tutti_clap::tail_from_raw;
/// use tutti_units::{Samples, Tail};
///
/// assert_eq!(tail_from_raw(0), Tail::None);
/// assert_eq!(tail_from_raw(4800), Tail::Finite(Samples::new(4800)));
/// assert_eq!(tail_from_raw(i32::MAX as u32 - 1), Tail::Finite(Samples::new(i32::MAX as usize - 1)));
/// assert_eq!(tail_from_raw(i32::MAX as u32), Tail::Unbounded);
/// assert_eq!(tail_from_raw(u32::MAX), Tail::Unbounded);
/// ```
#[must_use]
pub fn tail_from_raw(frames: u32) -> Tail {
    if frames == 0 {
        Tail::None
    } else if frames >= i32::MAX as u32 {
        Tail::Unbounded
    } else {
        Tail::Finite(Samples::new(frames as usize))
    }
}

/// The plugin's tail hook (`clap_plugin_tail`).
///
/// `get` is `[main-thread, audio-thread]`: it exists on the view of every context.
///
/// # Examples
///
/// ```no_run
/// # use tutti_clap::{Active, Plugin};
/// # use tutti_units::Tail;
/// fn tail(plugin: &mut Plugin<Active>) -> Option<Tail> {
///     plugin.tail().map(|tail| tail.get())
/// }
/// # let _ = tail;
/// ```
#[derive(Debug)]
pub struct PluginTail<'a, C> {
    view: View<'a, clap_plugin_tail>,
    host_state: &'a HostState,
    _context: PhantomData<C>,
}

impl<'a, C> PluginTail<'a, C> {
    pub(crate) fn new(
        plugin: PluginPtr,
        table: Vtable<clap_plugin_tail>,
        host_state: &'a HostState,
    ) -> Option<Self> {
        Some(Self {
            view: table.view(plugin)?,
            host_state,
            _context: PhantomData,
        })
    }
}

impl<S: Main> PluginTail<'_, S> {
    /// The tail (`[main-thread]` here): [`Tail::None`] when the plugin has no `get`, see
    /// [`tail_from_raw`] for the rest.
    #[must_use]
    pub fn get(&self) -> Tail {
        self.view.ext().get.map_or(Tail::None, |get| {
            // SAFETY: the plugin's own function, on the thread this view's context names.
            tail_from_raw(unsafe { get(self.view.plugin()) })
        })
    }
}

impl PluginTail<'_, Audio> {
    /// The tail on the audio thread (`[audio-thread]`), inside a [`RealtimeScope`](tutti_rt_scope::RealtimeScope):
    /// [`Tail::None`] when the plugin has no `get`, see [`tail_from_raw`] for the rest.
    #[must_use]
    pub fn get(&self) -> Tail {
        let _call = self.host_state.threads.audio_call();
        self.view.ext().get.map_or(Tail::None, |get| {
            // SAFETY: the plugin's own function, on the audio thread.
            tail_from_raw(unsafe { get(self.view.plugin()) })
        })
    }
}
