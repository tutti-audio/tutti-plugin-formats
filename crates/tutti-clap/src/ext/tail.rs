//! `tail.h`: how long a plugin goes on sounding after its input stops.

use std::marker::PhantomData;

use clap_sys::ext::tail::{CLAP_EXT_TAIL, clap_plugin_tail};
use tutti_units::{Samples, Tail};

use crate::ext::View;
use crate::plugin::PluginPtr;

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
/// `get` is `[main-thread, audio-thread]`: it exists on the view of every context. A plugin without the
/// extension (no view) has no tail answer: the binding says nothing for it. A host that must pick reads
/// that as no tail, as the reference wrapper does (it reports VST3's "no tail").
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

    /// The tail (`[main-thread, audio-thread]`): [`Tail::None`] when the plugin has no `get`, see
    /// [`from_raw`] for the rest.
    #[must_use]
    pub fn get(&self) -> Tail {
        self.view.ext().get.map_or(Tail::None, |get| {
            // SAFETY: the plugin's own function, on the thread this view's context names.
            from_raw(unsafe { get(self.view.plugin()) })
        })
    }
}
