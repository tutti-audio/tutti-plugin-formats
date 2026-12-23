use std::any::Any;
use std::cell::Ref;
use std::ffi::{CStr, c_char, c_void};
use std::fmt;
use std::marker::PhantomData;
use std::mem::ManuallyDrop;
#[cfg(unix)]
use std::os::fd::RawFd;
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use clap_sys::ext::audio_ports::{
    CLAP_AUDIO_PORT_SUPPORTS_64BITS, CLAP_EXT_AUDIO_PORTS, clap_audio_port_info,
    clap_plugin_audio_ports,
};
use clap_sys::factory::plugin_factory::clap_plugin_factory;
use clap_sys::id::CLAP_INVALID_ID;
use clap_sys::plugin::{clap_plugin, clap_plugin_descriptor};
use std::sync::MutexGuard;
use std::sync::OnceLock;
use tutti_buffers::MaxBlock;
use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::MainThreadCell;
use tutti_rt_metrics::{Counter, CounterWriter};
use tutti_rt_scope::ControlDrop;
use tutti_units::Samples;
use tutti_units::{Losses, SampleRate};
use web_time::Instant;

use crate::callbacks::{HostHandle, MainState};
use crate::entry::Entry;
use crate::error::{Error, ErrorKind, Failed, static_error};
use crate::events::EventCapacity;
use crate::ext::Extensions;
use crate::ext::MAX_ITEMS;
use crate::ext::ambisonic::PluginAmbisonic;
use crate::ext::audio_ports::Direction;
use crate::ext::audio_ports::PluginAudioPorts;
use crate::ext::audio_ports_activation::{PluginAudioPortsActivation, Record};
use crate::ext::audio_ports_config::{PluginAudioPortsConfig, PluginAudioPortsConfigInfo};
use crate::ext::configurable_audio_ports::PluginConfigurableAudioPorts;
use crate::ext::context_menu::PluginContextMenu;
use crate::ext::gui::{GuiSlot, PluginGui};
use crate::ext::latency::PluginLatency;
use crate::ext::note_name::PluginNoteName;
use crate::ext::note_ports::PluginNotePorts;
use crate::ext::param_indication::PluginParamIndication;
use crate::ext::params::{Flush, PluginParams};
#[cfg(unix)]
use crate::ext::posix_fd_support::{Fds, PluginPosixFdSupport, PosixFdFlags};
use crate::ext::preset_load::PluginPresetLoad;
use crate::ext::remote_controls::PluginRemoteControls;
use crate::ext::render::PluginRender;
use crate::ext::state::PluginState;
use crate::ext::state_context::PluginStateContext;
use crate::ext::surround::PluginSurround;
use crate::ext::tail::PluginTail;
use crate::ext::timer_support::{PluginTimerSupport, Timers};
use crate::ext::track_info::{PluginTrackInfo, TrackInfo};
use crate::ext::voice_info::PluginVoiceInfo;
use crate::host::{Host, HostEvent, MAX_LOG_CAPACITY, Notices, PluginLog};
use crate::host_state::HostState;
use crate::id::Id;
use crate::logs::Logs;
use crate::port_activation::ActiveFlags;
use crate::process::{Flusher, Scratch, run_process};
use crate::version::Version;
use tutti_buffers::{Float, FloatWidth};

/// Names one plugin instance in what the plugin told the host and in the host traits' calls.
///
/// An id is unique in the process and never reused. [`Plugin::id`] gives it; a
/// [`Host::with_notify`](Host::with_notify) wake and the host traits receive it, so one callback
/// can serve several plugins.
///
/// # Examples
///
/// ```
/// use std::collections::HashMap;
/// use tutti_clap::{Inactive, InstanceId, Plugin};
///
/// // The app keys its per-plugin state by the id a wake or a host trait names.
/// fn track(plugins: &[Plugin<Inactive>]) -> HashMap<InstanceId, String> {
///     plugins.iter().map(|p| (p.id(), p.descriptor().name.clone())).collect()
/// }
/// # let _ = track;
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InstanceId(u64);

impl fmt::Display for InstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl InstanceId {
    /// A new id, unique in this process.
    pub(crate) fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// The id as a number.
    #[must_use]
    pub fn get(self) -> u64 {
        self.0
    }
}

/// A plugin's description (`clap_plugin_descriptor`), an owned copy.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Descriptor {
    /// The CLAP version the plugin was built against.
    pub clap_version: Version,
    /// The plugin's unique id, a reverse domain name.
    pub id: String,
    /// The plugin's name.
    pub name: String,
    /// The vendor, if the plugin gives one.
    pub vendor: Option<String>,
    /// The plugin's web page.
    pub url: Option<String>,
    /// The manual's URL.
    pub manual_url: Option<String>,
    /// The support page's URL.
    pub support_url: Option<String>,
    /// The plugin's version text.
    pub version: Option<String>,
    /// A short description.
    pub description: Option<String>,
    /// The feature strings; the [`plugin_features`](#plugin-features) consts compare against them.
    pub features: Vec<String>,
}

impl Descriptor {
    /// Whether the plugin lists the feature `name`, compared exactly.
    ///
    /// ```no_run
    /// use tutti_clap::{Entry, plugin_feature};
    ///
    /// # fn demo() -> Result<(), Box<dyn std::error::Error>> {
    /// let entry = Entry::open("/usr/lib/clap/example.clap")?;
    /// let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// let effects = factory
    ///     .descriptors()
    ///     .filter_map(Result::ok)
    ///     .filter(|d| d.has_feature(plugin_feature::AUDIO_EFFECT));
    /// # let _ = effects;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn has_feature(&self, name: &str) -> bool {
        self.features.iter().any(|f| f == name)
    }
}

impl fmt::Display for Descriptor {
    /// `name (id) version`, or `name (id)` when the plugin gave no version: what a host prints first.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.name, self.id)?;
        match &self.version {
            Some(version) => write!(f, " {version}"),
            None => Ok(()),
        }
    }
}

fn utf8_error(source: std::str::Utf8Error) -> Error {
    Error::with_source(
        ErrorKind::Malformed,
        "read a descriptor",
        "a descriptor string is not UTF-8",
        source,
    )
}

/// # Safety
///
/// `s` is null or a NUL-terminated string valid for the call.
unsafe fn optional(s: *const c_char) -> Result<Option<String>, Error> {
    if s.is_null() {
        return Ok(None);
    }
    // SAFETY: the caller's contract.
    let text = unsafe { CStr::from_ptr(s) };
    text.to_str()
        .map(|t| Some(t.to_owned()))
        .map_err(utf8_error)
}

/// Whether a descriptor of `factory` has the id `id`. The ids are compared as bytes, so a descriptor that
/// [`read_descriptor`] refuses still counts.
///
/// # Safety
///
/// `factory` is a plugin factory of a loaded library.
unsafe fn has_plugin(factory: NonNull<clap_plugin_factory>, id: &CStr) -> bool {
    // SAFETY: the caller's contract.
    let vtable = unsafe { factory.as_ref() };
    let (Some(count), Some(get)) = (vtable.get_plugin_count, vtable.get_plugin_descriptor) else {
        return false;
    };
    // SAFETY: the factory's own functions with its own pointer; CLAP makes them thread-safe.
    let count = unsafe { count(factory.as_ptr()) };
    // A count above what a host lists is as broken as a factory with no count: it lists nothing.
    count <= MAX_ITEMS
        && (0..count).any(|index| {
            // SAFETY: as above; the descriptor is null or a static of the library.
            let descriptor = unsafe { get(factory.as_ptr(), index).as_ref() };
            descriptor.is_some_and(|d| {
                // SAFETY: a descriptor's id is null or a NUL-terminated static of the library.
                !d.id.is_null() && unsafe { CStr::from_ptr(d.id) } == id
            })
        })
}

/// # Safety
///
/// `d` is null or a descriptor whose strings are valid for the call.
pub(crate) unsafe fn read_descriptor(
    d: *const clap_plugin_descriptor,
) -> Result<Option<Descriptor>, Error> {
    // SAFETY: the caller's contract.
    let Some(d) = (unsafe { d.as_ref() }) else {
        return Ok(None);
    };
    let missing = || {
        Error::new(
            ErrorKind::Malformed,
            "read a descriptor",
            "a descriptor has no id or name",
        )
    };
    let version = Version::from_raw(d.clap_version);
    if !version.is_compatible() {
        return Err(Error::incompatible(
            "read a descriptor",
            "a descriptor's clap_version is not compatible",
            version,
        ));
    }
    // SAFETY: the caller's contract covers every string of the descriptor.
    unsafe {
        let mut features = Vec::new();
        if !d.features.is_null() {
            let mut at = d.features;
            while !(*at).is_null() {
                features.push(optional(*at)?.unwrap_or_default());
                at = at.add(1);
            }
        }
        // plugin.h calls `id` and `name` mandatory: a blank one is as good as none.
        let mandatory = |s| {
            optional(s)?
                .filter(|text| !text.trim().is_empty())
                .ok_or_else(missing)
        };
        Ok(Some(Descriptor {
            clap_version: version,
            id: mandatory(d.id)?,
            name: mandatory(d.name)?,
            vendor: optional(d.vendor)?,
            url: optional(d.url)?,
            manual_url: optional(d.manual_url)?,
            support_url: optional(d.support_url)?,
            version: optional(d.version)?,
            description: optional(d.description)?,
            features,
        }))
    }
}

mod sealed {
    pub trait Sealed {}
}

/// A state a [`Plugin`] is in: [`Inactive`] or [`Active`], and with the `unstable-drafts` feature
/// `Activating` and `Deactivating`.
pub trait State: sealed::Sealed {}

/// A state a [`Plugin`] has on the main thread with its calls available: [`Inactive`] or [`Active`].
pub trait Main: State {}

/// The state of a plugin that is not activated: CLAP's `[main-thread & !active]` calls exist here.
#[derive(Debug)]
pub struct Inactive;
/// The state of an activated plugin: CLAP's `[main-thread & active]` calls exist here.
#[derive(Debug)]
pub struct Active;
/// The audio-thread context of an extension view: the type parameter of the views that exist on the audio
/// thread (a view's methods exist for the contexts CLAP's thread annotations allow).
#[derive(Debug)]
pub struct Audio;
/// The state of a plugin whose activation runs on a background thread
/// ([`Plugin::activate_in_background`]): none of the calls that need it inactive or active exist.
#[cfg(feature = "unstable-drafts")]
#[derive(Debug)]
pub struct Activating;
/// The state of an active plugin whose deactivation runs on a background thread
/// ([`Plugin::deactivate_in_background`]).
#[cfg(feature = "unstable-drafts")]
#[derive(Debug)]
pub struct Deactivating;

impl sealed::Sealed for Inactive {}
impl sealed::Sealed for Active {}
impl State for Inactive {}
impl State for Active {}
impl Main for Inactive {}
impl Main for Active {}
#[cfg(feature = "unstable-drafts")]
impl sealed::Sealed for Activating {}
#[cfg(feature = "unstable-drafts")]
impl sealed::Sealed for Deactivating {}
#[cfg(feature = "unstable-drafts")]
impl State for Activating {}
#[cfg(feature = "unstable-drafts")]
impl State for Deactivating {}

/// A `clap_plugin` the typestate lets one thread at a time call.
#[derive(Clone, Copy)]
pub(crate) struct PluginPtr(pub(crate) NonNull<clap_plugin>);

// SAFETY: the pointer is only called through the rules of CLAP's thread annotations, which the `Plugin`
// (main thread) and the audio-thread role (one holder at a time) enforce; the plugin is trusted to follow
// CLAP.
unsafe impl Send for PluginPtr {}
// SAFETY: as above; `get_extension` is the one call CLAP allows from any thread.
unsafe impl Sync for PluginPtr {}

impl PluginPtr {
    pub(crate) fn get(&self) -> &clap_plugin {
        // SAFETY: the plugin is live until `destroy`, which runs after every holder of a `PluginPtr`
        // has stopped calling (the role is `gone`).
        unsafe { self.0.as_ref() }
    }
}

/// One declared audio port.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PortDecl {
    pub(crate) id: u32,
    pub(crate) channels: u32,
    pub(crate) supports_64: bool,
    pub(crate) pair: u32,
    /// Where the port's channel pointers start in the scratch table.
    pub(crate) offset: usize,
}

/// The audio ports a plugin declared when it was activated.
#[derive(Debug, Default)]
pub(crate) struct PortLayout {
    pub(crate) inputs: Vec<PortDecl>,
    pub(crate) outputs: Vec<PortDecl>,
}

impl PortLayout {
    pub(crate) fn ports(&self, direction: Direction) -> &[PortDecl] {
        if direction.is_input() {
            &self.inputs
        } else {
            &self.outputs
        }
    }
}

fn read_layout(plugin: &clap_plugin) -> Result<PortLayout, &'static str> {
    let Some(get_extension) = plugin.get_extension else {
        return Ok(PortLayout::default());
    };
    let plugin_ptr: *const clap_plugin = plugin;
    // SAFETY: `get_extension` is the plugin's, called with its own pointer and a NUL-terminated id.
    let ext = unsafe { get_extension(plugin_ptr, CLAP_EXT_AUDIO_PORTS.as_ptr()) }
        .cast::<clap_plugin_audio_ports>();
    // SAFETY: a non-null extension pointer is a `clap_plugin_audio_ports` the plugin keeps.
    let Some(ports) = (unsafe { ext.as_ref() }) else {
        return Ok(PortLayout::default());
    };
    let (Some(count), Some(get)) = (ports.count, ports.get) else {
        return Err("the plugin's audio-ports extension is incomplete");
    };
    let mut offset = 0usize;
    let mut read = |is_input: bool| -> Result<Vec<PortDecl>, &'static str> {
        // SAFETY: the plugin's own function, called as CLAP's audio-ports.h says.
        let n = unsafe { count(plugin_ptr, is_input) };
        if n > MAX_ITEMS {
            return Err("the plugin declares more audio ports than a host lists");
        }
        let mut decls = Vec::new();
        decls
            .try_reserve_exact(n as usize)
            .map_err(|_| "the plugin declares more audio ports than memory holds")?;
        for index in 0..n {
            let mut info = clap_audio_port_info {
                id: 0,
                name: [0; 256],
                flags: 0,
                channel_count: 0,
                port_type: ptr::null(),
                in_place_pair: CLAP_INVALID_ID,
            };
            // SAFETY: as above; `info` is a writable `clap_audio_port_info`.
            if !unsafe { get(plugin_ptr, index, is_input, &raw mut info) } {
                return Err("the plugin refused to describe a port it counted");
            }
            if tutti_buffers::ChannelCount::try_from(info.channel_count).is_err() {
                return Err("a port declares more channels than a buffer holds");
            }
            decls.push(PortDecl {
                id: info.id,
                channels: info.channel_count,
                supports_64: info.flags & CLAP_AUDIO_PORT_SUPPORTS_64BITS != 0,
                pair: info.in_place_pair,
                offset,
            });
            offset = offset
                .checked_add(info.channel_count as usize)
                .ok_or("the ports declare too many channels")?;
        }
        Ok(decls)
    };
    // Outputs first: their tables come first in the scratch.
    let outputs = read(false)?;
    let inputs = read(true)?;
    Ok(PortLayout { inputs, outputs })
}

/// The audio-thread role's state, behind the role's lock.
pub(crate) struct RoleState {
    pub(crate) gone: bool,
    pub(crate) processing: bool,
    /// The least steady time the next block may set.
    pub(crate) next_steady: Option<u64>,
    pub(crate) scratch: Scratch,
    pub(crate) ports: ActiveFlags,
    pub(crate) refused: CounterWriter<Losses>,
}

/// One activation's audio-thread role.
pub(crate) struct Role {
    pub(crate) plugin: PluginPtr,
    extensions: Extensions,
    pub(crate) host_state: Arc<HostState>,
    pub(crate) layout: PortLayout,
    pub(crate) min_frames: u32,
    pub(crate) max_frames: u32,
    pub(crate) capacity: EventCapacity,
    /// What `audio_ports_activation.can_activate_while_processing` answered at activation.
    pub(crate) can_activate_while_processing: bool,
    /// Whether the activation is for 64-bit blocks: every active port takes them.
    pub(crate) f64: bool,
    pub(crate) span: Span,
    pub(crate) state: Mutex<RoleState>,
    /// A plugin dropped on its own thread while that thread holds the role through `enter_on_main_thread`, until the
    /// `AudioThread` that holds it ends.
    parked: MainThreadCell<Box<Inner>>,
}

/// What an activation needs besides the plugin's own `activate`, prepared on the main thread: the ports the
/// plugin declared, the scratch `process` runs in, and what the activation will be.
pub(crate) struct Ready {
    layout: PortLayout,
    scratch: Scratch,
    ports: ActiveFlags,
    f64: bool,
    can_activate_while_processing: bool,
    min: u32,
    max: u32,
    capacity: EventCapacity,
}

/// The frame counts of an activation, or why they are not CLAP's (plugin.h:61-67).
fn frame_counts(min_frames: Samples, max_frames: MaxBlock) -> Result<(usize, usize), &'static str> {
    let limit = i32::MAX as usize;
    let (min, max) = (min_frames.get(), max_frames.get());
    if min == 0 || min > limit {
        Err("min_frames is outside 1..=i32::MAX")
    } else if max > limit {
        Err("max_frames is above i32::MAX")
    } else if min > max {
        Err("min_frames is above max_frames")
    } else {
        Ok((min, max))
    }
}

struct Inner {
    plugin: PluginPtr,
    extensions: Extensions,
    descriptor: Descriptor,
    host_state: Arc<HostState>,
    /// What the plugin logged and the app has not taken. [`Plugin::close`] reads it after the teardown.
    logs: Arc<Logs>,
    role: Option<Arc<Role>>,
    /// The adapters of a `flush` on the inactive plugin, and what it refused.
    flusher: Flusher,
    flush_refused: Counter<Losses>,
    /// The gui, if one was created, and the window the plugin was given.
    gui: GuiSlot,
    /// The background job of the transition the plugin is in, if it is in one.
    #[cfg(feature = "unstable-drafts")]
    transition: Option<Arc<crate::ext::background_progress::Job>>,
    /// The value the app keeps with the plugin (`Plugin::keep_until_destroyed`): dropped after `destroy`, before the
    /// host block and the entry.
    kept: Option<Box<dyn Any + Send>>,
    // Dropped after `destroy`: the plugin may call the host until then, and the host's library must stay
    // loaded until the plugin is gone.
    host: HostHandle,
    entry: Entry,
}

/// A plugin instance on the main thread, in the state `S`.
///
/// It is `!Send`: a plugin's main-thread calls stay on the thread of its [`Host`]. Every method that can make
/// the plugin run code takes `&mut self` (or `self`), because the plugin may call back into the host's
/// main-thread tables during any call into it.
///
/// Dropping it runs CLAP's order: a background job (with the `unstable-drafts` feature) is canceled and
/// settled, the gui is destroyed, the plugin is deactivated if it is active, then `destroy`, then the
/// [kept value](Plugin::keep_until_destroyed) is dropped, then the host block and the library keep. The drop of an
/// active plugin waits for a block another thread is processing. [`close`](Self::close) is the call that
/// never waits.
///
/// A thread that is both the plugin's main thread and its audio thread (an offline bounce) takes the role
/// with [`enter_on_main_thread`](Plugin::enter_on_main_thread), whose [`AudioThread`] keeps the plugin mutably borrowed: the
/// borrow keeps it from being dropped or moved by name. A plugin swapped out of the returned `&mut Plugin`
/// (`mem::replace`, `mem::swap`) and dropped while the role is held is torn down when the role ends.
///
/// ```compile_fail,E0505
/// use tutti_clap::{Active, Plugin, Processor};
///
/// fn drop_while_held(mut plugin: Plugin<Active>, mut processor: Processor) {
///     let (audio, _plugin) = plugin.enter_on_main_thread(&mut processor).unwrap();
///     drop(plugin); // error[E0505]: the `AudioThread` keeps the plugin borrowed
///     drop(audio);
/// }
/// ```
///
/// Letting go of the returned `&mut Plugin` early does not free the plugin:
///
/// ```compile_fail,E0505
/// use tutti_clap::{Active, Plugin, Processor};
///
/// fn drop_after_the_half_is_dropped(mut plugin: Plugin<Active>, mut processor: Processor) {
///     let (audio, half) = plugin.enter_on_main_thread(&mut processor).unwrap();
///     let _ = half;
///     drop(plugin); // error[E0505]: the `AudioThread` still lives
///     drop(audio);
/// }
/// ```
///
/// ```compile_fail,E0505
/// use tutti_clap::{Active, Plugin, Processor};
///
/// fn close_while_held(mut plugin: Plugin<Active>, mut processor: Processor) {
///     let (audio, _plugin) = plugin.enter_on_main_thread(&mut processor).unwrap();
///     let _ = plugin.close(); // error[E0505]
///     drop(audio);
/// }
/// ```
///
/// ```compile_fail,E0505
/// use tutti_clap::{Active, Plugin, Processor};
///
/// fn move_while_held(mut plugin: Plugin<Active>, mut processor: Processor) {
///     let (audio, _plugin) = plugin.enter_on_main_thread(&mut processor).unwrap();
///     let moved = plugin; // error[E0505]
///     drop(audio);
///     drop(moved);
/// }
/// ```
///
/// # Panics
///
/// Never. A plugin dropped on the thread that holds the role through [`enter_on_main_thread`](Plugin::enter_on_main_thread) (one
/// taken out of the returned `&mut Plugin`) is not torn down there: it waits, and the [`AudioThread`]'s drop
/// stops processing if it was started, deactivates and destroys it in the usual order, on this thread. If
/// that [`AudioThread`] was forgotten with `mem::forget`, the plugin is leaked (destroying it under a role
/// that is still held would be a use after free), silently: [`close`](Self::close) is the call that reports a
/// held role. Another thread's forgotten [`AudioThread`] leaves the role held for good, and the drop
/// waits for it as it waits for a block in flight, so use [`close`](Self::close) where an
/// [`AudioThread`] may have leaked.
///
/// # Examples
///
/// Moving through the states, and giving a refused step's plugin back:
///
/// ```
/// use tutti_clap::{Inactive, Plugin};
/// use tutti_clap::EventCapacity;
/// use tutti_clap::tutti_buffers::MaxBlock;
/// use tutti_clap::tutti_units::{SampleRate, Samples};
///
/// fn cycle(plugin: Plugin<Inactive>) -> Result<Plugin<Inactive>, Box<dyn std::error::Error>> {
///     let (active, processor) = plugin.activate::<f32>(
///         SampleRate::new(44_100.0).ok_or("rate")?,
///         Samples::new(1),
///         MaxBlock::new(Samples::new(512)).ok_or("block")?,
///         EventCapacity::new(16, 0),
///     )?;
///     drop(processor); // the audio side is done: `deactivate` ends the activation
///     Ok(active.deactivate()?) // `?` here: `Box<dyn Error>` takes the error that hands the plugin back
/// }
/// # let _ = cycle;
/// ```
pub struct Plugin<S: State = Inactive> {
    inner: ManuallyDrop<Box<Inner>>,
    _state: PhantomData<(S, *const ())>,
}

impl<S: State> fmt::Debug for Plugin<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plugin")
            .field("id", &self.inner.host_state.id)
            .field("plugin", &self.inner.descriptor.id)
            .field("active", &self.inner.role.is_some())
            .finish()
    }
}

impl Inner {
    /// Calls the plugin's `destroy`: the last call into it.
    fn destroy_plugin(&self) {
        if let Some(destroy) = self.plugin.get().destroy {
            // SAFETY: the plugin's own `destroy`, once, on the main thread, with no call outstanding.
            unsafe { destroy(self.plugin.0.as_ptr()) };
        }
    }

    /// Deactivates the active plugin: takes the role (`held` when the caller already has it; else waiting for a
    /// block in flight when `wait`), ends the
    /// activation, stops processing if it is on, and calls `deactivate` with the role released.
    fn deactivate(
        &mut self,
        wait: bool,
        held: Option<MutexGuard<'_, RoleState>>,
    ) -> Result<(), Error> {
        let Some(role) = self.role.clone() else {
            return Ok(());
        };
        let busy = || {
            Error::new(
                ErrorKind::Busy,
                "deactivate",
                "the audio-thread role is held",
            )
        };
        if self.host_state.threads.holds_via_enter() {
            // This thread forgot an `AudioThread`: waiting for it could never end.
            return Err(busy());
        }
        let mut state = match held {
            Some(held) => held,
            None if wait => role.state.lock(),
            None => role.state.try_lock().ok_or_else(busy)?,
        };
        // `gone` first: no `enter` gets in from here on. The role is held only to stop processing, which is
        // `[audio-thread]`; the plugin's `deactivate` is `[main-thread & active]` and runs with none held.
        state.gone = true;
        state.ports.hand_back(&mut self.host_state.ports_off.lock());
        let plugin = self.plugin.0.as_ptr();
        if state.processing {
            self.host_state.threads.hold(false);
            if let Some(stop) = self.plugin.get().stop_processing {
                // SAFETY: the plugin's own call; this thread holds the role, so it is the audio thread.
                unsafe { stop(plugin) };
            }
            state.processing = false;
            self.host_state.threads.release();
        }
        role.span.close(self.host_state.audio_totals());
        drop(state);
        #[cfg(feature = "unstable-drafts")]
        self.host_state.drafts.release_scratch();
        if let Some(deactivate) = self.plugin.get().deactivate {
            // SAFETY: the plugin's own call, `[main-thread & active]`, with the role released.
            unsafe { deactivate(plugin) };
        }
        self.role = None;
        Ok(())
    }

    /// Ends the lease of the background jobs the plugin has: cancels them, waits for a call they are in
    /// (`wait`) or answers `false` while one is, and undoes what the transition did: an activation nobody
    /// finished is deactivated; a deactivation that ran is taken as done.
    ///
    /// All or nothing: without `wait`, every job's call lock is taken before anything is canceled or closed,
    /// so a `false` leaves every job as it was.
    #[cfg(feature = "unstable-drafts")]
    fn settle_transition(&mut self, wait: bool) -> bool {
        use crate::ext::background_activation::Outcome;
        let state_job = self.host_state.drafts.jobs.state.lock().clone();
        let transition = self.transition.clone();
        if wait {
            // Canceled first, so a call in progress can end and release its lease.
            for job in state_job.iter().chain(transition.iter()) {
                job.cancel();
            }
        }
        fn acquire(
            job: &crate::ext::background_progress::Job,
            wait: bool,
        ) -> Option<impl std::ops::DerefMut<Target = crate::ext::background_progress::CallState> + '_>
        {
            if wait {
                Some(job.call.lock())
            } else {
                job.call.try_lock()
            }
        }
        let mut state_guard = match &state_job {
            Some(job) => match acquire(job, wait) {
                Some(guard) => Some(guard),
                None => return false,
            },
            None => None,
        };
        let mut transition_guard = match &transition {
            Some(job) => match acquire(job, wait) {
                Some(guard) => Some(guard),
                None => return false,
            },
            None => None,
        };
        // Every lease is held: from here nothing fails.
        for (job, guard) in [
            (&state_job, &mut state_guard),
            (&transition, &mut transition_guard),
        ] {
            if let (Some(job), Some(guard)) = (job, guard) {
                job.cancel();
                guard.closed = true;
            }
        }
        if state_job.is_some() {
            *self.host_state.drafts.jobs.state.lock() = None;
        }
        drop(state_guard);
        let Some(guard) = transition_guard.as_mut() else {
            return true;
        };
        let outcome = guard.outcome.take();
        drop(transition_guard);
        self.transition = None;
        *self.host_state.drafts.jobs.activation.lock() = None;
        match outcome {
            Some(Outcome::Activated(Ok(_))) => {
                self.host_state.drafts.release_scratch();
                if let Some(deactivate) = self.plugin.get().deactivate {
                    // SAFETY: the plugin's own call; the job activated it and nobody else has the role.
                    unsafe { deactivate(self.plugin.0.as_ptr()) };
                }
            }
            Some(Outcome::Activated(Err(_))) => self.host_state.drafts.release_scratch(),
            Some(Outcome::Deactivated(Ok(()))) => self.role = None,
            _ => {}
        }
        true
    }

    /// Deactivates if active, then destroys, then drops the host and the entry, in that order.
    fn finish(mut self: Box<Self>, wait: bool) -> Result<(), Box<Inner>> {
        // Without waiting, the role's lock is taken here and kept until the plugin is deactivated, so no
        // other thread can enter between this probe and the deactivation: everything that can refuse is
        // probed before anything is destroyed.
        let role = self.role.clone();
        let mut held = None;
        if !wait && let Some(role) = &role {
            if self.host_state.threads.holds_via_enter() {
                return Err(self);
            }
            match role.state.try_lock() {
                Some(guard) => held = Some(guard),
                None => return Err(self),
            }
        }
        if wait && self.role.is_some() && self.host_state.threads.holds_via_enter() {
            // This thread holds the role through `enter_on_main_thread` and the plugin was taken out of the `&mut Plugin`
            // that came with it (`mem::replace`, `mem::swap`): waiting for the role could never end, and
            // destroying the instance under a live `AudioThread` would be a use after free. The teardown is
            // deferred to the end of that `AudioThread`, which runs on this thread. An `AudioThread` that
            // was forgotten (`mem::forget`) never ends: the plugin then stays parked, leaked.
            let role = self.role.clone();
            if let Some(role) = role
                && let Err(inner) = role.parked.set(self)
            {
                // Another thread than the plugin's cannot hold a `Plugin` (it is `!Send`): leak, never free.
                std::mem::forget(inner);
            }
            return Ok(());
        }
        // A background job ends first: it is canceled, and what it left of an activation is undone.
        #[cfg(feature = "unstable-drafts")]
        if !self.settle_transition(wait) {
            return Err(self);
        }
        // CLAP's order: the gui first, then the activation, then the plugin.
        self.gui.destroy(self.plugin, &self.host_state);
        if self.role.is_some() {
            if self.deactivate(wait, held.take()).is_err() {
                return Err(self);
            }
        } else {
            drop(held);
        }
        self.destroy_plugin();
        // The kept value goes after the plugin that may use what it holds, on this (the plugin's) thread, and
        // before the host block and the entry.
        drop(self.kept.take());
        self.host_state.panics.bin.clear();
        Ok(())
    }
}

/// What [`Plugin::close`] found when it tore the plugin down.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PluginClosed {
    /// The `clap.log` messages the app had not taken, oldest first: those the plugin logged while it was
    /// deactivated and destroyed are among them.
    pub logs: Vec<PluginLog>,
    /// The plugin's [`Counts::plugin_logs_lost`], with what was lost while it was destroyed.
    pub logs_lost: Losses,
}

impl<S: State> Drop for Plugin<S> {
    fn drop(&mut self) {
        // SAFETY: `inner` is taken once: here, or by `into_inner`, which never runs this drop.
        let inner = unsafe { ManuallyDrop::take(&mut self.inner) };
        // `wait` is true, so `finish` only fails if it is not waiting.
        let _ = inner.finish(true);
    }
}

impl<S: State> Plugin<S> {
    fn wrap(inner: Box<Inner>) -> Self {
        Self {
            inner: ManuallyDrop::new(inner),
            _state: PhantomData,
        }
    }

    fn into_inner(self) -> Box<Inner> {
        let mut this = ManuallyDrop::new(self);
        // SAFETY: `this` is never dropped, so `inner` is taken once.
        unsafe { ManuallyDrop::take(&mut this.inner) }
    }

    /// Calls `on_main_thread` (`[main-thread]`): the host's answer to a
    /// [`CALLBACK`](crate::Requests::CALLBACK) request, which it ends. A request the plugin makes from inside
    /// it is another one, and the wake runs for it ([`Host::with_notify`](crate::Host::with_notify)).
    pub fn on_main_thread(&mut self) {
        self.inner.host_state.notices.callback_answered();
        if let Some(call) = self.inner.plugin.get().on_main_thread {
            // SAFETY: the plugin's own call, on the main thread (`Plugin` is `!Send`).
            unsafe { call(self.inner.plugin.0.as_ptr()) };
            self.inner.host.on_main_thread_returned();
        }
    }

    /// The plugin's descriptor, as `clap_plugin::desc` gave it when the plugin was made.
    #[must_use]
    pub fn descriptor(&self) -> &Descriptor {
        &self.inner.descriptor
    }

    /// Marks the plugin used when `reached`: the calls that use it call this once they hold the plugin's view.
    fn mark_used_if(&self, reached: bool) {
        if reached {
            self.inner.host_state.mark_used();
        }
    }

    /// The entry of the library the plugin came from.
    #[must_use]
    pub fn entry(&self) -> &Entry {
        &self.inner.entry
    }

    /// The id naming this plugin in what it told the host.
    #[must_use]
    pub fn id(&self) -> InstanceId {
        self.inner.host_state.id
    }

    /// What the plugin told the host since the last take, and clears it, except a
    /// [`CALLBACK`](crate::Requests::CALLBACK) request, which stands until
    /// [`on_main_thread`](Self::on_main_thread) is called. Wait-free apart from freeing the
    /// panic payloads caught on realtime threads, which it does here, on the thread that may free.
    ///
    /// Call it after every call into the plugin on the main thread, after every block, and when the
    /// [`Host::with_notify`](Host::with_notify) wake fires.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::Requests;
    /// use tutti_clap::{Plugin, State};
    ///
    /// fn after_a_call<S: State>(plugin: &mut Plugin<S>) {
    ///     let notices = plugin.take_notices();
    ///     if notices.requests.contains(Requests::CALLBACK) {
    ///         plugin.on_main_thread();
    ///     }
    ///     // With the callback answered and nothing raised since, a second take names no request.
    ///     assert!(plugin.take_notices().requests.is_empty());
    /// }
    /// # let _ = after_a_call::<tutti_clap::Inactive>;
    /// ```
    #[must_use]
    pub fn take_notices(&self) -> Notices {
        self.inner.host_state.panics.bin.clear();
        self.inner.host_state.notices.take()
    }

    /// The commands the plugin asked of the app and the app has not taken, oldest first. The iterator drains
    /// them as it goes, so one that is dropped early leaves the rest queued.
    ///
    /// The queue holds up to [`Host::with_command_capacity`] commands; a call past it, or one refused by the thread
    /// rule, is counted in
    /// [`Counts::host_events_lost`], never waited on.
    ///
    /// # Examples
    ///
    /// Drain the queue after each call into the plugin, in order:
    ///
    /// ```
    /// use tutti_clap::HostEvent;
    /// use tutti_clap::{Plugin, State};
    ///
    /// fn drain<S: State>(plugin: &mut Plugin<S>) -> usize {
    ///     let mut handled = 0;
    ///     for event in plugin.host_events() {
    ///         match event {
    ///             HostEvent::ParamsClear { .. } => handled += 1, // clear what the app holds
    ///             _ => {} // `HostEvent` is `#[non_exhaustive]`
    ///         }
    ///     }
    ///     handled
    /// }
    /// # let _ = drain::<tutti_clap::Inactive>;
    /// ```
    pub fn host_events(&mut self) -> impl Iterator<Item = HostEvent> + '_ {
        let host = &self.inner.host;
        std::iter::from_fn(move || host.block().main.borrow_mut().pop())
    }

    /// The messages the plugin logged through `clap.log`, from any thread, and the app has not taken, oldest
    /// first. The iterator drains as it goes, so one that is dropped early leaves the rest held.
    ///
    /// Up to [`Host::with_log_capacity`] messages are held; one past that, or longer than
    /// [`MAX_LOG_MESSAGE_BYTES`](crate::MAX_LOG_MESSAGE_BYTES), is counted in [`Counts::plugin_logs_lost`].
    /// [`close`](Plugin::close) returns what is still held; a plugin that is dropped takes it with it.
    pub fn plugin_logs(&mut self) -> impl Iterator<Item = PluginLog> + '_ {
        let logs = &self.inner.logs;
        std::iter::from_fn(move || logs.pop())
    }

    /// The plugin's counters: cumulative since it was created, never reset on read.
    #[must_use]
    pub fn counts(&self) -> Counts {
        Counts {
            wrong_thread_calls: self.inner.host_state.refusals.misthreaded(),
            panics: self.inner.host_state.panics.on_main(),
            busy_calls: self.inner.host_state.refusals.refused_while_borrowed(),
            host_events_lost: self.inner.host_state.refusals.commands_lost.get(),
            plugin_logs_lost: self.inner.logs.lost(),
            flush_events_lost: self.inner.flush_refused.get(),
        }
    }

    /// Deactivates if needed and destroys the plugin without waiting.
    ///
    /// # Errors
    ///
    /// A [`Failed`] giving the plugin back ([`ErrorKind::Busy`]) while another thread holds its
    /// [`AudioThread`], or this one forgot it, or a background job is in flight: retry later.
    ///
    /// `Failed` is `!Send`. It converts into [`Error`] (`?` does it), dropping the plugin here, where it waits
    /// as `Drop` does; [`into_inner`](Failed::into_inner) keeps the plugin to retry and
    /// [`into_parts`](Failed::into_parts) keeps both.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::{Plugin, State};
    ///
    /// fn shut<S: State>(mut plugin: Plugin<S>) {
    ///     // `close` never waits: while a block is in flight it gives the plugin back.
    ///     while let Err(busy) = plugin.close() {
    ///         plugin = busy.into_inner();
    ///         std::thread::yield_now();
    ///     }
    /// }
    /// # let _ = shut::<tutti_clap::Inactive>;
    /// ```
    pub fn close(self) -> Result<PluginClosed, Failed<S>> {
        let inner = self.into_inner();
        // The ring outlives the teardown: what the plugin logs while it is destroyed is in it.
        let logs = Arc::clone(&inner.logs);
        match inner.finish(false) {
            Ok(()) => Ok(PluginClosed {
                logs: logs.drain(),
                logs_lost: logs.lost(),
            }),
            Err(inner) => Err(Failed::new(
                Self::wrap(inner),
                Error::new(
                    ErrorKind::Busy,
                    "close the plugin",
                    "the plugin's audio-thread role or a background job is held",
                ),
                "the plugin was not closed",
            )),
        }
    }
}

impl<S: Main> Plugin<S> {
    /// Stores the track the plugin is on and tells the plugin (`track_info.changed`): CLAP's two halves of
    /// one update. The plugin reads the new info from the host, which answers with the stored copy; `None`
    /// answers false. A plugin without the extension is not called.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], and nothing stored, when the name holds a NUL or is 256 bytes or more, the
    /// the port type holds a NUL, or the port type is not one this plugin
    /// has seen and it has seen `MAX_PORT_TYPES` (64) distinct ones already: each is kept until the plugin is
    /// destroyed, as the header gives the plugin's pointer no lifetime.
    pub fn update_track_info(&mut self, info: Option<TrackInfo>) -> Result<(), Error> {
        let stored = info.as_ref().map(TrackInfo::to_c).transpose()?;
        // The header gives a plugin's copy of `audio_port_type` no lifetime: the strings stay alive until the
        // plugin is destroyed, and an equal string is kept once.
        self.inner
            .host
            .block()
            .main
            .borrow_mut()
            .store_track_info(stored)?;
        if let Some(track) = PluginTrackInfo::<S>::new(self.inner.plugin) {
            track.changed();
        }
        Ok(())
    }

    /// The plugin's `audio-ports` (`clap.audio-ports`), if it has them. Read the scan before
    /// [`activate`](Plugin::activate); the view has its methods on an active plugin too, where the plugin may
    /// rescan names.
    pub fn audio_ports(&mut self) -> Option<PluginAudioPorts<'_, S>> {
        let view = PluginAudioPorts::new(self.inner.plugin);
        self.mark_used_if(view.is_some());
        view
    }

    /// The plugin's port configurations (`clap.audio-ports-config`), if it has them. Listing and selecting
    /// belong to an inactive plugin: the view of an active one has no methods.
    pub fn audio_ports_config(&mut self) -> Option<PluginAudioPortsConfig<'_, S>> {
        let view = PluginAudioPortsConfig::new(self.inner.plugin, &self.inner.host_state);
        self.mark_used_if(view.is_some());
        view
    }

    /// The plugin's port configuration details (`clap.audio-ports-config-info/1`, or its compat id), if it
    /// has them.
    pub fn audio_ports_config_info(&mut self) -> Option<PluginAudioPortsConfigInfo<'_, S>> {
        let view = PluginAudioPortsConfigInfo::new(self.inner.plugin);
        self.mark_used_if(view.is_some());
        view
    }

    /// The plugin's port activation (`clap.audio-ports-activation/2`, or its compat id), if it has it. On
    /// an active plugin the view only reports `can_activate_while_processing`; `set_active` belongs to the
    /// inactive plugin and the audio thread ([`AudioThread::audio_ports_activation`]).
    pub fn audio_ports_activation(&mut self) -> Option<PluginAudioPortsActivation<'_, S>> {
        let view = PluginAudioPortsActivation::new(
            self.inner.plugin,
            false,
            Record::Instance(&self.inner.host_state),
        );
        self.mark_used_if(view.is_some());
        view
    }

    /// The plugin's configurable ports (`clap.configurable-audio-ports/1`, or its compat id), if it has
    /// them. Its calls are `[main-thread & !active]`: the view of an active plugin has no methods.
    pub fn configurable_audio_ports(&mut self) -> Option<PluginConfigurableAudioPorts<'_, S>> {
        let view = PluginConfigurableAudioPorts::new(self.inner.plugin);
        self.mark_used_if(view.is_some());
        view
    }

    /// The plugin's note ports (`clap.note-ports`), if it has them.
    pub fn note_ports(&mut self) -> Option<PluginNotePorts<'_, S>> {
        PluginNotePorts::new(self.inner.plugin)
    }

    /// The plugin's surround channel maps (`clap.surround/4`, or its compat id), if it has them.
    pub fn surround(&mut self) -> Option<PluginSurround<'_, S>> {
        PluginSurround::new(self.inner.plugin)
    }

    /// The plugin's ambisonic format (`clap.ambisonic/3`, or its compat id), if it has it.
    pub fn ambisonic(&mut self) -> Option<PluginAmbisonic<'_, S>> {
        PluginAmbisonic::new(self.inner.plugin)
    }

    /// The plugin's track-info hook (`clap.track-info/1`, or its compat id), if it has it.
    pub fn track_info(&mut self) -> Option<PluginTrackInfo<'_, S>> {
        PluginTrackInfo::new(self.inner.plugin)
    }

    /// The plugin's state (`clap.state`), if it has it.
    pub fn state(&mut self) -> Option<PluginState<'_, S>> {
        PluginState::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's contextual state (`clap.state-context/2`), if it has it.
    pub fn state_context(&mut self) -> Option<PluginStateContext<'_, S>> {
        PluginStateContext::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's tail (`clap.tail`), if it has it: `None` is a plugin that says nothing about one.
    pub fn tail(&mut self) -> Option<PluginTail<'_, S>> {
        PluginTail::new(
            self.inner.plugin,
            self.inner.extensions.tail,
            &self.inner.host_state,
        )
    }

    /// The plugin's render hook (`clap.render`), if it has it.
    pub fn render(&mut self) -> Option<PluginRender<'_, S>> {
        PluginRender::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's note names (`clap.note-name`), if it has them.
    pub fn note_name(&mut self) -> Option<PluginNoteName<'_, S>> {
        PluginNoteName::new(self.inner.plugin)
    }

    /// The plugin's remote controls (`clap.remote-controls/2`, or its compat id), if it has them.
    pub fn remote_controls(&mut self) -> Option<PluginRemoteControls<'_, S>> {
        PluginRemoteControls::new(self.inner.plugin)
    }

    /// The plugin's preset loading (`clap.preset-load/2`, or its compat id), if it has it.
    pub fn preset_load(&mut self) -> Option<PluginPresetLoad<'_, S>> {
        PluginPresetLoad::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's gui (`clap.gui`), if it has one.
    pub fn gui(&mut self) -> Option<PluginGui<'_, S>> {
        let inner = &mut *self.inner;
        PluginGui::new(inner.plugin, &inner.host_state, &mut inner.gui)
    }

    /// The plugin's context menu (`clap.context-menu/1`, or its compat id), if it has one.
    pub fn context_menu(&mut self) -> Option<PluginContextMenu<'_, S>> {
        PluginContextMenu::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's timer hook (`clap.timer-support`), if it has it.
    pub fn timer_support(&mut self) -> Option<PluginTimerSupport<'_, S>> {
        PluginTimerSupport::new(self.inner.plugin)
    }

    /// The plugin's descriptor hook (`clap.posix-fd-support`), if it has it.
    #[cfg(unix)]
    pub fn posix_fd_support(&mut self) -> Option<PluginPosixFdSupport<'_, S>> {
        PluginPosixFdSupport::new(self.inner.plugin)
    }

    /// The timers the plugin registered, in registration order. The app calls [`poll_timers`](Self::poll_timers) at
    /// their [`deadline`](Timers::deadline), and reads it again after each call and after
    /// [`Changed::TIMERS`](crate::Changed::TIMERS).
    ///
    /// The guard holds the table: while it is alive the plugin's `register_timer` and `unregister_timer`
    /// (and every other main-thread host call that needs that state: [`Timers`] lists them) are refused and
    /// counted in [`Counts::busy_calls`], and a call into the plugin cannot
    /// overlap it:
    ///
    /// ```compile_fail,E0502
    /// # use tutti_clap::{Inactive, Plugin};
    /// fn overlap(plugin: &mut Plugin<Inactive>) {
    ///     let timers = plugin.timers();
    ///     plugin.on_main_thread();
    ///     let _ = timers;
    /// }
    /// ```
    #[must_use]
    pub fn timers(&self) -> Timers<'_> {
        Timers(Ref::map(self.inner.host.block().main.borrow(), |state| {
            state.timers.as_slice()
        }))
    }

    /// Calls the plugin's `on_timer` for every timer due at `now` (`[main-thread]`), and answers how many were due.
    /// A timer is called once, and is next due at `now` plus its period. One that a call of this pass unregistered is
    /// not called.
    pub fn poll_timers(&mut self, now: Instant) -> usize {
        let due: Vec<Id> = self
            .inner
            .host
            .block()
            .main
            .borrow_mut()
            .timers
            .iter_mut()
            .filter(|t| t.next_due <= now)
            .map(|t| {
                if let Some(next) = now.checked_add(t.period) {
                    t.next_due = next;
                }
                t.id
            })
            .collect();
        let mut called = 0;
        for id in due {
            if self.timers().iter().any(|t| t.id == id) {
                if let Some(mut hook) = self.timer_support() {
                    hook.on_timer(id);
                }
                called += 1;
            }
        }
        called
    }

    /// Calls the plugin's `on_fd` for `fd`, which has the events `flags` (`[main-thread]`), and answers whether `fd` is
    /// registered. The plugin is not called for a descriptor it does not have now, so an app may go through a list of
    /// ready ones it read before the last call.
    #[cfg(unix)]
    pub fn fd_ready(&mut self, fd: RawFd, flags: PosixFdFlags) -> bool {
        let registered = self.fds().iter().any(|&(known, _)| known == fd);
        if registered && let Some(mut hook) = self.posix_fd_support() {
            hook.on_fd(fd, flags);
        }
        registered
    }

    /// The descriptors the plugin registered and the events it wants, in registration order; the app watches
    /// them and calls [`fd_ready`](Self::fd_ready) when one is ready. Read it again
    /// after [`Changed::FDS`](crate::Changed::FDS). The guard holds the table as [`Timers`] does.
    #[cfg(unix)]
    #[must_use]
    pub fn fds(&self) -> Fds<'_> {
        Fds(Ref::map(self.inner.host.block().main.borrow(), |state| {
            state.fds.as_slice()
        }))
    }

    /// The plugin's extensible audio ports (`clap.extensible-audio-ports/1`), if it has them.
    #[cfg(feature = "unstable-drafts")]
    pub fn extensible_audio_ports(
        &mut self,
    ) -> Option<crate::ext::extensible_audio_ports::PluginExtensibleAudioPorts<'_, S>> {
        crate::ext::extensible_audio_ports::PluginExtensibleAudioPorts::new(
            self.inner.plugin,
            &self.inner.host_state,
        )
    }

    /// The plugin's octave number hook (`clap.octave-number/1`), if it has it.
    #[cfg(feature = "unstable-drafts")]
    pub fn octave_number(
        &mut self,
    ) -> Option<crate::ext::octave_number::PluginOctaveNumber<'_, S>> {
        crate::ext::octave_number::PluginOctaveNumber::new(self.inner.plugin)
    }

    /// The plugin's parameter origins (`clap.params-origin/1`), if it has them.
    #[cfg(feature = "unstable-drafts")]
    pub fn params_origin(
        &mut self,
    ) -> Option<crate::ext::params_origin::PluginParamsOrigin<'_, S>> {
        crate::ext::params_origin::PluginParamsOrigin::new(self.inner.plugin)
    }

    /// The plugin's project location hook (`clap.project-location/2`), if it has it.
    #[cfg(feature = "unstable-drafts")]
    pub fn project_location(
        &mut self,
    ) -> Option<crate::ext::project_location::PluginProjectLocation<'_, S>> {
        crate::ext::project_location::PluginProjectLocation::new(self.inner.plugin)
    }

    /// The plugin's resource directory (`clap.resource-directory/1`), if it has one.
    #[cfg(feature = "unstable-drafts")]
    pub fn resource_directory(
        &mut self,
    ) -> Option<crate::ext::resource_directory::PluginResourceDirectory<'_, S>> {
        crate::ext::resource_directory::PluginResourceDirectory::new(self.inner.plugin)
    }

    /// The plugin's webview (`clap.webview/3`), if it has one.
    #[cfg(feature = "unstable-drafts")]
    pub fn webview(&mut self) -> Option<crate::ext::webview::PluginWebview<'_, S>> {
        crate::ext::webview::PluginWebview::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's triggers (`clap.triggers/1`), if it has them.
    #[cfg(feature = "unstable-drafts")]
    pub fn triggers(&mut self) -> Option<crate::ext::triggers::PluginTriggers<'_, S>> {
        crate::ext::triggers::PluginTriggers::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's tuning hook (`clap.tuning/2`), if it has it.
    #[cfg(feature = "unstable-drafts")]
    pub fn tuning(&mut self) -> Option<crate::ext::tuning::PluginTuning<'_, S>> {
        crate::ext::tuning::PluginTuning::new(self.inner.plugin)
    }

    /// The plugin's mini curve display (`clap.mini-curve-display/3`), if it has one.
    #[cfg(feature = "unstable-drafts")]
    pub fn mini_curve_display(
        &mut self,
    ) -> Option<crate::ext::mini_curve_display::PluginMiniCurveDisplay<'_, S>> {
        crate::ext::mini_curve_display::PluginMiniCurveDisplay::new(
            self.inner.plugin,
            &self.inner.host_state,
        )
    }

    /// The plugin's undo deltas (`clap.undo_delta/4`), if it has them.
    #[cfg(feature = "unstable-drafts")]
    pub fn undo_delta(&mut self) -> Option<crate::ext::undo::PluginUndoDelta<'_, S>> {
        crate::ext::undo::PluginUndoDelta::new(self.inner.plugin)
    }

    /// The plugin's undo context (`clap.undo_context/4`), if it has it.
    #[cfg(feature = "unstable-drafts")]
    pub fn undo_context(&mut self) -> Option<crate::ext::undo::PluginUndoContext<'_, S>> {
        crate::ext::undo::PluginUndoContext::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The hints for the plugin's mini curves of `kind`, which the plugin reads with the host's `get_hints`
    /// (`[main-thread]`); `None` clears them and `get_hints` then answers false.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when a value is not finite, a minimum is above its maximum, or a kind's
    /// rule fails (a response curve's x minimum must be above 0; a time curve's x minimum must be 0 and its
    /// x maximum above 0); see [`CurveHints`](crate::CurveHints).
    #[cfg(feature = "unstable-drafts")]
    pub fn set_curve_hints(
        &mut self,
        kind: crate::ext::mini_curve_display::CurveKind,
        hints: Option<crate::ext::mini_curve_display::CurveHints>,
    ) -> Result<(), Error> {
        if let Some(h) = &hints
            && !crate::ext::mini_curve_display::hints_valid(kind, h)
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "set the curve hints",
                "a hint is not finite, or a minimum is above its maximum",
            ));
        }
        self.inner.host.block().main.borrow_mut().curve_hints[u32::from(kind) as usize] = hints;
        Ok(())
    }

    /// Saves the plugin state on a background thread (`clap.background-state-context/1`): the job owns
    /// `writer` and the plugin's state slot until it is run or dropped; see
    /// [`background_state_context`](#background-state-context-draft).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`] when the plugin has no background-state-context extension and
    /// [`ErrorKind::Malformed`] when it lacks the function; [`ErrorKind::Busy`] when
    /// another background save or load holds the slot.
    #[cfg(feature = "unstable-drafts")]
    pub fn save_in_background<W: std::io::Write + Send + 'static>(
        &mut self,
        writer: W,
        context: crate::ext::state_context::StateContext,
    ) -> Result<crate::ext::background_state_context::SaveJob<W>, Error> {
        const SAVE: &str = "save the state in the background";
        let view = crate::ext::View::<
            clap_sys::ext::draft::background_state_context::clap_plugin_background_state_context,
        >::lookup(
            self.inner.plugin,
            &[clap_sys::ext::draft::background_state_context::CLAP_EXT_BACKGROUND_STATE_CONTEXT],
        )
        .ok_or_else(|| {
            Error::new(
                ErrorKind::Unsupported,
                SAVE,
                "the plugin has no background-state-context extension",
            )
        })?;
        let call = view.ext().save_from_background_thread.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                SAVE,
                "the plugin has no save_from_background_thread",
            )
        })?;
        let (slot, job) = self.state_job(SAVE)?;
        Ok(crate::ext::background_state_context::SaveJob {
            writer,
            context,
            call,
            plugin: self.inner.plugin,
            job,
            slot,
        })
    }

    /// Loads the plugin state on a background thread; see [`save_in_background`](Self::save_in_background).
    ///
    /// # Errors
    ///
    /// As [`save_in_background`](Self::save_in_background), for `load_from_background_thread`.
    #[cfg(feature = "unstable-drafts")]
    pub fn load_in_background<R: std::io::Read + Send + 'static>(
        &mut self,
        reader: R,
        context: crate::ext::state_context::StateContext,
    ) -> Result<crate::ext::background_state_context::LoadJob<R>, Error> {
        const LOAD: &str = "load the state in the background";
        let view = crate::ext::View::<
            clap_sys::ext::draft::background_state_context::clap_plugin_background_state_context,
        >::lookup(
            self.inner.plugin,
            &[clap_sys::ext::draft::background_state_context::CLAP_EXT_BACKGROUND_STATE_CONTEXT],
        )
        .ok_or_else(|| {
            Error::new(
                ErrorKind::Unsupported,
                LOAD,
                "the plugin has no background-state-context extension",
            )
        })?;
        let call = view.ext().load_from_background_thread.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                LOAD,
                "the plugin has no load_from_background_thread",
            )
        })?;
        let (slot, job) = self.state_job(LOAD)?;
        self.inner.host_state.mark_used();
        Ok(crate::ext::background_state_context::LoadJob {
            reader,
            context,
            call,
            plugin: self.inner.plugin,
            job,
            slot,
        })
    }

    #[cfg(feature = "unstable-drafts")]
    fn state_job(
        &self,
        call: &'static str,
    ) -> Result<
        (
            crate::ext::background_state_context::StateSlot,
            Arc<crate::ext::background_progress::Job>,
        ),
        Error,
    > {
        let slot = crate::ext::background_state_context::StateSlot::take(&self.inner.host_state)
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::Busy,
                    call,
                    "a background save or load already holds the plugin's state",
                )
            })?;
        let job = crate::ext::background_progress::Job::new();
        *self.inner.host_state.drafts.jobs.state.lock() = Some(Arc::clone(&job));
        Ok((slot, job))
    }

    /// What the last background save or load reported (`background_progress.progress`).
    #[cfg(feature = "unstable-drafts")]
    #[must_use]
    pub fn state_progress(&self) -> crate::ext::background_progress::Progress {
        self.inner
            .host_state
            .drafts
            .jobs
            .state
            .lock()
            .as_ref()
            .map(|job| job.progress())
            .unwrap_or_default()
    }

    /// Cancels the background save or load (`background_progress.is_canceled` then answers true).
    #[cfg(feature = "unstable-drafts")]
    pub fn cancel_state(&self) {
        if let Some(job) = &*self.inner.host_state.drafts.jobs.state.lock() {
            job.cancel();
        }
    }

    /// The plugin's parameter indications (`clap.param-indication/4`, or its compat id), if it has them.
    pub fn param_indication(&mut self) -> Option<PluginParamIndication<'_, S>> {
        PluginParamIndication::new(self.inner.plugin)
    }

    /// What `get_extension` gives for `id`, for an extension this crate does not know: the pointer to the
    /// plugin's vtable of it, `None` when the plugin has none.
    ///
    /// The function is safe; **using the pointer is the caller's `unsafe`**, under these terms:
    ///
    /// - cast it to the extension's C vtable type (the one the id names), and call its functions with this
    ///   plugin's `clap_plugin` pointer, on the thread the extension's header names;
    /// - the [`RawInterface`] borrows the plugin, so the pointer is valid while it lives; the plugin keeps
    ///   the vtable until it is destroyed, but do not use a copy of the pointer after the [`Plugin`] drops or
    ///   is deactivated where the header forbids;
    /// - the binding does not serialize such a call with its own: do not call it while an
    ///   [`AudioThread`] of this plugin is running on another thread unless the header makes it
    ///   `[thread-safe]`.
    ///
    /// `get_extension` is `[thread-safe]`, but it runs plugin code, so it takes `&mut self`.
    pub fn raw_extension(&mut self, id: &CStr) -> Option<RawInterface<'_>> {
        raw_extension(self.inner.plugin, id)
    }

    /// The plugin's `clap_plugin` pointer: the object every extension's functions take as their first
    /// argument. The [`RawInterface`] borrows the plugin, so the pointer is valid while the borrow lives.
    ///
    /// # Safety
    ///
    /// The caller takes on the binding's own invariants for every use of the pointer:
    ///
    /// - cast it to `clap_plugin` and call only what the header allows in the plugin's current state and on
    ///   the thread each function names; never `init`, `destroy`, `activate`, `deactivate`,
    ///   `start_processing`, `stop_processing`, `reset` or `process`, which the binding's states and roles
    ///   own: a call that changes the activation behind the binding's back breaks the rules it enforces;
    /// - never call it while an [`AudioThread`] of this plugin runs on another thread unless the header
    ///   makes the function `[thread-safe]`, as the binding does not serialize such a call with its own;
    /// - never keep the pointer past the borrow.
    ///
    /// Calls through it do not count as a use for [`keep_until_destroyed`](Plugin::keep_until_destroyed), which
    /// only the binding's own entry points close.
    pub unsafe fn raw_plugin(&self) -> RawInterface<'_> {
        RawInterface::new(self.inner.plugin.0.cast())
    }
}

fn raw_extension<'a>(plugin: PluginPtr, id: &CStr) -> Option<RawInterface<'a>> {
    let get = plugin.get().get_extension?;
    // SAFETY: the plugin's own function with its pointer and a NUL-terminated id.
    NonNull::new(unsafe { get(plugin.0.as_ptr(), id.as_ptr()) }.cast_mut()).map(RawInterface::new)
}

/// A pointer to a vtable the plugin, the library or a provider gave out (`get_extension`, `get_factory`),
/// which the binding does not know: opaque, with no safe method on it. It borrows what it came from, so it
/// does not outlive it. `!Send`.
///
/// Using the pointer is the caller's `unsafe`: cast it to the C type the id names and call it under the
/// header's thread rules.
pub struct RawInterface<'a> {
    ptr: NonNull<c_void>,
    _owner: PhantomData<&'a mut *const ()>,
}

impl RawInterface<'_> {
    pub(crate) fn new(ptr: NonNull<c_void>) -> Self {
        Self {
            ptr,
            _owner: PhantomData,
        }
    }

    pub(crate) fn non_null(&self) -> NonNull<c_void> {
        self.ptr
    }

    /// The pointer. It is valid while the value it was asked of lives (this borrow's owner).
    #[must_use]
    pub fn as_ptr(&self) -> *mut c_void {
        self.ptr.as_ptr()
    }
}

impl fmt::Debug for RawInterface<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawInterface")
            .field("interface", &self.ptr)
            .finish_non_exhaustive()
    }
}

impl Plugin<Inactive> {
    /// The plugin's parameters (`clap.params`), if it has them; `flush` is `[main-thread]` here.
    pub fn params(&mut self) -> Option<PluginParams<'_, Inactive>> {
        let inner = &mut *self.inner;
        PluginParams::new(
            inner.plugin,
            inner.extensions.params,
            &inner.host_state,
            Flush::Inactive(&mut inner.flusher),
        )
    }

    /// The plugin's flush events (`clap.flush-events/1`), if it has them: `flush` is `[main-thread &
    /// !active]` here.
    #[cfg(feature = "unstable-drafts")]
    pub fn flush_events(
        &mut self,
    ) -> Option<crate::ext::flush_events::PluginFlushEvents<'_, Inactive>> {
        let inner = &mut *self.inner;
        crate::ext::flush_events::PluginFlushEvents::new(
            inner.plugin,
            &inner.host_state,
            Flush::Inactive(&mut inner.flusher),
        )
    }

    /// Keeps `value` until the plugin is destroyed: the app's own value, one per plugin, which the binding
    /// never looks inside.
    ///
    /// The value is dropped after the plugin's `destroy` and before the host block and the library
    /// keep, on the plugin's thread, as part of the teardown of [`close`](Plugin::close), of a drop, of a
    /// refused activation's dropped plugin and of the deferred teardown of a plugin swapped out under
    /// [`enter_on_main_thread`](Plugin::enter_on_main_thread). It is dropped exactly once.
    ///
    /// The value must be given before the plugin is used. A plugin is used by any call that reaches it beyond
    /// its descriptor and extensions lookup: [`activate`](Self::activate) (and `activate_in_background` with
    /// the `unstable-drafts` feature), a state or state-context `load`, a preset load's `from_location`, a
    /// gui's `create`, a `flush` of the params or of the draft flush-events extension, and the accessors of
    /// the audio-ports family ([`audio_ports`](Plugin::audio_ports),
    /// [`audio_ports_config`](Plugin::audio_ports_config),
    /// [`audio_ports_config_info`](Plugin::audio_ports_config_info),
    /// [`audio_ports_activation`](Plugin::audio_ports_activation) and
    /// [`configurable_audio_ports`](Plugin::configurable_audio_ports)) when the plugin has the extension.
    /// `latency` and `process` need an activated plugin, so it has been used by their types. The plugin is
    /// used once the call reaches it, not when it succeeds, and stays used: a plugin returned by `deactivate`
    /// or by a refused activation has been used. A call refused before it reaches the plugin (a frame count
    /// out of range, a missing extension) does not count.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when the plugin has been used, or when it holds a value already.
    /// `value` is dropped on this thread in both cases.
    pub fn keep_until_destroyed(&mut self, value: Box<dyn Any + Send>) -> Result<(), Error> {
        const SET: &str = "keep a value until destroyed";
        if self.inner.host_state.is_used() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                SET,
                "the plugin has already been used",
            ));
        }
        if self.inner.kept.is_some() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                SET,
                "the plugin holds a value already",
            ));
        }
        self.inner.kept = Some(value);
        Ok(())
    }

    /// Makes a plugin: the factory's `create_plugin` and the plugin's `init`.
    pub(crate) fn create(
        entry: &Entry,
        factory: NonNull<clap_plugin_factory>,
        host: &Host,
        plugin_id: &str,
        track_info: Option<TrackInfo>,
    ) -> Result<Self, Error> {
        let fail = |kind, what| Error::new(kind, "create the plugin", what);
        let id = std::ffi::CString::new(plugin_id).map_err(|e| {
            Error::with_source(
                ErrorKind::InvalidInput,
                "create the plugin",
                "the plugin id holds a NUL byte",
                e,
            )
        })?;
        if !host.main.thread().is_current() {
            return Err(fail(
                ErrorKind::WrongThread,
                "not on the host's main thread",
            ));
        }
        // SAFETY: the factory lives as long as the entry, which the caller borrows.
        let Some(create) = (unsafe { factory.as_ref() }).create_plugin else {
            return Err(Error::new(
                ErrorKind::Malformed,
                "create the plugin",
                "the factory has no create_plugin",
            ));
        };
        let stored = track_info.as_ref().map(TrackInfo::to_c).transpose()?;
        let (flusher, flush_refused) = Flusher::new(host.flush_capacity).map_err(|e| {
            Error::with_source(
                ErrorKind::InvalidInput,
                "create the plugin",
                "the flush capacity needs more memory than there is",
                e,
            )
        })?;
        let main = MainState::new(host.command_capacity(), stored);
        if host.log_capacity() > MAX_LOG_CAPACITY {
            return Err(fail(
                ErrorKind::InvalidInput,
                "the log capacity is above MAX_LOG_CAPACITY",
            ));
        }
        let (log, receiver) = tutti_rt_log::channel(host.log_capacity());
        #[cfg_attr(not(feature = "unstable-drafts"), allow(unused_mut))]
        let mut host_state = HostState::new(InstanceId::next(), host.main.thread(), log);
        #[cfg(feature = "unstable-drafts")]
        {
            host_state.drafts.scratch = host.scratch.clone();
        }
        let host_state = Arc::new(host_state);
        let logs = Arc::new(Logs::new(receiver, Arc::clone(&host_state)));
        let block = HostHandle::new(host, Arc::clone(&host_state), main);
        // From here the plugin may log: every failure carries what it did.
        let failed = |error: Error| error.with_logs(&logs);
        // SAFETY: CLAP makes `create_plugin` thread-safe; the host block outlives the plugin (it is dropped
        // after `destroy`) and `id` is NUL-terminated.
        let raw = unsafe { create(factory.as_ptr(), block.clap_host(), id.as_ptr()) };
        let Some(plugin) = NonNull::new(raw.cast_mut()).map(PluginPtr) else {
            // CLAP answers null both for an id the factory does not have and for a plugin it could not make.
            // SAFETY: the factory lives as long as the entry, which the caller borrows.
            if !unsafe { has_plugin(factory, &id) } {
                return Err(failed(fail(
                    ErrorKind::NotFound,
                    "the factory has no plugin with this id",
                )));
            }
            return Err(failed(Error::new(
                ErrorKind::Refused,
                "create the plugin",
                "the factory refused to create the plugin",
            )));
        };
        let destroy = || {
            if let Some(destroy) = plugin.get().destroy {
                // SAFETY: the plugin's own `destroy`, once, with no call outstanding.
                unsafe { destroy(plugin.0.as_ptr()) };
            }
        };
        let Some(init) = plugin.get().init else {
            destroy();
            return Err(failed(Error::new(
                ErrorKind::Malformed,
                "create the plugin",
                "the plugin has no init",
            )));
        };
        // SAFETY: the plugin's own `init`, on the main thread, right after creation.
        if !unsafe { init(plugin.0.as_ptr()) } {
            destroy();
            return Err(failed(Error::new(
                ErrorKind::Refused,
                "create the plugin",
                "the plugin's init returned false",
            )));
        }
        // SAFETY: `desc` is the plugin's descriptor, valid while the plugin lives.
        let descriptor = match unsafe { read_descriptor(plugin.get().desc) } {
            Ok(Some(descriptor)) => descriptor,
            Ok(None) => {
                destroy();
                return Err(failed(Error::new(
                    ErrorKind::Malformed,
                    "create the plugin",
                    "the plugin has no descriptor",
                )));
            }
            Err(error) => {
                destroy();
                return Err(failed(error));
            }
        };
        Ok(Self::wrap(Box::new(Inner {
            plugin,
            extensions: Extensions::lookup(plugin),
            descriptor,
            host_state,
            logs,
            role: None,
            flusher,
            flush_refused,
            gui: GuiSlot::default(),
            #[cfg(feature = "unstable-drafts")]
            transition: None,
            kept: None,
            host: block,
            entry: entry.clone(),
        })))
    }

    /// Activates the plugin (`[main-thread & !active]`), and splits it into the main-thread
    /// [`Plugin<Active>`] and the [`Processor`] that takes the audio-thread role.
    ///
    /// `min_frames` and `max_frames` are the smallest and largest block `process` will be given, both in
    /// `1..=i32::MAX` (plugin.h:61-67), `min_frames <= max_frames`. `events` is the most input events, and
    /// raw-event bytes, one `process` takes: the C event structs the plugin reads are built into scratch
    /// reserved here, so the audio thread allocates nothing.
    ///
    /// The plugin's audio ports are read here, and every `process` is checked against them.
    ///
    /// `F` is the widest block the activation takes: `f32` blocks are always legal, and `f64` ones in an
    /// `activate::<f64>`, which needs `CLAP_AUDIO_PORT_SUPPORTS_64BITS` on every *active* port
    /// ([`ErrorKind::Unsupported`] otherwise).
    ///
    /// # Errors
    ///
    /// Gives the plugin back, still inactive, in a `Failed<Inactive>`: [`ErrorKind::InvalidInput`] for a
    /// frame count outside the range (or buffers that need more memory than there is),
    /// [`ErrorKind::Refused`] when the plugin's `activate` returns false, [`ErrorKind::Malformed`] when its
    /// ports cannot be read or one declares more channels than a buffer holds.
    ///
    /// `Failed` is `!Send` (it holds the plugin). It converts into [`Error`] (`?` does it), dropping the
    /// plugin; [`into_inner`](Failed::into_inner) keeps the plugin and [`into_parts`](Failed::into_parts) keeps
    /// both.
    ///
    /// # Examples
    ///
    /// A refused activation gives the inactive plugin back, so the app can try again:
    ///
    /// ```
    /// use tutti_clap::EventCapacity;
    /// use tutti_clap::{Active, Inactive, Plugin, Processor};
    /// use tutti_clap::tutti_buffers::MaxBlock;
    /// use tutti_clap::tutti_units::{SampleRate, Samples};
    ///
    /// fn activate_at(
    ///     plugin: Plugin<Inactive>,
    ///     rate: SampleRate,
    ///     block: usize,
    /// ) -> Result<(Plugin<Active>, Processor), Plugin<Inactive>> {
    ///     let Some(max) = MaxBlock::new(Samples::new(block)) else { return Err(plugin) };
    ///     plugin
    ///         .activate::<f32>(rate, Samples::new(1), max, EventCapacity::new(64, 4096))
    ///         .map_err(|refused| refused.into_inner()) // still inactive: retry with other arguments
    /// }
    /// # let _ = activate_at;
    /// ```
    pub fn activate<F: Float>(
        self,
        sample_rate: SampleRate,
        min_frames: Samples,
        max_frames: MaxBlock,
        events: EventCapacity,
    ) -> Result<(Plugin<Active>, Processor), Failed<Inactive>> {
        let (min, max) = match frame_counts(min_frames, max_frames) {
            Ok(counts) => counts,
            Err(reason) => {
                return Err(Failed::new(
                    self,
                    Error::new(ErrorKind::InvalidInput, "activate", reason),
                    "the plugin was not activated",
                ));
            }
        };
        let mut inner = self.into_inner();
        match inner.activate_inner(F::WIDTH, sample_rate, min, max, events) {
            Ok(processor) => Ok((Plugin::wrap(inner), processor)),
            Err(error) => Err(Failed::new(
                Plugin::wrap(inner),
                error,
                "the plugin was not activated",
            )),
        }
    }
}

impl Inner {
    /// Reads the ports and reserves everything `process` needs, before the plugin is activated, so a
    /// failure leaves it inactive.
    fn prepare(
        &self,
        width: FloatWidth,
        min: usize,
        max: usize,
        capacity: EventCapacity,
    ) -> Result<Ready, Error> {
        let malformed = |what: &str| Error::new(ErrorKind::Malformed, "activate", what);
        let layout = read_layout(self.plugin.get()).map_err(malformed)?;
        let too_large = || {
            Error::new(
                ErrorKind::InvalidInput,
                "activate",
                "the audio ports and events need more memory than there is",
            )
        };
        let ports = ActiveFlags::new(&layout, &self.host_state.ports_off.lock())
            .map_err(|_| too_large())?;
        let f64 = width == FloatWidth::F64;
        // The one width check: 32-bit is every port's (audio-ports.h, "32 bits support is required for both
        // host and plugins. 64 bits audio is optional."), 64-bit is per port, and an inactive port carries no
        // audio.
        let narrow = [Direction::Input, Direction::Output]
            .into_iter()
            .any(|direction| {
                layout
                    .ports(direction)
                    .iter()
                    .enumerate()
                    .any(|(i, port)| ports.is_active(direction, i) && !port.supports_64)
            });
        if f64 && narrow {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "activate",
                "an active port does not support 64-bit audio",
            ));
        }
        let can_activate_while_processing =
            PluginAudioPortsActivation::<Inactive>::new(self.plugin, false, Record::None)
                .is_some_and(|ports| ports.can_activate_while_processing());
        let scratch = Scratch::new(
            &layout,
            capacity,
            max,
            &ports,
            can_activate_while_processing,
        )
        .map_err(|_| too_large())?;
        Ok(Ready {
            layout,
            scratch,
            ports,
            f64,
            can_activate_while_processing,
            min: min as u32,
            max: max as u32,
            capacity,
        })
    }

    fn activate_inner(
        &mut self,
        width: FloatWidth,
        sample_rate: SampleRate,
        min: usize,
        max: usize,
        capacity: EventCapacity,
    ) -> Result<Processor, Error> {
        self.host_state.mark_used();
        let ready = self.prepare(width, min, max, capacity)?;
        let Some(activate) = self.plugin.get().activate else {
            return Err(Error::new(
                ErrorKind::Malformed,
                "activate",
                "the plugin has no activate",
            ));
        };
        #[cfg(feature = "unstable-drafts")]
        self.host_state.drafts.set_activating(true);
        // SAFETY: the plugin's own call, `[main-thread & !active]`; the frame counts fit `u32` (checked).
        let accepted = unsafe {
            activate(
                self.plugin.0.as_ptr(),
                sample_rate.get(),
                ready.min,
                ready.max,
            )
        };
        #[cfg(feature = "unstable-drafts")]
        self.host_state.drafts.set_activating(false);
        if !accepted {
            #[cfg(feature = "unstable-drafts")]
            self.host_state.drafts.release_scratch();
            return Err(Error::new(
                ErrorKind::Refused,
                "activate",
                "the plugin refused to activate",
            ));
        }
        Ok(self.install(ready))
    }

    /// Makes the activation's audio-thread role from what was prepared, after the plugin accepted.
    fn install(&mut self, ready: Ready) -> Processor {
        let (writer, losses) = tutti_rt_metrics::counter::<Losses>();
        let role = Arc::new(Role {
            can_activate_while_processing: ready.can_activate_while_processing,
            f64: ready.f64,
            span: Span::open(self.host_state.audio_totals()),
            plugin: self.plugin,
            extensions: self.extensions,
            host_state: Arc::clone(&self.host_state),
            min_frames: ready.min,
            max_frames: ready.max,
            capacity: ready.capacity,
            state: Mutex::new_initialized(RoleState {
                gone: false,
                processing: false,
                next_steady: None,
                scratch: ready.scratch,
                ports: ready.ports,
                refused: writer,
            }),
            layout: ready.layout,
            parked: MainThreadCell::new(self.host_state.threads.main),
        });
        self.role = Some(Arc::clone(&role));
        Processor {
            role,
            refused: losses,
            _control: ControlDrop::new(),
        }
    }
}

impl Plugin<Active> {
    /// Takes the audio-thread role on the plugin's own thread, which CLAP calls the main thread (an offline
    /// bounce), for as long as the [`AudioThread`] lives.
    ///
    /// Returns the [`AudioThread`] and the plugin, as `split_at_mut` returns two halves: one lifetime ties both
    /// borrows to the [`AudioThread`], so the plugin stays mutably borrowed while the [`AudioThread`] is used
    /// (it drops after the last use of either), whether or not the returned `&mut Plugin` is. The borrow keeps
    /// the plugin from being dropped, closed, deactivated or moved by name meanwhile, and the main-thread
    /// calls the app makes go through the returned `&mut Plugin`. A plugin swapped out of that borrow
    /// (`mem::replace`, `mem::swap`) and dropped meanwhile is torn down when this [`AudioThread`] ends. Hold the [`AudioThread`] for one block, as with [`Processor::enter`]. A
    /// processor on another thread uses [`Processor::enter`], which refuses on the plugin's thread.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when `processor` is not this plugin's current activation's (an ended
    /// activation's included), [`ErrorKind::Busy`] when the role is held.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::{Active, Plugin, Processor};
    ///
    /// fn block(plugin: &mut Plugin<Active>, processor: &mut Processor) -> Result<(), tutti_clap::Error> {
    ///     let (mut audio, plugin) = plugin.enter_on_main_thread(processor)?;
    ///     let processing = audio.start_processing()?;
    ///     // processing.process(..)?;
    ///     let _notices = plugin.take_notices(); // a main-thread call, through the returned borrow
    ///     Ok(())
    /// }
    /// # let _ = block;
    /// ```
    pub fn enter_on_main_thread<'a>(
        &'a mut self,
        processor: &'a mut Processor,
    ) -> Result<(AudioThread<'a>, &'a mut Plugin<Active>), Error> {
        let own = matches!(&self.inner.role, Some(role) if Arc::ptr_eq(role, &processor.role));
        if !own {
            return Err(static_error!(
                ErrorKind::InvalidInput,
                "take the audio-thread role",
                "the processor belongs to another plugin or activation"
            ));
        }
        let guard = processor.take(Thread::Plugin)?;
        Ok((
            AudioThread {
                role: &processor.role,
                refused: &processor.refused,
                guard: ManuallyDrop::new(guard),
                here: true,
            },
            self,
        ))
    }

    /// The plugin's parameters (`clap.params`), if it has them; `flush` is the audio thread's while the
    /// plugin is active ([`AudioThread::params`]).
    pub fn params(&mut self) -> Option<PluginParams<'_, Active>> {
        PluginParams::new(
            self.inner.plugin,
            self.inner.extensions.params,
            &self.inner.host_state,
            Flush::None,
        )
    }

    /// The plugin's latency (`clap.latency`), if it has it: `[main-thread & (being-activated | active)]`.
    pub fn latency(&mut self) -> Option<PluginLatency<'_, Active>> {
        PluginLatency::new(self.inner.plugin)
    }

    /// The plugin's voice info (`clap.voice-info`), if it has it: `[main-thread & active]`.
    pub fn voice_info(&mut self) -> Option<PluginVoiceInfo<'_, Active>> {
        PluginVoiceInfo::new(self.inner.plugin)
    }

    /// Deactivates the plugin (`[main-thread & active]`): takes the audio-thread role (waiting for a block
    /// another thread is processing; offline it is this thread's), stops processing if it is on, and
    /// deactivates. This activation's [`Processor`] then answers [`ErrorKind::Gone`].
    ///
    /// # Errors
    ///
    /// Gives the plugin back with [`ErrorKind::Busy`] when this thread itself forgot (`mem::forget`) an [`AudioThread`] of
    /// this plugin, because the wait could never end.
    ///
    /// `Failed<Active>` is `!Send`. It converts into [`Error`] (`?` does it), dropping the plugin;
    /// [`into_inner`](Failed::into_inner) keeps the plugin and [`into_parts`](Failed::into_parts) keeps both.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::{Active, Inactive, Plugin};
    ///
    /// // `Busy` only after this thread forgot an `AudioThread` (`mem::forget`); one of `enter_on_main_thread` borrows
    /// // the plugin, so `deactivate` does not compile while it lives.
    /// fn stop(plugin: Plugin<Active>) -> Plugin<Inactive> {
    ///     match plugin.deactivate() {
    ///         Ok(inactive) => inactive,
    ///         Err(busy) => busy.into_inner().deactivate().ok().expect("the role is free now"),
    ///     }
    /// }
    /// # let _ = stop;
    /// ```
    pub fn deactivate(self) -> Result<Plugin<Inactive>, Failed<Active>> {
        let mut inner = self.into_inner();
        match inner.deactivate(true, None) {
            Ok(()) => Ok(Plugin::wrap(inner)),
            Err(error) => Err(Failed::new(
                Plugin::wrap(inner),
                error,
                "the plugin was not deactivated",
            )),
        }
    }
}

/// A [`Plugin`] state that is the transition of a background job: [`Activating`] or [`Deactivating`].
#[cfg(feature = "unstable-drafts")]
pub trait Transition: State {}
#[cfg(feature = "unstable-drafts")]
impl Transition for Activating {}
#[cfg(feature = "unstable-drafts")]
impl Transition for Deactivating {}

#[cfg(feature = "unstable-drafts")]
impl<S: Transition> Plugin<S> {
    /// What the transition's job last reported (`background_progress.progress`).
    #[must_use]
    pub fn progress(&self) -> crate::ext::background_progress::Progress {
        self.inner
            .transition
            .as_ref()
            .map(|job| job.progress())
            .unwrap_or_default()
    }

    /// Cancels the transition's job: the plugin's `background_progress.is_canceled` answers true from now on.
    pub fn cancel(&self) {
        if let Some(job) = &self.inner.transition {
            job.cancel();
        }
    }
}

#[cfg(feature = "unstable-drafts")]
impl Plugin<Inactive> {
    /// Activates the plugin on a background thread (`clap.background-activation/1`): the plugin goes into the
    /// [`Activating`] state, and the [`ActivateJob`](crate::ActivateJob) is
    /// the call, for the app to run where it likes. The arguments are those of [`activate`](Self::activate);
    /// the ports are read and the scratch reserved here, on the main thread.
    ///
    /// # Errors
    ///
    /// As [`activate`](Self::activate), and [`ErrorKind::Unsupported`] when the plugin has no
    /// background-activation extension, [`ErrorKind::Malformed`] when it lacks
    /// `activate_from_background_thread`.
    pub fn activate_in_background<F: Float>(
        self,
        sample_rate: SampleRate,
        min_frames: Samples,
        max_frames: MaxBlock,
        events: EventCapacity,
    ) -> Result<
        (
            Plugin<Activating>,
            crate::ext::background_activation::ActivateJob,
        ),
        Failed<Inactive>,
    > {
        let (min, max) = match frame_counts(min_frames, max_frames) {
            Ok(counts) => counts,
            Err(reason) => {
                return Err(Failed::new(
                    self,
                    Error::new(
                        ErrorKind::InvalidInput,
                        "activate in the background",
                        reason,
                    ),
                    "the plugin was not activated",
                ));
            }
        };
        let mut inner = self.into_inner();
        match inner.begin_activation(F::WIDTH, sample_rate, min, max, events) {
            Ok(job) => Ok((Plugin::wrap(inner), job)),
            Err(error) => Err(Failed::new(
                Plugin::wrap(inner),
                error,
                "the plugin was not activated",
            )),
        }
    }
}

#[cfg(feature = "unstable-drafts")]
impl Inner {
    fn begin_activation(
        &mut self,
        width: FloatWidth,
        sample_rate: SampleRate,
        min: usize,
        max: usize,
        capacity: EventCapacity,
    ) -> Result<crate::ext::background_activation::ActivateJob, Error> {
        use clap_sys::ext::draft::background_activation::{
            CLAP_EXT_BACKGROUND_ACTIVATION, clap_plugin_background_activation,
        };
        let view = crate::ext::View::<clap_plugin_background_activation>::lookup(
            self.plugin,
            &[CLAP_EXT_BACKGROUND_ACTIVATION],
        )
        .ok_or_else(|| {
            Error::new(
                ErrorKind::Unsupported,
                "activate",
                "the plugin has no background-activation extension",
            )
        })?;
        let call = view.ext().activate_from_background_thread.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                "activate",
                "the plugin has no activate_from_background_thread",
            )
        })?;
        self.host_state.mark_used();
        let ready = self.prepare(width, min, max, capacity)?;
        let job = crate::ext::background_progress::Job::new();
        self.transition = Some(Arc::clone(&job));
        *self.host_state.drafts.jobs.activation.lock() = Some(Arc::clone(&job));
        Ok(crate::ext::background_activation::ActivateJob {
            plugin: self.plugin,
            host_state: Arc::clone(&self.host_state),
            job,
            call,
            rate: sample_rate.get(),
            min: ready.min,
            max: ready.max,
            ready,
            _not_sync: PhantomData,
        })
    }
}

#[cfg(feature = "unstable-drafts")]
impl Plugin<Activating> {
    /// The plugin's latency (`clap.latency`), if it has it and the activation has run and succeeded:
    /// `[main-thread & (being-activated | active)]` holds only then. `None` while the job runs or before it
    /// ran, and after a refused activation (never an error: the plugin is not asked).
    pub fn latency(&mut self) -> Option<PluginLatency<'_, Activating>> {
        use crate::ext::background_activation::Outcome;
        let job = self.inner.transition.as_ref()?;
        // `try_lock`: a running call holds the lock for its whole length.
        let done = matches!(
            job.call.try_lock()?.outcome,
            Some(Outcome::Activated(Ok(_)))
        );
        if !done {
            return None;
        }
        PluginLatency::new(self.inner.plugin)
    }

    /// Takes what the job came to: the activated plugin and its [`Processor`].
    ///
    /// The token must be this plugin's own job. Another job's token gives the plugin back unchanged, still
    /// activating, with its own job untouched ([`Unfinished::WrongJob`]).
    ///
    /// # Errors
    ///
    /// [`Unfinished::Failed`] gives the plugin back inactive: the error the job came to
    /// ([`ErrorKind::Refused`] when the plugin refused, [`ErrorKind::Busy`] when it ran on a thread holding
    /// the plugin's audio-thread role, [`ErrorKind::Gone`] when it never ran); a refusal also ends the
    /// scratch reservation the plugin made.
    pub fn finish(
        self,
        done: crate::ext::background_activation::Activated,
    ) -> Result<(Plugin<Active>, Processor), Unfinished<Inactive, Activating>> {
        use crate::ext::background_activation::Outcome;
        let mut inner = self.into_inner();
        let own = match &inner.transition {
            Some(job) if Arc::ptr_eq(job, &done.job) => Arc::clone(job),
            _ => {
                return Err(Unfinished::WrongJob(Failed::new(
                    Plugin::wrap(inner),
                    Error::new(
                        ErrorKind::InvalidInput,
                        "activate",
                        "the job is not this plugin's activation",
                    ),
                    "the activation did not finish",
                )));
            }
        };
        inner.transition = None;
        *inner.host_state.drafts.jobs.activation.lock() = None;
        let outcome = own.call.lock().outcome.take();
        let failed = |inner: Box<Inner>, error| {
            Unfinished::Failed(Failed::new(
                Plugin::wrap(inner),
                error,
                "the plugin was not activated",
            ))
        };
        match outcome {
            Some(Outcome::Activated(Ok(ready))) => {
                let processor = inner.install(ready);
                Ok((Plugin::wrap(inner), processor))
            }
            Some(Outcome::Activated(Err(error))) => {
                inner.host_state.drafts.release_scratch();
                Err(failed(inner, error))
            }
            _ => Err(failed(
                inner,
                Error::new(ErrorKind::Gone, "activate", "the job did not run"),
            )),
        }
    }
}

/// Why [`Plugin::<Activating>::finish`](Plugin::finish) or [`Plugin::<Deactivating>::finish`](Plugin::finish)
/// gave the plugin back: the plugin in the state it returned to, or unchanged in its transition.
///
/// `Back` is the state before the transition and `Still` the transition itself. `Display` says the job did not
/// finish and the cause is the [source](std::error::Error::source).
#[cfg(feature = "unstable-drafts")]
#[non_exhaustive]
pub enum Unfinished<Back: State, Still: State> {
    /// The job came to an error; the plugin is back in the state before the transition.
    Failed(Failed<Back>),
    /// The token is another job's ([`ErrorKind::InvalidInput`]); the plugin is unchanged, still in its
    /// transition.
    WrongJob(Failed<Still>),
}

#[cfg(feature = "unstable-drafts")]
impl<Back: State, Still: State> fmt::Debug for Unfinished<Back, Still> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed(failed) => f.debug_tuple("Failed").field(failed).finish(),
            Self::WrongJob(wrong) => f.debug_tuple("WrongJob").field(wrong).finish(),
        }
    }
}

#[cfg(feature = "unstable-drafts")]
impl<Back: State, Still: State> Unfinished<Back, Still> {
    /// Why the transition did not finish.
    #[must_use]
    pub fn error(&self) -> &Error {
        match self {
            Self::Failed(failed) => failed.error(),
            Self::WrongJob(wrong) => wrong.error(),
        }
    }

    /// The plugin: `Ok` in the state it went back to, `Err` unchanged in its transition (the token was
    /// another job's). The cause is dropped.
    ///
    /// # Errors
    ///
    /// `Err` is not a failure: it holds the plugin still in its transition.
    pub fn into_inner(self) -> Result<Plugin<Back>, Plugin<Still>> {
        self.into_parts().0
    }

    /// The plugin, as [`into_inner`](Self::into_inner) gives it, and the cause.
    pub fn into_parts(self) -> (Result<Plugin<Back>, Plugin<Still>>, Error) {
        match self {
            Self::Failed(failed) => {
                let (plugin, error) = failed.into_parts();
                (Ok(plugin), error)
            }
            Self::WrongJob(wrong) => {
                let (plugin, error) = wrong.into_parts();
                (Err(plugin), error)
            }
        }
    }
}

#[cfg(feature = "unstable-drafts")]
impl<Back: State, Still: State> fmt::Display for Unfinished<Back, Still> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the job did not finish")
    }
}

#[cfg(feature = "unstable-drafts")]
impl<Back: State, Still: State> std::error::Error for Unfinished<Back, Still> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.error())
    }
}

#[cfg(feature = "unstable-drafts")]
impl Plugin<Active> {
    /// Deactivates the plugin on a background thread (`clap.background-activation/1`): the plugin goes into
    /// the [`Deactivating`] state, and the [`DeactivateJob`](crate::DeactivateJob)
    /// is the call, for the app to run where it likes.
    ///
    /// # Errors
    ///
    /// Gives the plugin back: [`ErrorKind::Busy`] when this thread forgot an [`AudioThread`] of the plugin,
    /// [`ErrorKind::Unsupported`] when the plugin has no background-activation extension,
    /// [`ErrorKind::Malformed`] when it lacks `deactivate_from_background_thread`.
    pub fn deactivate_in_background(
        self,
    ) -> Result<
        (
            Plugin<Deactivating>,
            crate::ext::background_activation::DeactivateJob,
        ),
        Failed<Active>,
    > {
        use clap_sys::ext::draft::background_activation::{
            CLAP_EXT_BACKGROUND_ACTIVATION, clap_plugin_background_activation,
        };
        let mut inner = self.into_inner();
        let refusal = if inner.host_state.threads.holds_via_enter() {
            Some((
                ErrorKind::Busy,
                "this thread holds the plugin's audio-thread role",
            ))
        } else {
            None
        };
        let view = crate::ext::View::<clap_plugin_background_activation>::lookup(
            inner.plugin,
            &[CLAP_EXT_BACKGROUND_ACTIVATION],
        );
        let missing = if view.is_some() {
            (
                ErrorKind::Malformed,
                "the plugin has no deactivate_from_background_thread",
            )
        } else {
            (
                ErrorKind::Unsupported,
                "the plugin has no background-activation extension",
            )
        };
        let call = view.and_then(|view| view.ext().deactivate_from_background_thread);
        let role = inner.role.clone();
        let (call, role) = match (refusal, call, role) {
            (None, Some(call), Some(role)) => (call, role),
            (refusal, _, _) => {
                let (kind, reason) = refusal.unwrap_or(missing);
                return Err(Failed::new(
                    Plugin::wrap(inner),
                    Error::new(kind, "deactivate in the background", reason),
                    "the plugin was not deactivated",
                ));
            }
        };
        let job = crate::ext::background_progress::Job::new();
        inner.transition = Some(Arc::clone(&job));
        *inner.host_state.drafts.jobs.activation.lock() = Some(Arc::clone(&job));
        let deactivation = crate::ext::background_activation::DeactivateJob {
            plugin: inner.plugin,
            host_state: Arc::clone(&inner.host_state),
            role,
            job,
            call,
            _not_sync: PhantomData,
        };
        Ok((Plugin::wrap(inner), deactivation))
    }
}

#[cfg(feature = "unstable-drafts")]
impl Plugin<Deactivating> {
    /// Takes what the job came to: the inactive plugin.
    ///
    /// The token must be this plugin's own job. Another job's token gives the plugin back unchanged, still
    /// deactivating, with its own job untouched ([`Unfinished::WrongJob`]). A job that never
    /// ran is canceled and closed, and the plugin comes back active.
    ///
    /// # Errors
    ///
    /// [`Unfinished::Failed`] gives the plugin back active: [`ErrorKind::Busy`] when the job
    /// ran on a thread holding the plugin's audio-thread role, [`ErrorKind::Gone`] when it never ran.
    pub fn finish(
        self,
        done: crate::ext::background_activation::Deactivated,
    ) -> Result<Plugin<Inactive>, Unfinished<Active, Deactivating>> {
        use crate::ext::background_activation::Outcome;
        let mut inner = self.into_inner();
        let own = match &inner.transition {
            Some(job) if Arc::ptr_eq(job, &done.job) => Arc::clone(job),
            _ => {
                return Err(Unfinished::WrongJob(Failed::new(
                    Plugin::wrap(inner),
                    Error::new(
                        ErrorKind::InvalidInput,
                        "deactivate",
                        "the job is not this plugin's deactivation",
                    ),
                    "the deactivation did not finish",
                )));
            }
        };
        inner.transition = None;
        *inner.host_state.drafts.jobs.activation.lock() = None;
        // A job that never ran is closed here, so it never will.
        own.close(true);
        let outcome = own.call.lock().outcome.take();
        let failed = |inner: Box<Inner>, error| {
            Unfinished::Failed(Failed::new(
                Plugin::wrap(inner),
                error,
                "the plugin was not deactivated",
            ))
        };
        match outcome {
            Some(Outcome::Deactivated(Ok(()))) => {
                inner.role = None;
                Ok(Plugin::wrap(inner))
            }
            Some(Outcome::Deactivated(Err(error))) => Err(failed(inner, error)),
            _ => Err(failed(
                inner,
                Error::new(ErrorKind::Gone, "deactivate", "the job did not run"),
            )),
        }
    }
}

/// The counters of a [`Plugin`], from [`Plugin::counts`]: cumulative since the plugin was created, never reset
/// on read.
///
/// An event is counted once, where it happens: the main-thread readings are here and the audio-thread ones
/// are in [`ProcessorCounts`], so a sum of the two does not count anything twice. A call is counted in one
/// field only: a plugin that makes a call from the wrong thread has a bug, and a call refused for a borrowed
/// state is the app's own guard at work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Counts {
    /// `[main-thread]` host callbacks of this plugin refused for the thread they were made on: from another
    /// thread, or from inside `process`. (An `[audio-thread]` callback made off the audio thread is in
    /// [`ProcessorCounts::wrong_thread_calls`].)
    pub wrong_thread_calls: u64,
    /// Panics on the main side that were caught and stopped: in a `[main-thread]` host callback, and in the
    /// app's `Write` or `Read` that a state stream ran. (A panic on the audio side is in
    /// [`ProcessorCounts::panics`].)
    pub panics: u64,
    /// `[main-thread]` host callbacks refused because the state they need was borrowed: the app held a
    /// [`Timers`] or [`Fds`] guard (a timer or descriptor registration, a `track_info.get`, a mini-curve
    /// hints `get` and any command a callback queues all need that state), or the call was re-entrant (made
    /// from inside an app trait object that was running). The plugin did nothing wrong, and the call answered
    /// its refusal (false, or a registration that was not made).
    pub busy_calls: u64,
    /// Commands the plugin made that were lost: the queue was full, or it copied more than
    /// [`Host::with_max_command_bytes`], or the binding could not read it (a location kind CLAP does not
    /// define, a string that is not UTF-8).
    pub host_events_lost: Losses,
    /// `clap.log` messages that [`plugin_logs`](Plugin::plugin_logs) does not hold:
    /// `lost` to a full queue or the host's message limit, `refused` for a null or non-UTF-8 message.
    pub plugin_logs_lost: Losses,
    /// Events the plugin pushed that a [`flush`](PluginParams::flush) on the inactive
    /// plugin refused. (The events a `process` or an audio flush refused are in
    /// [`ProcessorCounts::events_lost`].)
    pub flush_events_lost: Losses,
}

/// The counters of one activation, from [`Processor::counts`]: cumulative from [`activate`](Plugin::activate)
/// to the deactivation, never reset on read, and final from then on. The audio-thread readings are here and
/// only here; [`Counts`] holds the main-thread ones. A call made while no activation lives is in neither.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProcessorCounts {
    /// `[audio-thread]` host callbacks of this plugin refused for the thread they were made on: outside a
    /// `process` or task call, or from a thread that does not hold the role. Not counted in
    /// [`Counts::wrong_thread_calls`].
    pub wrong_thread_calls: u64,
    /// Panics on the audio side that were caught and stopped: in a host callback made inside `process` or on
    /// a thread-pool task. Not counted in [`Counts::panics`].
    pub panics: u64,
    /// Events the plugin pushed that [`OutEvents`](crate::OutEvents) refused: a full list, or an
    /// event out of order, at or past the block, or outside CLAP's ranges.
    pub events_lost: Losses,
}

/// One activation's part of the instance's audio-side totals: from the totals at activation to those at
/// deactivation.
#[derive(Debug)]
pub(crate) struct Span {
    from: [u64; 2],
    to: OnceLock<[u64; 2]>,
}

impl Span {
    pub(crate) fn open(totals: [u64; 2]) -> Self {
        Self {
            from: totals,
            to: OnceLock::new(),
        }
    }

    /// Ends the span at `totals`; only the first end counts.
    pub(crate) fn close(&self, totals: [u64; 2]) {
        let _ = self.to.set(totals);
    }

    /// What was counted inside the span, when the totals are `now`.
    fn within(&self, now: [u64; 2]) -> [u64; 2] {
        let to = self.to.get().copied().unwrap_or(now);
        [0, 1].map(|i| to[i].saturating_sub(self.from[i]))
    }
}

impl Role {
    fn counts(&self, refused: &Counter<Losses>) -> ProcessorCounts {
        let [wrong_thread_calls, panics] = self.span.within(self.host_state.audio_totals());
        ProcessorCounts {
            wrong_thread_calls,
            panics,
            events_lost: refused.get(),
        }
    }
}

/// The audio-thread half of an activated plugin: `Send + Sync`, so it moves to the audio callback.
///
/// It holds the activation's role and the scratch reserved at [`activate`](Plugin::activate), and nothing of
/// the app's: dropping it on the audio thread, at a stream's teardown, runs no app code. Dropping it inside a
/// realtime scope is a debug-build panic.
///
/// The last owner of the activation frees its scratch (the memory `process` builds the C events in), which
/// is the [`Plugin`]'s drop or this one's, whichever is later. Send it out of the audio callback, and drop it
/// on a control thread after the stream has stopped.
///
/// # Panics
///
/// Dropping it inside an audio block (`tutti_rt_scope::RtScope`) panics in a debug build and is not checked in
/// a release build.
///
/// # Examples
///
/// ```
/// use tutti_clap::Processor;
///
/// // A `Processor` is `Send + Sync`: it moves to the thread that runs the audio callback.
/// fn is_send<T: Send + Sync>() {}
/// is_send::<Processor>();
/// ```
pub struct Processor {
    role: Arc<Role>,
    refused: Counter<Losses>,
    _control: ControlDrop<Processor>,
}

impl fmt::Debug for Processor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Processor").finish_non_exhaustive()
    }
}

impl Processor {
    /// Takes the audio-thread role for one block, without waiting.
    ///
    /// Hold the [`AudioThread`] for one block: a caller that keeps it across blocks makes
    /// [`deactivate`](Plugin::deactivate) and the drop of the plugin wait that long.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Gone`] when the activation has ended, [`ErrorKind::Busy`] when the role is held (the main
    /// thread is deactivating), [`ErrorKind::WrongThread`] when this is the plugin's own main thread: not
    /// transient, so a caller that gets it never gets anything else on that thread. A thread that is both
    /// main and audio thread (an offline bounce) takes the role there with
    /// `Plugin::enter_on_main_thread(&mut processor)`, whose [`AudioThread`] also keeps the plugin borrowed; an app
    /// whose audio callback runs on the plugin's own thread has the other remedy, to run the callback on
    /// another thread.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::ErrorKind;
    /// use tutti_clap::Processor;
    ///
    /// fn block(processor: &mut Processor) -> bool {
    ///     match processor.enter() {
    ///         Ok(mut audio) => {
    ///             let _ = audio.start_processing(); // then `process` the block
    ///             true
    ///         } // the role is released here
    ///         Err(e) if matches!(e.kind(), ErrorKind::Gone | ErrorKind::Busy) => false, // output silence
    ///         Err(_) => false,
    ///     }
    /// }
    /// # let _ = block;
    /// ```
    pub fn enter(&mut self) -> Result<AudioThread<'_>, Error> {
        let guard = self.take(Thread::Audio)?;
        Ok(AudioThread {
            role: &self.role,
            refused: &self.refused,
            guard: ManuallyDrop::new(guard),
            here: false,
        })
    }

    /// Takes the role's lock and records the holder, for a thread of the given kind.
    fn take(&self, thread: Thread) -> Result<MutexGuard<'_, RoleState>, Error> {
        let role = &*self.role;
        let Some(guard) = role.state.try_lock() else {
            return Err(static_error!(
                ErrorKind::Busy,
                "take the audio-thread role",
                "the audio-thread role is held"
            ));
        };
        if guard.gone {
            return Err(static_error!(
                ErrorKind::Gone,
                "take the audio-thread role",
                "the plugin was deactivated"
            ));
        }
        if thread == Thread::Audio && role.host_state.threads.main.is_current() {
            return Err(static_error!(
                ErrorKind::WrongThread,
                "take the audio-thread role",
                "this is the plugin's own thread; take the role here with Plugin::enter_on_main_thread(&mut processor), or run the audio callback on another thread"
            ));
        }
        role.host_state.threads.hold(true);
        Ok(guard)
    }

    /// The counters of this activation: cumulative, never reset on read.
    #[must_use]
    pub fn counts(&self) -> ProcessorCounts {
        self.role.counts(&self.refused)
    }
}

/// The audio-thread role, held: CLAP's `[audio-thread]` calls.
///
/// It is made by [`Processor::enter`] (on another thread than the plugin's) or [`Plugin::enter_on_main_thread`] (on
/// the plugin's own, borrowing it) and releases the role when dropped.
///
/// Forgetting it (`mem::forget`, a leaked `Rc` cycle) leaves the role held for good, as forgetting a
/// `std::sync::MutexGuard` leaves its lock held: every later [`Processor::enter`] answers
/// [`ErrorKind::Busy`] and the drop of the [`Plugin`] waits forever. That is a deadlock, not undefined
/// behaviour; [`Plugin::close`] never waits and gives the plugin back instead.
///
/// It is `!Send` and `!Sync` (it holds the role's lock guard), and so is every extension view taken from it.
///
/// # Panics
///
/// Dropping it never panics. A [`Plugin`] dropped on the thread that holds an [`enter_on_main_thread`](Plugin::enter_on_main_thread)
/// one is parked, and this drop tears it down (see [`Plugin`]).
///
/// # Examples
///
/// ```
/// use tutti_clap::Processor;
///
/// fn one_block(processor: &mut Processor) -> Result<(), tutti_clap::Error> {
///     let mut audio = processor.enter()?; // takes the role (on a thread that is not the plugin's main thread)
///     let processing = audio.start_processing()?; // reaches the plugin only when it is not processing
///     // processing.process(..)?;
///     Ok(()) // `audio` drops: the role is free for `deactivate`
/// }
/// # let _ = one_block;
/// ```
pub struct AudioThread<'a> {
    role: &'a Role,
    refused: &'a Counter<Losses>,
    guard: ManuallyDrop<MutexGuard<'a, RoleState>>,
    /// Made by `enter_on_main_thread`, on the plugin's own thread.
    here: bool,
}

/// What kind of thread takes the role: another one than the plugin's, or the plugin's own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Thread {
    Audio,
    Plugin,
}

impl fmt::Debug for AudioThread<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioThread")
            .field("processing", &self.guard.processing)
            .finish_non_exhaustive()
    }
}

impl Drop for AudioThread<'_> {
    fn drop(&mut self) {
        self.role.host_state.threads.release();
        // SAFETY: dropped once, here, and `self.guard` is not used again.
        unsafe { ManuallyDrop::drop(&mut self.guard) };
        // A plugin dropped on this thread while it held the role (one taken out of the `&mut Plugin` that
        // `enter_on_main_thread` returned) waits here: the role is free, and this is the plugin's own thread, so its
        // teardown runs now, in the order a drop runs it.
        if self.here
            && let Some(inner) = self.role.parked.take()
        {
            let _ = inner.finish(true);
        }
    }
}

impl<'a> AudioThread<'a> {
    /// Starts processing (`start_processing`, `[audio-thread & active & !processing]`) unless the plugin is
    /// processing already, and gives the handle that processes blocks.
    ///
    /// The plugin keeps processing after the [`Processing`] drops, and across role holders, until
    /// [`stop_processing`](Self::stop_processing) or deactivation: a callback calls this once per block, and
    /// only the first call reaches the plugin.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin returns false, [`ErrorKind::Malformed`] when it has no
    /// `start_processing`.
    pub fn start_processing(&mut self) -> Result<Processing<'_, 'a>, Error> {
        if !self.guard.processing {
            let _call = self.role.host_state.threads.audio_call();
            let plugin = self.role.plugin;
            let Some(start) = plugin.get().start_processing else {
                return Err(static_error!(
                    ErrorKind::Malformed,
                    "start processing",
                    "the plugin has no start_processing"
                ));
            };
            // SAFETY: the plugin's own call; this thread holds the audio-thread role.
            if !unsafe { start(plugin.0.as_ptr()) } {
                return Err(static_error!(
                    ErrorKind::Refused,
                    "start processing",
                    "the plugin returned false"
                ));
            }
            self.guard.processing = true;
        }
        Ok(Processing { audio: self })
    }

    /// Stops processing (`stop_processing`, `[audio-thread & active & processing]`); nothing when the plugin
    /// is not processing.
    pub fn stop_processing(&mut self) {
        if !self.guard.processing {
            return;
        }
        let _call = self.role.host_state.threads.audio_call();
        let plugin = self.role.plugin;
        if let Some(stop) = plugin.get().stop_processing {
            // SAFETY: the plugin's own call; this thread holds the audio-thread role.
            unsafe { stop(plugin.0.as_ptr()) };
        }
        self.guard.processing = false;
    }

    /// `reset` (`[audio-thread & active]`): clears the plugin's state, and lets the next block's steady time
    /// go backward (plugin.h:87).
    pub fn reset(&mut self) {
        let _call = self.role.host_state.threads.audio_call();
        let plugin = self.role.plugin;
        if let Some(reset) = plugin.get().reset {
            // SAFETY: the plugin's own call; this thread holds the audio-thread role.
            unsafe { reset(plugin.0.as_ptr()) };
        }
        self.guard.next_steady = None;
    }

    /// Whether the plugin is processing.
    #[must_use]
    pub fn is_processing(&self) -> bool {
        self.guard.processing
    }

    /// The counters of the [`Processor`] this guard borrows, as [`Processor::counts`].
    #[must_use]
    pub fn counts(&self) -> ProcessorCounts {
        self.role.counts(self.refused)
    }

    /// What `get_extension` gives for `id`, with the contract of [`Plugin::raw_extension`]; the extension's
    /// `[audio-thread]` functions may be called while this thread holds the role.
    pub fn raw_extension(&mut self, id: &CStr) -> Option<RawInterface<'_>> {
        raw_extension(self.role.plugin, id)
    }

    /// The plugin's parameters in the audio context (`clap.params`), if it has them: `flush` is
    /// `[audio-thread]` here, in the activation's scratch.
    pub fn params(&mut self) -> Option<PluginParams<'_, Audio>> {
        let role = self.role;
        let state: &mut RoleState = &mut self.guard;
        PluginParams::new(
            role.plugin,
            role.extensions.params,
            &role.host_state,
            Flush::Audio {
                capacity: role.capacity,
                state,
            },
        )
    }

    /// The plugin's tail in the audio context (`clap.tail`), if it has it: `get` is `[audio-thread]` here.
    pub fn tail(&mut self) -> Option<PluginTail<'_, Audio>> {
        PluginTail::new(
            self.role.plugin,
            self.role.extensions.tail,
            &self.role.host_state,
        )
    }

    /// The plugin's port activation in the audio context, if it has it: `set_active` is `[audio-thread]`
    /// here, and refused unless the plugin said it can activate ports while processing.
    pub fn audio_ports_activation(&mut self) -> Option<PluginAudioPortsActivation<'_, Audio>> {
        let role = self.role;
        PluginAudioPortsActivation::new(
            role.plugin,
            role.can_activate_while_processing,
            Record::Activation {
                host_state: &role.host_state,
                layout: &role.layout,
                flags: &self.guard.ports,
                f64: role.f64,
            },
        )
    }

    /// The plugin's flush events in the audio context (`clap.flush-events/1`), if it has them: `flush` is
    /// `[audio-thread & active]` here, in the activation's scratch.
    #[cfg(feature = "unstable-drafts")]
    pub fn flush_events(
        &mut self,
    ) -> Option<crate::ext::flush_events::PluginFlushEvents<'_, Audio>> {
        let role = self.role;
        let state: &mut RoleState = &mut self.guard;
        crate::ext::flush_events::PluginFlushEvents::new(
            role.plugin,
            &role.host_state,
            Flush::Audio {
                capacity: role.capacity,
                state,
            },
        )
    }

    /// The plugin's gain adjustment metering (`clap.gain-adjustment-metering/0`), if it has it: `get` is
    /// `[audio-thread]`.
    #[cfg(feature = "unstable-drafts")]
    pub fn gain_adjustment_metering(
        &mut self,
    ) -> Option<crate::ext::gain_adjustment_metering::PluginGainAdjustmentMetering<'_, Audio>> {
        crate::ext::gain_adjustment_metering::PluginGainAdjustmentMetering::new(
            self.role.plugin,
            &self.role.host_state,
        )
    }
}

/// The audio thread's handle while the plugin is processing, from
/// [`AudioThread::start_processing`]: the only way to [`process`](Self::process) a block.
///
/// It borrows the [`AudioThread`], so nothing stops the plugin while it lives. Dropping it leaves the plugin
/// processing: [`AudioThread::stop_processing`] stops it.
pub struct Processing<'t, 'a> {
    audio: &'t mut AudioThread<'a>,
}

impl fmt::Debug for Processing<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Processing").finish_non_exhaustive()
    }
}

impl Processing<'_, '_> {
    /// Processes one block (`[audio-thread & active & processing]`).
    ///
    /// Nothing is allocated. A block carries the active ports only (see
    /// [`PluginAudioPortsActivation`](crate::PluginAudioPortsActivation)); the binding gives an inactive one
    /// zeros of its own. Before the plugin is called, the arguments are checked against what the plugin
    /// declared at activation, and the call is refused with [`ErrorKind::InvalidInput`] when: the frame
    /// count is outside the activation's `[min, max]`; the buffers differ in number from the active ports, or
    /// a buffer from its port in channel count; a buffer does not hold exactly `frames`, or its latency does
    /// not fit a `u32`; `F` is `f64` in an activation for 32-bit audio; an `InPlace` input is not a declared
    /// pair of an active output of this call; the input events are for another block length, number more than
    /// the activation's capacity, hold a value outside CLAP's range, or are a raw event of CLAP's core space
    /// (with the drafts, one of a draft's space); or the steady time does not fit an `i64` or goes backward
    /// (it may only after [`reset`](AudioThread::reset) and at a new activation).
    ///
    /// # Errors
    ///
    /// The refusals above, and [`ErrorKind::Refused`] when the plugin returns `CLAP_PROCESS_ERROR`: the output buffers then hold what
    /// the plugin wrote before it failed, and the caller must discard them (process.h gives them no meaning).
    ///
    /// # Examples
    ///
    /// One block of stereo output, with the list the plugin's events go to:
    ///
    /// ```
    /// use tutti_clap::AudioBufferMut;
    /// use tutti_clap::AudioThread;
    /// use tutti_clap::{OutEvents, Process, ProcessStatus};
    /// use tutti_clap::tutti_buffers::{ChannelCount, PlanesMut};
    /// use tutti_clap::tutti_units::{Frame, Samples};
    ///
    /// fn run(
    ///     audio: &mut AudioThread<'_>,
    ///     out_events: &mut OutEvents,
    ///     start: u64,
    /// ) -> Result<(), Box<dyn std::error::Error>> {
    ///     let mut data = [0.0f32; 2 * 64]; // planar: 64 frames of channel 0, then of channel 1
    ///     let mut out = [AudioBufferMut::from(PlanesMut::new(&mut data, ChannelCount::STEREO)?)];
    ///     let status = audio.start_processing()?.process(
    ///         Process::<f32>::new(Samples::new(64))
    ///             .steady_time(Frame::new(start))
    ///             .audio_outputs(&mut out)
    ///             .out_events(out_events),
    ///     )?;
    ///     if status == ProcessStatus::Sleep {
    ///         // the plugin has nothing to do until it gets input or asks with `Requests::PROCESS`
    ///     }
    ///     for event in out_events.iter() {
    ///         let _ = event; // read before the next block empties the list
    ///     }
    ///     Ok(())
    /// }
    /// # let _ = run;
    /// ```
    pub fn process<F: tutti_buffers::Float>(
        &mut self,
        process: crate::process::Process<'_, '_, '_, F>,
    ) -> Result<crate::process::ProcessStatus, Error> {
        let audio = &mut *self.audio;
        let _call = audio.role.host_state.threads.audio_call();
        run_process(audio.role, &mut audio.guard, process)
    }
}
