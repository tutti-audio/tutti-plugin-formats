use std::marker::PhantomData;

use clap_sys::ext::tail::clap_plugin_tail;
use tutti_units::{Samples, Tail};

use crate::ext::{View, Vtable};
use crate::host_state::HostState;
use crate::plugin::{Audio, Main, PluginPtr};

/// The [`Tail`] CLAP's frame count stands for: 0 is no tail, "any value greater or equal to
/// `INT32_MAX` implies infinite tail" (tail.h) is [`Tail::Unbounded`], anything else is that many
/// frames.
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

/// How long a plugin keeps sounding after its input stops, as a reverb or an echo does.
///
/// That ring-out is its *tail*. An app needs it to know how much to render past the last note. Ask
/// for this with [`Plugin::tail`](crate::Plugin::tail), or
/// [`AudioThread::tail`](crate::AudioThread::tail) on the audio thread. Both answer `None` when the
/// plugin reports none. This is `clap_plugin_tail`, and `get` is `[main-thread, audio-thread]`.
///
/// # Examples
///
/// Reading the tail of a loaded plugin:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::tutti_units::{Samples, Tail};
///
/// let tail = plugin.tail().ok_or("no tail reported")?.get();
/// assert_eq!(tail, Tail::Finite(Samples::new(4800))); // 0.1 s at 48 kHz
/// # Ok(())
/// # }
/// ```
///
/// Whether a plugin rings on after its input stops:
///
/// ```no_run
/// use tutti_clap::{Active, Plugin};
/// use tutti_clap::tutti_units::Tail;
///
/// fn ringing_out(plugin: &mut Plugin<Active>) -> bool {
///     plugin.tail().map_or(false, |tail| tail.get() != Tail::None)
/// }
/// ```
///
/// # Using it
///
/// The host asks for the tail to know when it can stop processing a silent plugin. `None` from the
/// accessor is a plugin with no tail extension: it says nothing about one, and a host that must
/// pick reads that as [`tutti_units::Tail::None`]. CLAP counts the
/// tail in frames, which [`tail_from_raw`] turns into a
/// [`Tail`].
///
/// # What the host must do
///
/// A host that offers [`HostExtensions::TAIL`](crate::HostExtensions::TAIL) with
/// [`Host::with_extensions`](crate::Host::with_extensions) promises to read the tail again after
/// [`Changed::TAIL`](crate::Changed::TAIL) shows in [`Notices::changed`](crate::Notices::changed).
/// The plugin may raise it from `process`, so the notice is taken on the main thread after the
/// block, and the tail it names is read with `get` there.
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
    /// The tail on the audio thread (`[audio-thread]`), inside a
    /// [`RealtimeScope`](tutti_rt_scope::RealtimeScope): [`Tail::None`] when the plugin has no
    /// `get`, see [`tail_from_raw`] for the rest.
    #[must_use]
    pub fn get(&self) -> Tail {
        let _call = self.host_state.threads.audio_call();
        self.view.ext().get.map_or(Tail::None, |get| {
            // SAFETY: the plugin's own function, on the audio thread.
            tail_from_raw(unsafe { get(self.view.plugin()) })
        })
    }
}
