use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;

use clap_sys::ext::remote_controls::{
    CLAP_EXT_REMOTE_CONTROLS, CLAP_EXT_REMOTE_CONTROLS_COMPAT, CLAP_REMOTE_CONTROLS_COUNT,
    clap_plugin_remote_controls, clap_remote_controls_page,
};
use clap_sys::id::CLAP_INVALID_ID;
use tutti_param::ParamId;

use crate::error::Error;
use crate::ext::{View, Walk, field};
use crate::id::Id;
use crate::plugin::{Main, PluginPtr};
use crate::string_sizes::CLAP_NAME_SIZE;

/// How many controls one page of remote controls has (`CLAP_REMOTE_CONTROLS_COUNT`).
pub const REMOTE_CONTROLS_PER_PAGE: usize = CLAP_REMOTE_CONTROLS_COUNT;

/// Eight parameters a plugin groups for a controller's knobs (`clap_remote_controls_page`).
///
/// See [`PluginRemoteControls`] for an example.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RemoteControlsPage {
    /// The section the page is in.
    pub section_name: String,
    /// The page's id.
    pub page_id: Id,
    /// The page's name.
    pub page_name: String,
    /// The parameter of each control; `None` where the control is unused (`CLAP_INVALID_ID`).
    pub param_ids: [Option<ParamId>; REMOTE_CONTROLS_PER_PAGE],
    /// Whether the page is specific to the loaded preset, not to the device.
    pub is_for_preset: bool,
}

/// The pages of knobs a plugin suggests for a hardware controller.
///
/// A controller with eight knobs shows one page at a time, with the page's name and the parameter
/// under each knob. Ask for this with [`Plugin::remote_controls`](crate::Plugin::remote_controls),
/// which answers `None` when the plugin suggests no pages.
///
/// # Examples
///
/// Laying out the first page on eight knobs:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::tutti_param::ParamId;
///
/// let remote = plugin.remote_controls().ok_or("no pages")?;
/// assert_eq!(remote.pages().len(), 2);
///
/// let first = remote.pages().next().ok_or("an empty list")??;
/// assert_eq!((first.section_name.as_str(), first.page_name.as_str()), ("Main", "Perf"));
/// assert_eq!(first.param_ids[0], Some(ParamId::new(7)));
/// assert_eq!(first.param_ids[2], None, "nothing on the third knob");
/// # Ok(())
/// # }
/// ```
///
/// The same ABI answers to the stable id and to its `_COMPAT` id.
///
/// Each page with its number of mapped controls:
///
/// ```no_run
/// use tutti_clap::{Inactive, Plugin};
///
/// fn pages(plugin: &mut Plugin<Inactive>) -> Result<Vec<(String, usize)>, tutti_clap::Error> {
///     let Some(remote) = plugin.remote_controls() else { return Ok(Vec::new()) };
///     remote
///         .pages()
///         .map(|page| page.map(|p| (p.page_name, p.param_ids.iter().flatten().count())))
///         .collect()
/// }
/// ```
///
/// # Using it
///
/// A page holds [`REMOTE_CONTROLS_PER_PAGE`] controls, is in a section, and may be specific to the
/// loaded preset ([`RemoteControlsPage::is_for_preset`]). A control with no parameter is `None` in
/// [`param_ids`](RemoteControlsPage::param_ids); the others name a parameter of
/// [`PluginParams`](crate::PluginParams). The view exists on an [`Inactive`](crate::Inactive) or an
/// [`Active`](crate::Active) plugin and is `[main-thread]`.
///
/// # What the host must do
///
/// A host that offers [`HostExtensions::REMOTE_CONTROLS`](crate::HostExtensions::REMOTE_CONTROLS)
/// with [`Host::with_extensions`](crate::Host::with_extensions) promises two things:
///
/// - Scan [`pages`](Self::pages) again after
///   [`Changed::REMOTE_CONTROLS`](crate::Changed::REMOTE_CONTROLS) shows in
///   [`Notices::changed`](crate::Notices::changed).
/// - Show the page [`Notices::suggest_page`](crate::Notices::suggest_page) names, the last one the
///   plugin suggested because it is what the user is editing in its gui. A suggestion of
///   `CLAP_INVALID_ID` is not a page and is dropped by the binding.
///
/// # Specification
///
/// `remote-controls.h`.
#[derive(Debug)]
pub struct PluginRemoteControls<'a, C> {
    view: View<'a, clap_plugin_remote_controls>,
    _context: PhantomData<C>,
}

impl<'a, C: Main> PluginRemoteControls<'a, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(
                plugin,
                &[CLAP_EXT_REMOTE_CONTROLS, CLAP_EXT_REMOTE_CONTROLS_COMPAT],
            )?,
            _context: PhantomData,
        })
    }

    /// Returns an iterator over the pages in index order, as owned copies (`[main-thread]`).
    ///
    /// The iterator knows its length (CLAP's `count`, read once; 0 when the plugin has no `count`),
    /// is fused and clones.
    ///
    /// # Errors
    ///
    /// An item is an [`ErrorKind::Malformed`](crate::ErrorKind::Malformed) error when the plugin
    /// has no `get` or answers false for an index below its count, a `page_id` is
    /// `CLAP_INVALID_ID`, or a name is not UTF-8. The scan goes on with the next page.
    ///
    /// The walk continues after an `Err` item: the next item is still read, so a caller that wants
    /// every readable item skips the errors (`filter_map(Result::ok)`) instead of stopping at the
    /// first with `?`.
    ///
    /// # Examples
    ///
    /// See [`PluginRemoteControls`] for an example.
    #[must_use]
    pub fn pages(&self) -> Pages<'_, 'a, C> {
        let len = self.view.ext().count.map_or(0, |count| {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { count(self.view.plugin()) }
        });
        Pages(Walk::new(self, len, "read a remote controls page"))
    }

    fn read(&self, page_index: u32) -> Result<RemoteControlsPage, Error> {
        let malformed = |what| Error::malformed("read a remote controls page", what);
        let get = self
            .view
            .ext()
            .get
            .ok_or_else(|| malformed("the plugin has no get for an index below its count"))?;
        let mut raw = clap_remote_controls_page {
            section_name: [0; CLAP_NAME_SIZE],
            page_id: CLAP_INVALID_ID,
            page_name: [0; CLAP_NAME_SIZE],
            param_ids: [CLAP_INVALID_ID; REMOTE_CONTROLS_PER_PAGE],
            is_for_preset: false,
        };
        // SAFETY: the plugin's own function; `raw` is a writable `clap_remote_controls_page`.
        if !unsafe { get(self.view.plugin(), page_index, &raw mut raw) } {
            return Err(malformed(
                "the plugin has no page for an index below its count",
            ));
        }
        Ok(RemoteControlsPage {
            section_name: field(&raw.section_name)
                .ok_or_else(|| malformed("a section name is not UTF-8"))?,
            page_id: Id::new(raw.page_id)
                .ok_or_else(|| malformed("a page id is CLAP_INVALID_ID"))?,
            page_name: field(&raw.page_name)
                .ok_or_else(|| malformed("a page name is not UTF-8"))?,
            param_ids: raw
                .param_ids
                .map(|id| (id != CLAP_INVALID_ID).then(|| ParamId::new(id))),
            is_for_preset: raw.is_for_preset,
        })
    }
}

/// An iterator over a plugin's pages of remote controls.
///
/// This struct is created by [`PluginRemoteControls::pages`].
pub struct Pages<'v, 'a, C>(Walk<'v, PluginRemoteControls<'a, C>>);

impl<C> Clone for Pages<'_, '_, C> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<C> fmt::Debug for Pages<'_, '_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Pages").field(&self.0).finish()
    }
}

impl<C: Main> Iterator for Pages<'_, '_, C> {
    type Item = Result<RemoteControlsPage, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let (view, index) = self.0.step()?;
        Some(index.and_then(|index| view.read(index)))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.hint()
    }
}

impl<C: Main> ExactSizeIterator for Pages<'_, '_, C> {}

impl<C: Main> FusedIterator for Pages<'_, '_, C> {}
