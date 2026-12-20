//! `tail.h`: how long a plugin goes on sounding after its input stops.
//!
//! A reverb or a delay rings out after its input goes silent. The host asks the plugin for that tail to know
//! when it can stop processing a silent plugin. CLAP counts it in frames; [`from_raw`] turns the count into
//! a [`Tail`]: 0 is [`Tail::None`], a count of `i32::MAX` or more is [`Tail::Unbounded`], anything else is
//! [`Tail::Finite`].
//!
//! # Using it
//!
//! 1. [`Plugin::tail`](crate::plugin::Plugin::tail) (an [`Inactive`](crate::plugin::Inactive) or
//!    [`Active`](crate::plugin::Active) plugin, `[main-thread]`) or
//!    [`AudioThread::tail`](crate::plugin::AudioThread::tail) (the [`Audio`] context,
//!    `[audio-thread]`) gives the view. `None` is a plugin with no tail extension: it says nothing about one,
//!    and a host that must pick reads that as [`Tail::None`].
//! 2. [`PluginTail::get`] reads the tail, [`Tail::None`] when the plugin has no `get`.
//!
//! # What the host must do
//!
//! A host that offers [`HostExtensions::TAIL`](crate::host::HostExtensions::TAIL) with
//! [`Host::with_extensions`](crate::host::Host::with_extensions) promises to read the tail again after
//! [`Changed::TAIL`](crate::host::Changed::TAIL) shows in [`Notices::changed`](crate::host::Notices::changed).
//! The plugin may raise it from `process`, so the notice is taken on the main thread after the block, and
//! the tail it names is read with [`get`](PluginTail::get) there.
//!
//! # Examples
//!
//! ```no_run
//! use tutti_clap::plugin::{Active, Plugin};
//! use tutti_clap::tutti_units::Tail;
//!
//! fn ringing_out(plugin: &mut Plugin<Active>) -> bool {
//!     plugin.tail().map_or(false, |tail| tail.get() != Tail::None)
//! }
//! ```

use std::marker::PhantomData;

use clap_sys::ext::tail::{CLAP_EXT_TAIL, clap_plugin_tail};
use tutti_units::{Samples, Tail};

use crate::ext::View;
use crate::plugin::{Audio, Main, PluginPtr};

/// The [`Tail`] CLAP's frame count stands for: 0 is no tail, "any value greater or equal to `INT32_MAX`
/// implies infinite tail" (tail.h) is [`Tail::Unbounded`], anything else is that many frames.
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::tail::from_raw;
/// use tutti_units::{Samples, Tail};
///
/// assert_eq!(from_raw(0), Tail::None);
/// assert_eq!(from_raw(4800), Tail::Finite(Samples::new(4800)));
/// assert_eq!(from_raw(i32::MAX as u32 - 1), Tail::Finite(Samples::new(i32::MAX as usize - 1)));
/// assert_eq!(from_raw(i32::MAX as u32), Tail::Unbounded);
/// assert_eq!(from_raw(u32::MAX), Tail::Unbounded);
/// ```
#[must_use]
pub fn from_raw(frames: u32) -> Tail {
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
/// # use tutti_clap::plugin::{Active, Plugin};
/// # use tutti_units::Tail;
/// fn tail(plugin: &mut Plugin<Active>) -> Option<Tail> {
///     plugin.tail().map(|tail| tail.get())
/// }
/// # let _ = tail;
/// ```
#[derive(Debug)]
pub struct PluginTail<'a, C> {
    view: View<'a, clap_plugin_tail>,
    _context: PhantomData<C>,
}

impl<C> PluginTail<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_TAIL])?,
            _context: PhantomData,
        })
    }
}

impl<S: Main> PluginTail<'_, S> {
    /// The tail (`[main-thread]` here): [`Tail::None`] when the plugin has no `get`, see
    /// [`from_raw`] for the rest.
    #[must_use]
    pub fn get(&self) -> Tail {
        self.view.ext().get.map_or(Tail::None, |get| {
            // SAFETY: the plugin's own function, on the thread this view's context names.
            from_raw(unsafe { get(self.view.plugin()) })
        })
    }
}

impl PluginTail<'_, Audio> {
    /// The tail on the audio thread (`[audio-thread]`), inside a [`RealtimeScope`](tutti_rt_scope::RealtimeScope):
    /// [`Tail::None`] when the plugin has no `get`, see [`from_raw`] for the rest.
    #[must_use]
    pub fn get(&self) -> Tail {
        let _scope = tutti_rt_scope::RealtimeScope::enter();
        self.view.ext().get.map_or(Tail::None, |get| {
            // SAFETY: the plugin's own function, on the audio thread.
            from_raw(unsafe { get(self.view.plugin()) })
        })
    }
}
