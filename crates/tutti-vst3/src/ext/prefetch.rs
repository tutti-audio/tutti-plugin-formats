use std::fmt;
use std::marker::PhantomData;

use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{IPrefetchableSupport, IPrefetchableSupportTrait};

use crate::error::{Call, Error, ErrorKind};
use crate::plugin::{Main, Parts};
use crate::tresult::only_ok;

/// Whether a plugin can process audio ahead of time now (`PrefetchableSupport`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Prefetchable {
    /// No instance of the plugin can be prefetched (`kIsNeverPrefetchable`).
    Never,
    /// This instance can be prefetched now (`kIsYetPrefetchable`).
    Yes,
    /// This instance cannot be prefetched in its current state (`kIsNotYetPrefetchable`).
    NotYet,
}

/// Whether a host may process this plugin ahead of time, to save processor power at playback.
///
/// A host that renders tracks ahead (*prefetch*) must not do so with a plugin that says no. Ask
/// with [`Plugin::prefetchable`](crate::Plugin::prefetchable), which returns `None` for a plugin
/// that says nothing.
///
/// # Examples
///
/// ```
/// use tutti_vst3::Prefetchable;
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # // The test plugin offers its optional interfaces only when a test asks for them.
/// # // SAFETY: the library is the test plugin of this workspace.
/// # let library = unsafe { libloading::Library::new(&path)? };
/// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
/// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
/// # set(tutti_vst3_test_plugin::extras::extra_ext::PREFETCHABLE);
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// // `plugin` came from `Factory::create_plugin`.
/// let support = plugin.prefetchable().ok_or("no answer")?;
/// assert_eq!(support.get()?, Prefetchable::Yes);
/// # Ok(())
/// # }
/// ```
///
/// Prefetch is the `kPrefetch` process mode. A plugin whose answer changes says so with
/// [`RestartFlags::PREFETCHABLE_SUPPORT_CHANGED`](crate::RestartFlags::PREFETCHABLE_SUPPORT_CHANGED):
/// ask again then.
///
/// # Specification
///
/// `IPrefetchableSupport` (`ivstprefetchablesupport.h`). The call is
/// `[UI-thread & (Initialized | Connected | Setup Done | Activated | Processing)]`, and the view is
/// `!Send`. Every state of the plugin offers it.
pub struct PluginPrefetchable<'a, C> {
    component: ComPtr<IPrefetchableSupport>,
    _parts: PhantomData<Parts<'a>>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginPrefetchable<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginPrefetchable")
            .field("interface", &self.component.as_ptr())
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginPrefetchable<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            component: parts.component.cast::<IPrefetchableSupport>()?,
            _parts: PhantomData,
            _context: PhantomData,
        })
    }

    /// Returns whether the plugin can be prefetched now (`getPrefetchableSupport`).
    ///
    /// # Errors
    ///
    /// "read the prefetch support":
    ///
    /// - the kind the plugin's `tresult` names when it does not answer `kResultOk`
    ///   ([`ErrorKind::Refused`] for `kResultFalse`);
    /// - [`ErrorKind::Malformed`]: a value above `kIsNotYetPrefetchable`.
    ///
    /// See [`PluginPrefetchable`] for an example.
    pub fn get(&self) -> Result<Prefetchable, Error> {
        let mut raw = 0;
        // SAFETY: `[UI-thread & ...]`; `raw` is the plugin's out-parameter.
        let r = unsafe { self.component.getPrefetchableSupport(&mut raw) };
        only_ok(
            Call::Prefetchable,
            r,
            "the plugin refused to say whether it can be prefetched",
        )?;
        match raw {
            0 => Ok(Prefetchable::Never),
            1 => Ok(Prefetchable::Yes),
            2 => Ok(Prefetchable::NotYet),
            _ => Err(Error::new(
                Call::Prefetchable,
                ErrorKind::Malformed,
                "the plugin gave a prefetch support the header does not define",
            )),
        }
    }
}
