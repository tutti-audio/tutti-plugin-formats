//! `params.h`: a plugin's parameters, and what it tells the host about them.
//!
//! A CLAP plugin publishes its parameters as a list of [`ParamInfo`] records addressed by a stable
//! [`ParamId`], each with a plain value in `[min_value, max_value]`. The extension has three parts: the
//! reads of the list, of a value and of its text; `flush`, which moves parameter events through a plugin that
//! is not processing; and the notices the plugin sends the host when its list or values change.
//!
//! # Using it
//!
//! 1. [`Plugin::params`](crate::plugin::Plugin::params) gives the view, `None` when the plugin has no
//!    parameters. It exists on an [`Inactive`] plugin and on an [`Active`] one; the audio thread's view
//!    ([`AudioThread::params`](crate::plugin::AudioThread::params)) is the [`Audio`] context.
//! 2. [`iter`](PluginParams::iter) scans the list into owned [`ParamInfo`] copies, in index order. A
//!    parameter that breaks a rule is an `Err` item and the scan goes on. Keep the [`ParamInfo::cookie`] with
//!    the id: a [`ParamValue`](crate::events::ParamValue) sent back with
//!    [`with_cookie`](crate::events::ParamValue::with_cookie) lets the plugin skip its lookup.
//! 3. [`value`](PluginParams::value) reads the plugin's current plain value, and
//!    [`value_to_text`](PluginParams::value_to_text) and [`text_to_value`](PluginParams::text_to_value)
//!    convert between a value and the text the plugin shows for it.
//! 4. A value is written by sending a [`ParamValue`](crate::events::ParamValue) event: with `process` while
//!    the plugin is active, or with `flush` while it is not (or from the audio thread between blocks).
//!
//! The reads are `[main-thread]` and exist on both main-thread contexts. `flush` is
//! `[active ? audio-thread : main-thread]`: the [`Inactive`] view and the [`Audio`] view have it, the
//! [`Active`] main-thread view does not, so a flush of an active plugin from the main thread does not
//! compile.
//!
//! # What the host must do
//!
//! A host that offers [`HostExtensions::PARAMS`](crate::host::HostExtensions::PARAMS) with
//! [`Host::with_extensions`](crate::host::Host::with_extensions) promises the plugin three things:
//!
//! - After [`Notices::params`](crate::host::Notices::params) is not empty (read with
//!   [`Plugin::take_notices`](crate::plugin::Plugin::take_notices)), re-read what it names:
//!   [`ParamRescan::VALUES`] the values, [`ParamRescan::TEXT`] the texts, [`ParamRescan::INFO`] the
//!   [`ParamInfo`] records. [`ParamRescan::ALL`] invalidates everything the app holds, every
//!   [`Cookie`] included: scan the list again and replace the stored cookies. A cookie issued before an
//!   `ALL` is passed to the plugin as null, which is always safe, so a stale one costs a lookup and
//!   nothing else.
//! - Clear what a [`HostEvent::ParamsClear`](crate::host::HostEvent::ParamsClear) names (the automation or
//!   the modulation the app holds for the parameter), read with
//!   [`Plugin::host_events`](crate::plugin::Plugin::host_events).
//! - Schedule a flush after [`Requests::PARAMS_FLUSH`](crate::host::Requests::PARAMS_FLUSH): call `flush`
//!   on the plugin's parameters while it is inactive, or run `process` while it is active, so the events the
//!   plugin wants to push reach the app.
//!
//! The events a flush produces land in the caller's [`OutEvents`]; what `output` refuses is counted in
//! [`Counts::flush_events_lost`](crate::plugin::Counts::flush_events_lost) (inactive) or
//! [`ProcessorCounts::events_lost`](crate::plugin::ProcessorCounts::events_lost) (audio).
//!
//! # Errors
//!
//! [`ErrorKind::Malformed`] is the plugin's fault: a scan item whose record breaks a params.h rule, or a
//! `flush` the plugin has no function for. [`ErrorKind::InvalidInput`] is the caller's: a NUL in text, or
//! an input event the binding cannot encode (too many events for the flush capacity, a raw event of the
//! core space, a value outside CLAP's range).
//!
//! # Examples
//!
//! Scan the parameters, read each value and its text, then set one through an inactive flush:
//!
//! ```no_run
//! use tutti_clap::events::{Event, EventBody, ParamValue};
//! use tutti_clap::plugin::{Inactive, Plugin};
//! use tutti_clap::events::EventCapacity;
//! use tutti_clap::process::OutEvents;
//! use tutti_clap::tutti_events::{Events, Timed};
//! use tutti_clap::tutti_units::Samples;
//!
//! fn demo(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
//!     let Some(mut params) = plugin.params() else { return Ok(()) };
//!     let list: Vec<_> = params.iter().collect::<Result<_, _>>()?;
//!     let mut text = [0u8; 64];
//!     for info in &list {
//!         if let Some(value) = params.value(info.id) {
//!             let shown = params.value_to_text(info.id, value, &mut text);
//!             println!("{}: {value} ({shown:?})", info.name);
//!         }
//!     }
//!     if let Some(first) = list.first() {
//!         let set = ParamValue::new(first.id, first.default_value).with_cookie(first.cookie);
//!         let event = Timed::new(Samples::new(0), Event::new(EventBody::ParamValue(set)));
//!         let mut out = OutEvents::with_capacity(EventCapacity::new(16, 0));
//!         params.flush(Events::new(&[event], Samples::new(1)).unwrap(), &mut out)?;
//!         assert_eq!(params.value(first.id), Some(first.default_value));
//!     }
//!     Ok(())
//! }
//! ```
//!
//! [`Active`]: crate::plugin::Active
//! [`Cookie`]: crate::events::Cookie
//! [`EventCapacity`]: crate::events::EventCapacity
//! [`OutEvents`]: crate::process::OutEvents
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed
//! [`ErrorKind::InvalidInput`]: crate::ErrorKind::InvalidInput

use std::ffi::CString;
use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::ptr;

use bitflags::bitflags;
use clap_sys::ext::params::{
    CLAP_EXT_PARAMS, CLAP_PARAM_CLEAR_ALL, CLAP_PARAM_CLEAR_AUTOMATIONS,
    CLAP_PARAM_CLEAR_MODULATIONS, CLAP_PARAM_IS_AUTOMATABLE, CLAP_PARAM_IS_AUTOMATABLE_PER_CHANNEL,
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
use tutti_units::ParamId;

use crate::error::{Error, ErrorKind};
use crate::events::{Cookie, Event, EventCapacity};
use crate::ext::{View, Walk, field};
use crate::plugin::{Audio, Inactive, Main, PluginPtr, RoleState};
use crate::process::{Flusher, OutEvents, flush_audio, flush_inactive};
use crate::shared::Shared;

bitflags! {
    /// A parameter's flags (`clap_param_info_flags`).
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
    /// What a plugin asks the host to rescan (`clap_host_params::rescan`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct ParamRescan: u32 {
        /// The values changed (a preset was loaded); they are not automation.
        const VALUES = CLAP_PARAM_RESCAN_VALUES;
        /// The value-to-text conversion changed.
        const TEXT = CLAP_PARAM_RESCAN_TEXT;
        /// The info changed: a name, a module, or the periodic or hidden flag.
        const INFO = CLAP_PARAM_RESCAN_INFO;
        /// Everything the host knows about parameters is invalid, cookies included (the plugin is not
        /// active). The binding then passes the cookies it issued earlier as null.
        const ALL = CLAP_PARAM_RESCAN_ALL;
    }
}

bitflags! {
    /// What a plugin asks the host to clear for a parameter (`clap_host_params::clear`).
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

/// One parameter (`clap_param_info`).
///
/// The binding checks what it needs to be safe: the values are finite and the default is within
/// `[min_value, max_value]`. It passes the rest of what params.h says through as the plugin declared it,
/// without checking: that `IS_ENUM` implies `IS_STEPPED`, that `IS_BYPASS` is stepped from 0 to 1 and that a
/// plugin has at most one bypass parameter. An app that relies on them checks them.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParamInfo {
    /// The parameter's stable id.
    pub id: ParamId,
    /// The parameter's flags.
    pub flags: ParamInfoFlags,
    /// The plugin's cookie for the parameter, valid for the activation epoch it was issued in: it goes back
    /// to the plugin as null after a [`ParamRescan::ALL`] and for any other plugin. It is not serialized and
    /// deserializes as `None`.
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
    /// A parameter `id` called `name`, with no flags and no module, over `min_value..=max_value` and
    /// starting at `default_value`. It has no cookie: only a plugin issues one.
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

    /// The parameter with `flags`.
    #[must_use]
    pub fn with_flags(mut self, flags: ParamInfoFlags) -> Self {
        self.flags = flags;
        self
    }

    /// The parameter in the `/`-separated `module` path.
    #[must_use]
    pub fn with_module(mut self, module: impl Into<String>) -> Self {
        self.module = module.into();
        self
    }
}

pub(crate) enum Flush<'a> {
    /// A context with no `flush` (an active plugin on the main thread).
    None,
    Inactive(&'a mut Flusher),
    Audio {
        capacity: EventCapacity,
        state: &'a mut RoleState,
    },
}

/// A plugin's parameters (`clap_plugin_params`): the view [`Plugin::params`](crate::plugin::Plugin::params)
/// and [`AudioThread::params`](crate::plugin::AudioThread::params) give. The module docs are the guide.
///
/// The reads are `[main-thread]`. `flush` is `[active ? audio-thread : main-thread]`: it exists on the view of
/// an [`Inactive`] plugin and on the [`Audio`] view of an activation.
///
/// # Examples
///
/// An active plugin's `flush` is the audio thread's, so the main-thread view has none:
///
/// ```compile_fail,E0599
/// # use tutti_clap::plugin::{Active, Plugin};
/// # use tutti_clap::process::OutEvents;
/// # use tutti_events::Events;
/// fn flush(plugin: &mut Plugin<Active>, out: &mut OutEvents) {
///     let _ = plugin.params().unwrap().flush(Events::default(), out);
/// }
/// ```
///
/// ```no_run
/// # use tutti_clap::plugin::{Inactive, Plugin};
/// fn names(plugin: &mut Plugin<Inactive>) -> Vec<String> {
///     let Some(params) = plugin.params() else { return Vec::new() };
///     params.iter().filter_map(Result::ok).map(|p| p.name).collect()
/// }
/// # let _ = names;
/// ```
pub struct PluginParams<'a, C> {
    view: View<'a, clap_plugin_params>,
    shared: &'a Shared,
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

/// The parameters of a [`PluginParams`] view: see [`PluginParams::iter`].
pub struct ParamInfos<'v, 'a, C>(Walk<'v, PluginParams<'a, C>>);

impl<C> Clone for ParamInfos<'_, '_, C> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<C> fmt::Debug for ParamInfos<'_, '_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ParamInfos").field(&self.0).finish()
    }
}

impl<C: Main> Iterator for ParamInfos<'_, '_, C> {
    type Item = Result<ParamInfo, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let (view, index) = self.0.step()?;
        Some(view.read(index))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.hint()
    }
}

impl<C: Main> ExactSizeIterator for ParamInfos<'_, '_, C> {}

impl<C: Main> FusedIterator for ParamInfos<'_, '_, C> {}

impl<'a, C> PluginParams<'a, C> {
    pub(crate) fn new(plugin: PluginPtr, shared: &'a Shared, flush: Flush<'a>) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_PARAMS])?,
            shared,
            flush,
            _context: PhantomData,
        })
    }
}

impl<'a, C: Main> PluginParams<'a, C> {
    /// The parameters in index order (`[main-thread]`), as owned copies.
    ///
    /// The iterator knows its length (CLAP's `count`, read once; 0 when the plugin has no `count`), is
    /// fused and clones. A parameter that breaks a rule does not end the walk: the next one is read.
    ///
    /// # Errors
    ///
    /// An item is an [`ErrorKind::Malformed`] error when the plugin has no `get_info` or answers false for
    /// an index below its count, a `min_value`, `max_value` or `default_value` is not finite, the default
    /// is outside `[min_value, max_value]`, or the name or module is not UTF-8.
    #[must_use]
    pub fn iter(&self) -> ParamInfos<'_, 'a, C> {
        let len = self.view.ext().count.map_or(0, |count| {
            // SAFETY: the plugin's own function, with its pointer, on the main thread.
            unsafe { count(self.view.plugin()) }
        });
        ParamInfos(Walk::new(self, len))
    }

    fn read(&self, index: u32) -> Result<ParamInfo, Error> {
        let malformed = |what| Error::malformed("read a parameter", what);
        let get =
            self.view.ext().get_info.ok_or_else(|| {
                malformed("the plugin has no get_info for an index below its count")
            })?;
        // Read before the plugin is called: a rescan(ALL) that lands during the call leaves this cookie of the
        // epoch it was asked in, which the new epoch refuses.
        let epoch = self.shared.param_epoch();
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
                .then(|| Cookie::issue(raw.cookie as usize, self.shared.id, epoch)),
            name: field(&raw.name).ok_or_else(|| malformed("a parameter's name is not UTF-8"))?,
            module: field(&raw.module)
                .ok_or_else(|| malformed("a parameter's module is not UTF-8"))?,
            min_value: raw.min_value,
            max_value: raw.max_value,
            default_value: raw.default_value,
        })
    }

    /// The parameter's current plain value (`[main-thread]`); `None` when the plugin has no `get_value` or
    /// answers false for `id` (no such parameter).
    #[must_use]
    pub fn value(&self, id: ParamId) -> Option<f64> {
        let get = self.view.ext().get_value?;
        let mut value = 0.0;
        // SAFETY: the plugin's own function; `value` is a writable `f64`.
        unsafe { get(self.view.plugin(), id.get(), &raw mut value) }.then_some(value)
    }

    /// The text the plugin shows for `value` (`[main-thread]`), written into `out`.
    ///
    /// The text borrows `out`, which is its capacity: a text that does not fit is the plugin's refusal.
    /// `None` when the plugin has no text for it, `out` is empty, the plugin wrote no terminating NUL within
    /// `out`, or the text is not UTF-8.
    #[must_use]
    pub fn value_to_text<'o>(&self, id: ParamId, value: f64, out: &'o mut [u8]) -> Option<&'o str> {
        let convert = self.view.ext().value_to_text?;
        let first = out.first_mut()?;
        *first = 0;
        let capacity = u32::try_from(out.len()).unwrap_or(u32::MAX);
        // SAFETY: the plugin's own function; `out` is writable for `capacity` bytes.
        let done = unsafe {
            convert(
                self.view.plugin(),
                id.get(),
                value,
                out.as_mut_ptr().cast(),
                capacity,
            )
        };
        if !done {
            return None;
        }
        let written: &'o [u8] = out;
        let end = written.iter().position(|&b| b == 0)?;
        std::str::from_utf8(&written[..end]).ok()
    }

    /// The plain value `text` stands for (`[main-thread]`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, when `text` holds a NUL (CLAP's text is a C
    /// string); [`ErrorKind::Refused`] when the plugin cannot read the text (it answers false);
    /// [`ErrorKind::Malformed`] when it has no `text_to_value`.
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

fn no_flush(kind: ErrorKind, what: &'static str) -> Error {
    Error::new(kind, "flush the parameters", what)
}

impl PluginParams<'_, Inactive> {
    /// Flushes parameter changes through an inactive plugin (`[main-thread]`): `input` goes in, and what the
    /// plugin pushes goes into `output`.
    ///
    /// The block is `input`'s: `output` takes events before its frames, in order. The input's C events are
    /// built in adapters reserved when the plugin was made, of the size
    /// [`Host::with_flush_capacity`](crate::host::Host::with_flush_capacity) gave. What `output` refuses is counted in
    /// [`Counts::flush_events_lost`](crate::plugin::Counts::flush_events_lost).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, when the input holds more events than the
    /// flush capacity, raw payloads over its bytes, a raw event of the core space, a value outside CLAP's
    /// range, or a block of more than `u32::MAX` frames; [`ErrorKind::Malformed`] when the plugin has no
    /// `flush`.
    pub fn flush(
        &mut self,
        input: Events<'_, Event<'_>>,
        output: &mut OutEvents,
    ) -> Result<(), Error> {
        let Some(flush) = self.view.ext().flush else {
            return Err(no_flush(ErrorKind::Malformed, "the plugin has no flush"));
        };
        let Flush::Inactive(flusher) = &mut self.flush else {
            return Err(no_flush(
                ErrorKind::InvalidInput,
                "this view has no flush adapters",
            ));
        };
        flush_inactive(
            self.view.plugin_ptr(),
            flush,
            self.shared,
            flusher,
            input,
            output,
        )
    }
}

impl PluginParams<'_, Audio> {
    /// Flushes parameter changes on the audio thread (`[audio-thread]`): `input` goes in, and what the
    /// plugin pushes goes into `output`. Nothing is allocated.
    ///
    /// The input's C events are built in the activation's scratch, so the limits are
    /// [`activate`](crate::plugin::Plugin::activate)'s [`EventCapacity`]; what `output` refuses is counted in
    /// [`ProcessorCounts::events_lost`](crate::plugin::ProcessorCounts::events_lost).
    ///
    /// # Errors
    ///
    /// The same kinds as the inactive [`flush`](PluginParams::flush), with the activation's
    /// [`EventCapacity`] as the limit.
    pub fn flush(
        &mut self,
        input: Events<'_, Event<'_>>,
        output: &mut OutEvents,
    ) -> Result<(), Error> {
        let Some(flush) = self.view.ext().flush else {
            return Err(no_flush(ErrorKind::Malformed, "the plugin has no flush"));
        };
        let Flush::Audio { capacity, state } = &mut self.flush else {
            return Err(no_flush(
                ErrorKind::InvalidInput,
                "this view has no flush adapters",
            ));
        };
        flush_audio(
            self.view.plugin_ptr(),
            flush,
            self.shared,
            *capacity,
            state,
            input,
            output,
        )
    }
}
