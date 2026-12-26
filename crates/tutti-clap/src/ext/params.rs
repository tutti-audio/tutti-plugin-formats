use std::collections::HashSet;
use std::ffi::{CStr, CString};
use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::ptr;

use bitflags::bitflags;
use clap_sys::ext::params::{
    CLAP_PARAM_CLEAR_ALL, CLAP_PARAM_CLEAR_AUTOMATIONS, CLAP_PARAM_CLEAR_MODULATIONS,
    CLAP_PARAM_IS_AUTOMATABLE, CLAP_PARAM_IS_AUTOMATABLE_PER_CHANNEL,
    CLAP_PARAM_IS_AUTOMATABLE_PER_KEY, CLAP_PARAM_IS_AUTOMATABLE_PER_NOTE_ID,
    CLAP_PARAM_IS_AUTOMATABLE_PER_PORT, CLAP_PARAM_IS_BYPASS, CLAP_PARAM_IS_ENUM,
    CLAP_PARAM_IS_HIDDEN, CLAP_PARAM_IS_MODULATABLE, CLAP_PARAM_IS_MODULATABLE_PER_CHANNEL,
    CLAP_PARAM_IS_MODULATABLE_PER_KEY, CLAP_PARAM_IS_MODULATABLE_PER_NOTE_ID,
    CLAP_PARAM_IS_MODULATABLE_PER_PORT, CLAP_PARAM_IS_PERIODIC, CLAP_PARAM_IS_READONLY,
    CLAP_PARAM_IS_STEPPED, CLAP_PARAM_REQUIRES_PROCESS, CLAP_PARAM_RESCAN_ALL,
    CLAP_PARAM_RESCAN_INFO, CLAP_PARAM_RESCAN_TEXT, CLAP_PARAM_RESCAN_VALUES, clap_param_info,
    clap_plugin_params,
};
use tutti_events::Events;
use tutti_param::ParamId;

use crate::error::{Error, ErrorKind, static_error};
use crate::events::{Cookie, Event, EventCapacity};
use crate::ext::{View, Vtable, Walk, field};
use crate::host_state::HostState;
use crate::plugin::activation::ActivationState;
use crate::plugin::{Audio, Inactive, Main, PluginPtr};
use crate::process::{Flusher, OutEvents, flush_audio, flush_inactive};
use crate::string_sizes::CLAP_NAME_SIZE;

bitflags! {
    /// What a host may do with a parameter, such as automate or hide it (`clap_param_info_flags`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct ParamInfoFlags: u32 {
        /// The value is an integer: the host converts it by truncating.
        const IS_STEPPED = CLAP_PARAM_IS_STEPPED;
        /// The parameter wraps around, like a phase.
        const IS_PERIODIC = CLAP_PARAM_IS_PERIODIC;
        /// The parameter is not shown, because it is not used now.
        const IS_HIDDEN = CLAP_PARAM_IS_HIDDEN;
        /// The host cannot change the parameter.
        const IS_READONLY = CLAP_PARAM_IS_READONLY;
        /// The parameter merges the plugin's and the host's bypass: stepped, 0 off and 1 on.
        const IS_BYPASS = CLAP_PARAM_IS_BYPASS;
        /// Automation can be recorded and played back.
        const IS_AUTOMATABLE = CLAP_PARAM_IS_AUTOMATABLE;
        /// The parameter takes automation per note id.
        const IS_AUTOMATABLE_PER_NOTE_ID = CLAP_PARAM_IS_AUTOMATABLE_PER_NOTE_ID;
        /// The parameter takes automation per key.
        const IS_AUTOMATABLE_PER_KEY = CLAP_PARAM_IS_AUTOMATABLE_PER_KEY;
        /// The parameter takes automation per channel.
        const IS_AUTOMATABLE_PER_CHANNEL = CLAP_PARAM_IS_AUTOMATABLE_PER_CHANNEL;
        /// The parameter takes automation per port.
        const IS_AUTOMATABLE_PER_PORT = CLAP_PARAM_IS_AUTOMATABLE_PER_PORT;
        /// The parameter takes a modulation signal.
        const IS_MODULATABLE = CLAP_PARAM_IS_MODULATABLE;
        /// The parameter takes modulation per note id.
        const IS_MODULATABLE_PER_NOTE_ID = CLAP_PARAM_IS_MODULATABLE_PER_NOTE_ID;
        /// The parameter takes modulation per key.
        const IS_MODULATABLE_PER_KEY = CLAP_PARAM_IS_MODULATABLE_PER_KEY;
        /// The parameter takes modulation per channel.
        const IS_MODULATABLE_PER_CHANNEL = CLAP_PARAM_IS_MODULATABLE_PER_CHANNEL;
        /// The parameter takes modulation per port.
        const IS_MODULATABLE_PER_PORT = CLAP_PARAM_IS_MODULATABLE_PER_PORT;
        /// A change affects the output and must go through `process` while the plugin is active.
        const REQUIRES_PROCESS = CLAP_PARAM_REQUIRES_PROCESS;
        /// The parameter is an enumeration (also stepped); every value has text.
        const IS_ENUM = CLAP_PARAM_IS_ENUM;
    }
}

bitflags! {
    /// What a plugin asks its host to read again about its parameters (`clap_host_params::rescan`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct ParamRescan: u32 {
        /// The values changed (a preset was loaded); they are not automation.
        const VALUES = CLAP_PARAM_RESCAN_VALUES;
        /// The value-to-text conversion changed.
        const TEXT = CLAP_PARAM_RESCAN_TEXT;
        /// The info changed: a name, a module, or the periodic or hidden flag.
        const INFO = CLAP_PARAM_RESCAN_INFO;
        /// Everything the host knows about parameters is invalid, cookies included (the plugin is
        /// not active). The binding then passes the cookies it issued earlier as null.
        const ALL = CLAP_PARAM_RESCAN_ALL;
    }
}

bitflags! {
    /// What a plugin asks its host to forget about a parameter (`clap_host_params::clear`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct ParamClear: u32 {
        /// Every possible reference to the parameter.
        const ALL = CLAP_PARAM_CLEAR_ALL;
        /// Every automation of the parameter.
        const AUTOMATIONS = CLAP_PARAM_CLEAR_AUTOMATIONS;
        /// Every modulation of the parameter.
        const MODULATIONS = CLAP_PARAM_CLEAR_MODULATIONS;
    }
}

/// The name, range and default of one parameter, the knobs and switches of a plugin
/// (`clap_param_info`).
///
/// A *plain* value is a value in the parameter's own units, from `min_value` to `max_value`.
///
/// # Examples
///
/// Reading what a plugin says about its first parameter:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// let params = plugin.params().ok_or("no parameters")?;
/// let gain = params.iter().next().ok_or("an empty list")??;
/// assert_eq!((gain.name.as_str(), gain.module.as_str()), ("Gain", "Mix/Main"));
/// assert_eq!((gain.min_value, gain.max_value, gain.default_value), (0.0, 1.0, 0.5));
/// # Ok(())
/// # }
/// ```
///
/// # What is checked
///
/// The values are finite and the default is within `[min_value, max_value]`. The rest of what
/// params.h says is passed through as the plugin declared it, without a check: that `IS_ENUM`
/// implies `IS_STEPPED`, that `IS_BYPASS` is stepped from 0 to 1, and that a plugin has at most one
/// bypass parameter. An app that relies on them checks them.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParamInfo {
    /// The parameter's stable id.
    pub id: ParamId,
    /// The parameter's flags.
    pub flags: ParamInfoFlags,
    /// The plugin's cookie for the parameter, valid for the activation epoch it was issued in: it
    /// goes back to the plugin as null after a [`ParamRescan::ALL`] and for any other plugin. It is
    /// not serialized and deserializes as `None`.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub cookie: Option<Cookie>,
    /// The displayable name; the module is not part of it.
    pub name: String,
    /// The module path, `/` separated.
    pub module: String,
    /// The least plain value; finite.
    pub min_value: f64,
    /// The greatest plain value; finite.
    pub max_value: f64,
    /// The default plain value, in `[min_value, max_value]`.
    pub default_value: f64,
}

impl ParamInfo {
    /// Creates a parameter `id` called `name`, over `min_value..=max_value`, starting at
    /// `default_value`.
    ///
    /// It has no flags, no module and no cookie (only a plugin issues one). An app builds one to
    /// describe a parameter of its own; see [`step_count`](Self::step_count) for an example.
    #[must_use]
    pub fn new(
        id: ParamId,
        name: impl Into<String>,
        min_value: f64,
        max_value: f64,
        default_value: f64,
    ) -> Self {
        Self {
            id,
            flags: ParamInfoFlags::empty(),
            cookie: None,
            name: name.into(),
            module: String::new(),
            min_value,
            max_value,
            default_value,
        }
    }

    /// Returns the parameter with `flags`.
    ///
    /// See [`step_count`](Self::step_count) for an example.
    #[must_use]
    pub fn with_flags(mut self, flags: ParamInfoFlags) -> Self {
        self.flags = flags;
        self
    }

    /// Returns the parameter in the `/`-separated `module` path, the group a user finds it in.
    ///
    /// See [`module_path`](Self::module_path) for an example.
    #[must_use]
    pub fn with_module(mut self, module: impl Into<String>) -> Self {
        self.module = module.into();
        self
    }

    /// How many steps a stepped parameter has: `None` unless it has
    /// [`IS_STEPPED`](ParamInfoFlags::IS_STEPPED).
    ///
    /// A stepped value is an integer, converted by truncating (params.h), so the values are the
    /// integers from `trunc(min_value)` to `trunc(max_value)` and the steps are their difference:
    /// `Some(0)` is one value. A difference above `u64::MAX` saturates.
    ///
    /// A range whose ends are not integers is counted the same way; a host that refuses it asks
    /// [`has_integer_bounds`](Self::has_integer_bounds), and one with a ceiling of its own converts
    /// the count (`u32::try_from`).
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::tutti_param::ParamId;
    /// use tutti_clap::{ParamInfo, ParamInfoFlags};
    ///
    /// let mode = ParamInfo::new(ParamId::new(0), "Mode", 0.0, 3.0, 0.0)
    ///     .with_flags(ParamInfoFlags::IS_STEPPED);
    /// assert_eq!(mode.step_count(), Some(3));
    /// assert!(mode.has_integer_bounds());
    /// ```
    #[must_use]
    pub fn step_count(&self) -> Option<u64> {
        // `as` saturates, and takes a negative or NaN difference (an app-built record) to 0.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        self.flags
            .contains(ParamInfoFlags::IS_STEPPED)
            .then(|| (self.max_value.trunc() - self.min_value.trunc()) as u64)
    }

    /// Returns whether `min_value` and `max_value` are both integers, as the ends of a stepped
    /// parameter are meant to be.
    ///
    /// See [`step_count`](Self::step_count) for an example.
    #[must_use]
    pub fn has_integer_bounds(&self) -> bool {
        self.min_value.fract() == 0.0 && self.max_value.fract() == 0.0
    }

    /// Returns the names of the [`module`](Self::module) path, outermost first.
    ///
    /// These are the texts between its `/`s. An empty name (from a leading, trailing or doubled
    /// `/`, or an empty path) is left out.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::ParamInfo;
    /// use tutti_clap::tutti_param::ParamId;
    ///
    /// let cutoff = ParamInfo::new(ParamId::new(0), "Cutoff", 0.0, 1.0, 0.5).with_module("Filter/Main/");
    /// assert!(cutoff.module_path().eq(["Filter", "Main"]));
    /// ```
    pub fn module_path(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.module.split('/').filter(|name| !name.is_empty())
    }
}

pub(crate) enum Flush<'a> {
    /// A context with no `flush` (an active plugin on the main thread).
    None,
    Inactive(&'a mut Flusher),
    Audio {
        capacity: EventCapacity,
        state: &'a mut ActivationState,
    },
}

/// A plugin's parameters: their names, ranges, values and the text it shows for a value.
///
/// A *parameter* is a setting of the plugin that the user can turn and the host can automate, such
/// as a gain or a filter's cutoff. Ask for them with [`Plugin::params`](crate::Plugin::params), or
/// [`AudioThread::params`](crate::AudioThread::params) on the audio thread. Both answer `None` for
/// a plugin without parameters.
///
/// # Examples
///
/// Listing the parameters of a loaded plugin, and reading one:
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
/// let params = plugin.params().ok_or("no parameters")?;
/// let names: Vec<String> = params.iter().filter_map(Result::ok).map(|p| p.name).collect();
/// assert_eq!(names, ["Gain", "Mode", "Hidden"]);
///
/// // A parameter is known by its id, not by its place in the list.
/// let gain = ParamId::new(7);
/// assert_eq!(params.value(gain)?, 0.25);
/// assert_eq!(params.value_to_text(gain, 0.5)?, "0.50 dB");
/// # Ok(())
/// # }
/// ```
///
/// # Using it
///
/// [`iter`](Self::iter) scans the list into owned [`ParamInfo`] copies. Keep the
/// [`ParamInfo::cookie`] with the id: a [`ParamValue`](crate::ParamValue) sent back with
/// [`with_cookie`](crate::ParamValue::with_cookie) lets the plugin skip its lookup. A value is
/// written by sending a `ParamValue` event: with `process` while the plugin is active, or with
/// `flush` while it is not (or from the audio thread between blocks).
///
/// # What the host must do
///
/// A host that offers [`HostExtensions::PARAMS`](crate::HostExtensions::PARAMS) with
/// [`Host::with_extensions`](crate::Host::with_extensions) promises the plugin three things:
///
/// - After [`Notices::params`](crate::Notices::params) is not empty (read with
///   [`Plugin::take_notices`](crate::Plugin::take_notices)), re-read what it names:
///   [`ParamRescan::VALUES`] the values, [`ParamRescan::TEXT`] the texts, [`ParamRescan::INFO`] the
///   [`ParamInfo`] records. [`ParamRescan::ALL`] invalidates everything the app holds, every
///   [`Cookie`] included: scan the list again and replace the stored cookies. A
///   cookie issued before an `ALL` is passed to the plugin as null, which is always safe, so a
///   stale one costs a lookup and nothing else.
/// - Clear what a [`HostEvent::ParamsClear`](crate::HostEvent::ParamsClear) names (the automation
///   or the modulation the app holds for the parameter), read with
///   [`Plugin::host_events`](crate::Plugin::host_events).
/// - Schedule a flush after [`Requests::PARAMS_FLUSH`](crate::Requests::PARAMS_FLUSH): call `flush`
///   on the plugin's parameters while it is inactive, or run `process` while it is active, so the
///   events the plugin wants to push reach the app.
///
/// # Threads
///
/// The reads are `[main-thread]`. `flush` is `[active ? audio-thread : main-thread]`: it exists on
/// the view of an [`Inactive`] plugin and on the [`Audio`] view of an activation. So the
/// main-thread view of an active plugin has none:
///
/// ```compile_fail,E0599
/// # use tutti_clap::{Active, Plugin};
/// # use tutti_clap::OutEvents;
/// # use tutti_events::Events;
/// fn flush(plugin: &mut Plugin<Active>, out: &mut OutEvents) {
///     let _ = plugin.params().unwrap().flush(Events::default(), out);
/// }
/// ```
pub struct PluginParams<'a, C> {
    view: View<'a, clap_plugin_params>,
    host_state: &'a HostState,
    flush: Flush<'a>,
    _context: PhantomData<C>,
}

impl<C> fmt::Debug for PluginParams<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginParams")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

/// An iterator over a plugin's parameters.
///
/// This struct is created by [`PluginParams::iter`].
pub struct ParamInfos<'v, 'a, C> {
    walk: Walk<'v, PluginParams<'a, C>>,
    /// The ids of the records read so far.
    seen: HashSet<u32>,
}

impl<C> Clone for ParamInfos<'_, '_, C> {
    fn clone(&self) -> Self {
        Self {
            walk: self.walk.clone(),
            seen: self.seen.clone(),
        }
    }
}

impl<C> fmt::Debug for ParamInfos<'_, '_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ParamInfos").field(&self.walk).finish()
    }
}

impl<C: Main> Iterator for ParamInfos<'_, '_, C> {
    type Item = Result<ParamInfo, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let (view, index) = self.walk.step()?;
        Some(index.and_then(|index| view.read(index, &mut self.seen)))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.walk.hint()
    }
}

impl<C: Main> ExactSizeIterator for ParamInfos<'_, '_, C> {}

impl<C: Main> FusedIterator for ParamInfos<'_, '_, C> {}

impl<'a, C> PluginParams<'a, C> {
    pub(crate) fn new(
        plugin: PluginPtr,
        table: Vtable<clap_plugin_params>,
        host_state: &'a HostState,
        flush: Flush<'a>,
    ) -> Option<Self> {
        Some(Self {
            view: table.view(plugin)?,
            host_state,
            flush,
            _context: PhantomData,
        })
    }
}

impl<'a, C: Main> PluginParams<'a, C> {
    /// Returns an iterator over the parameters in index order, as owned copies (`[main-thread]`).
    ///
    /// The iterator knows its length (CLAP's `count`, read once; 0 when the plugin has no `count`),
    /// is fused and clones. A parameter that breaks a rule does not end the walk: the next one is
    /// read. See [`PluginParams`] for an example.
    ///
    /// # Errors
    ///
    /// An item is an [`ErrorKind::Malformed`] error when:
    ///
    /// - the plugin has no `get_info`, or answers false for an index below its count;
    /// - `min_value`, `max_value` or `default_value` is not finite;
    /// - the default is outside `[min_value, max_value]`;
    /// - the name or module is not UTF-8;
    /// - the id is an earlier parameter's (the id is the parameter's identity).
    #[must_use]
    pub fn iter(&self) -> ParamInfos<'_, 'a, C> {
        let len = self.view.ext().count.map_or(0, |count| {
            // SAFETY: the plugin's own function, with its pointer, on the main thread.
            unsafe { count(self.view.plugin()) }
        });
        ParamInfos {
            walk: Walk::new(self, len, "read a parameter"),
            seen: HashSet::new(),
        }
    }

    /// Returns the parameter `id` (`[main-thread]`).
    ///
    /// The identity of a parameter is its id, not its index, so this scans the plugin's list. The
    /// first record with `id` is the answer, and is checked as [`iter`](Self::iter) checks it;
    /// every other record is skipped unchecked.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::NotFound`] if the plugin has no parameter with `id`, and
    /// [`ErrorKind::Malformed`] if the record with `id` breaks a rule of [`iter`](Self::iter).
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// use tutti_clap::ErrorKind;
    /// use tutti_clap::tutti_param::ParamId;
    ///
    /// let params = plugin.params().ok_or("no parameters")?;
    /// assert_eq!(params.info(ParamId::new(9))?.name, "Mode");
    /// assert_eq!(params.info(ParamId::new(8)).unwrap_err().kind(), ErrorKind::NotFound);
    /// # Ok(())
    /// # }
    /// ```
    pub fn info(&self, id: ParamId) -> Result<ParamInfo, Error> {
        for index in self.iter().walk.indices {
            let index = index?;
            if let Ok((raw, epoch)) = self.raw_info(index)
                && raw.id == id.get()
            {
                return self.decode(&raw, epoch);
            }
        }
        Err(Error::new(
            ErrorKind::NotFound,
            "read a parameter",
            "the plugin has no parameter with this id",
        ))
    }

    fn read(&self, index: u32, seen: &mut HashSet<u32>) -> Result<ParamInfo, Error> {
        let (raw, epoch) = self.raw_info(index)?;
        if !seen.insert(raw.id) {
            return Err(Error::malformed(
                "read a parameter",
                "two parameters have the same id",
            ));
        }
        self.decode(&raw, epoch)
    }

    /// The record at `index` as the plugin wrote it, and the epoch it was asked in.
    fn raw_info(&self, index: u32) -> Result<(clap_param_info, u64), Error> {
        let malformed = |what| Error::malformed("read a parameter", what);
        let get =
            self.view.ext().get_info.ok_or_else(|| {
                malformed("the plugin has no get_info for an index below its count")
            })?;
        // Read before the plugin is called: a rescan(ALL) that lands during the call leaves this cookie of the
        // epoch it was asked in, which the new epoch refuses.
        let epoch = self.host_state.epochs.params.now();
        let mut raw = clap_param_info {
            id: 0,
            flags: 0,
            cookie: ptr::null_mut(),
            name: [0; 256],
            module: [0; 1024],
            min_value: 0.0,
            max_value: 0.0,
            default_value: 0.0,
        };
        // SAFETY: the plugin's own function; `raw` is a writable `clap_param_info`.
        if !unsafe { get(self.view.plugin(), index, &raw mut raw) } {
            return Err(malformed(
                "the plugin has no parameter for an index below its count",
            ));
        }
        Ok((raw, epoch))
    }

    fn decode(&self, raw: &clap_param_info, epoch: u64) -> Result<ParamInfo, Error> {
        let malformed = |what| Error::malformed("read a parameter", what);
        let range = raw.min_value..=raw.max_value;
        let finite = raw.min_value.is_finite() && raw.max_value.is_finite();
        if !finite || !range.contains(&raw.default_value) {
            return Err(malformed(
                "a parameter's range is not finite or its default is outside it",
            ));
        }
        Ok(ParamInfo {
            id: ParamId::new(raw.id),
            flags: ParamInfoFlags::from_bits_retain(raw.flags),
            cookie: (!raw.cookie.is_null())
                .then(|| Cookie::issue(raw.cookie as usize, self.host_state.id, epoch)),
            name: field(&raw.name).ok_or_else(|| malformed("a parameter's name is not UTF-8"))?,
            module: field(&raw.module)
                .ok_or_else(|| malformed("a parameter's module is not UTF-8"))?,
            min_value: raw.min_value,
            max_value: raw.max_value,
            default_value: raw.default_value,
        })
    }

    /// Returns the parameter's current plain value (`[main-thread]`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Refused`] if the plugin answers false (it has no parameter `id`), and
    /// [`ErrorKind::Malformed`] if it has no `get_value`.
    ///
    /// # Examples
    ///
    /// See [`PluginParams`] for an example.
    pub fn value(&self, id: ParamId) -> Result<f64, Error> {
        const OP: &str = "read a parameter's value";
        let get = self
            .view
            .ext()
            .get_value
            .ok_or_else(|| Error::malformed(OP, "the plugin has no get_value"))?;
        let mut value = 0.0;
        // SAFETY: the plugin's own function; `value` is a writable `f64`.
        unsafe { get(self.view.plugin(), id.get(), &raw mut value) }
            .then_some(value)
            .ok_or_else(|| Error::new(ErrorKind::Refused, OP, "the plugin has no value for the id"))
    }

    /// Returns the text the plugin shows for `value`, with its unit (`[main-thread]`).
    ///
    /// The plugin writes into a buffer of [`CLAP_NAME_SIZE`] bytes, the terminating NUL included.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Refused`] if the plugin answers false (no text for the value, or one
    /// that does not fit). Returns [`ErrorKind::Malformed`] if it has no `value_to_text`, writes no
    /// terminating NUL within the buffer, or its text is not UTF-8.
    ///
    /// # Examples
    ///
    /// See [`PluginParams`] for an example, and [`text_to_value`](Self::text_to_value) for the way
    /// back.
    ///
    /// [`CLAP_NAME_SIZE`]: crate::CLAP_NAME_SIZE
    pub fn value_to_text(&self, id: ParamId, value: f64) -> Result<String, Error> {
        const OP: &str = "show a parameter's value";
        let convert = self
            .view
            .ext()
            .value_to_text
            .ok_or_else(|| Error::malformed(OP, "the plugin has no value_to_text"))?;
        let mut out = [0u8; CLAP_NAME_SIZE];
        // SAFETY: the plugin's own function; `out` is writable for the capacity given.
        let done = unsafe {
            convert(
                self.view.plugin(),
                id.get(),
                value,
                out.as_mut_ptr().cast(),
                CLAP_NAME_SIZE as u32,
            )
        };
        if !done {
            return Err(Error::new(
                ErrorKind::Refused,
                OP,
                "the plugin has no text for the value",
            ));
        }
        CStr::from_bytes_until_nul(&out)
            .ok()
            .and_then(|text| text.to_str().ok())
            .map(str::to_owned)
            .ok_or_else(|| Error::malformed(OP, "the plugin's text is not a UTF-8 C string"))
    }

    /// Returns the plain value `text` stands for, as when a user types one in (`[main-thread]`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidInput`], without calling the plugin, if `text` holds a NUL
    /// (CLAP's text is a C string). Returns [`ErrorKind::Refused`] if the plugin cannot read the
    /// text (it answers false), and [`ErrorKind::Malformed`] if it has no `text_to_value`.
    ///
    /// # Examples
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
    /// let params = plugin.params().ok_or("no parameters")?;
    /// let gain = ParamId::new(7);
    /// assert_eq!(params.text_to_value(gain, "0.75 dB")?, 0.75);
    /// assert!(params.text_to_value(gain, "loud").is_err());
    /// # Ok(())
    /// # }
    /// ```
    pub fn text_to_value(&self, id: ParamId, text: &str) -> Result<f64, Error> {
        let text = CString::new(text).map_err(|_| {
            Error::new(
                ErrorKind::InvalidInput,
                "convert parameter text",
                "the text holds a NUL",
            )
        })?;
        let refused = || {
            Error::new(
                ErrorKind::Refused,
                "convert parameter text",
                "the plugin cannot read the text",
            )
        };
        let convert = self.view.ext().text_to_value.ok_or_else(|| {
            Error::malformed("convert parameter text", "the plugin has no text_to_value")
        })?;
        let mut value = 0.0;
        // SAFETY: the plugin's own function; `text` is NUL-terminated and `value` is writable.
        unsafe { convert(self.view.plugin(), id.get(), text.as_ptr(), &raw mut value) }
            .then_some(value)
            .ok_or_else(refused)
    }
}

/// A `flush` that cannot reach the plugin. A macro, so the reason is a literal and the audio
/// thread's error allocates nothing.
macro_rules! no_flush {
    ($kind:expr, $what:literal $(,)?) => {
        static_error!($kind, "flush the parameters", $what)
    };
}

impl PluginParams<'_, Inactive> {
    /// Sends parameter changes to an inactive plugin, outside any block of audio (`[main-thread]`).
    ///
    /// `input` goes in, and what the plugin pushes replaces what is in `output`. The block is
    /// `input`'s: `output` takes events before its frames, in order. An `input` without frames
    /// leaves room for events at time 0. The input's C events are built in adapters reserved when the plugin was made, of the size
    /// [`Host::with_flush_capacity`](crate::Host::with_flush_capacity) gave. What `output` refuses
    /// is counted in [`Counts::flush_events_lost`](crate::Counts::flush_events_lost).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidInput`], without calling the plugin, if the input holds more
    /// events than the flush capacity, raw payloads over its bytes, a raw event of the core space,
    /// a value outside CLAP's range, or a block of more than `u32::MAX` frames. Returns
    /// [`ErrorKind::Malformed`] if the plugin has no `flush`.
    ///
    /// # Examples
    ///
    /// Setting a gain while no audio runs:
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// use tutti_clap::{Event, EventCapacity, OutEvents, ParamValue};
    /// use tutti_clap::tutti_events::{Events, Timed};
    /// use tutti_clap::tutti_param::ParamId;
    /// use tutti_clap::tutti_units::Samples;
    ///
    /// let change = Event::from(ParamValue::new(ParamId::new(7), 0.5));
    /// let items = [Timed::new(Samples::new(0), change)];
    /// let mut out = OutEvents::with_capacity(EventCapacity::new(16, 256));
    ///
    /// let mut params = plugin.params().ok_or("no parameters")?;
    /// params.flush(Events::new(&items, Samples::new(1))?, &mut out)?;
    /// assert!(out.is_empty(), "this plugin sends nothing back");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Setting a parameter and reading it back:
    ///
    /// ```no_run
    /// use tutti_clap::{Event, ParamValue};
    /// use tutti_clap::{Inactive, Plugin};
    /// use tutti_clap::EventCapacity;
    /// use tutti_clap::OutEvents;
    /// use tutti_clap::tutti_events::{Events, Timed};
    /// use tutti_clap::tutti_units::Samples;
    ///
    /// fn demo(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
    ///     let Some(mut params) = plugin.params() else { return Ok(()) };
    ///     let list: Vec<_> = params.iter().collect::<Result<_, _>>()?;
    ///     for info in &list {
    ///         let value = params.value(info.id)?;
    ///         let shown = params.value_to_text(info.id, value).ok();
    ///         println!("{}: {value} ({shown:?})", info.name);
    ///     }
    ///     if let Some(first) = list.first() {
    ///         let set = ParamValue::new(first.id, first.default_value).with_cookie(first.cookie);
    ///         let event = Timed::new(Samples::new(0), Event::from(set));
    ///         let mut out = OutEvents::with_capacity(EventCapacity::new(16, 0));
    ///         params.flush(Events::new(&[event], Samples::new(1)).unwrap(), &mut out)?;
    ///         assert_eq!(params.value(first.id)?, first.default_value);
    ///     }
    ///     Ok(())
    /// }
    /// ```
    pub fn flush(
        &mut self,
        input: Events<'_, Event<'_>>,
        output: &mut OutEvents,
    ) -> Result<(), Error> {
        let Some(flush) = self.view.ext().flush else {
            return Err(no_flush!(ErrorKind::Malformed, "the plugin has no flush"));
        };
        let Flush::Inactive(flusher) = &mut self.flush else {
            return Err(no_flush!(
                ErrorKind::InvalidInput,
                "this view has no flush adapters",
            ));
        };
        flush_inactive(
            self.view.plugin_ptr(),
            flush,
            self.host_state,
            flusher,
            input,
            output,
        )
    }
}

impl PluginParams<'_, Audio> {
    /// Sends parameter changes on the audio thread, outside `process` (`[audio-thread]`).
    ///
    /// `input` goes in, and what the plugin pushes goes into `output`. Nothing is allocated. The
    /// input's C events are built in the activation's scratch, so the limits are
    /// [`activate`](crate::Plugin::activate)'s [`EventCapacity`]; what `output` refuses is counted
    /// in [`ProcessorCounts::events_lost`](crate::ProcessorCounts::events_lost).
    ///
    /// # Errors
    ///
    /// The same kinds as the inactive [`flush`](PluginParams::flush), with the activation's
    /// [`EventCapacity`] as the limit.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// # let (mut plugin, mut processor) = plugin.activate::<f32>(
    /// #     tutti_clap::tutti_units::SampleRate::new(48_000.0).ok_or("rate")?,
    /// #     tutti_clap::tutti_units::Samples::new(1),
    /// #     tutti_clap::tutti_buffers::MaxBlock::new(tutti_clap::tutti_units::Samples::new(256))
    /// #         .ok_or("block")?,
    /// #     tutti_clap::EventCapacity::new(16, 256),
    /// # )?;
    /// use tutti_clap::{EventCapacity, OutEvents};
    /// use tutti_clap::tutti_events::Events;
    ///
    /// let mut out = OutEvents::with_capacity(EventCapacity::new(16, 256)); // before the first block
    /// let (mut audio, _main) = plugin.enter_on_main_thread(&mut processor)?;
    /// let mut params = audio.params().ok_or("no parameters")?;
    /// params.flush(Events::default(), &mut out)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn flush(
        &mut self,
        input: Events<'_, Event<'_>>,
        output: &mut OutEvents,
    ) -> Result<(), Error> {
        let Some(flush) = self.view.ext().flush else {
            return Err(no_flush!(ErrorKind::Malformed, "the plugin has no flush"));
        };
        let Flush::Audio { capacity, state } = &mut self.flush else {
            return Err(no_flush!(
                ErrorKind::InvalidInput,
                "this view has no flush adapters",
            ));
        };
        flush_audio(
            self.view.plugin_ptr(),
            flush,
            self.host_state,
            *capacity,
            state,
            input,
            output,
        )
    }
}
