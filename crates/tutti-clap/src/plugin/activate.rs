//! Activating an inactive plugin: what is read and reserved first, and the activation made after.

use super::activation::{Activation, ActivationState};
use super::audio_thread::Processor;
use super::counts::Span;
use super::layout::PortLayout;
use super::layout::read_layout;
use super::states::{Active, Inactive};
use super::{Inner, Plugin};
use crate::error::{Error, ErrorKind, Failed};
use crate::events::EventCapacity;
use crate::ext::audio_ports::Direction;
use crate::ext::audio_ports_activation::{PluginAudioPortsActivation, Record};
use crate::port_activation::ActiveFlags;
use crate::process::Scratch;
use std::sync::Arc;
use tutti_buffers::MaxBlock;
use tutti_buffers::{Float, FloatWidth};
use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::MainThreadCell;
use tutti_rt_scope::ControlDrop;
use tutti_units::Samples;
use tutti_units::{Losses, SampleRate};

/// What an activation needs besides the plugin's own `activate`, prepared on the main thread: the
/// ports the plugin declared, the scratch `process` runs in, and what the activation will be.
pub(crate) struct Ready {
    layout: PortLayout,
    scratch: Scratch,
    ports: ActiveFlags,
    f64: bool,
    can_activate_while_processing: bool,
    pub(super) min: u32,
    pub(super) max: u32,
    capacity: EventCapacity,
}

/// The frame counts of an activation, or why they are not CLAP's (plugin.h:61-67).
pub(super) fn frame_counts(
    min_frames: Samples,
    max_frames: MaxBlock,
) -> Result<(usize, usize), &'static str> {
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

impl Plugin<Inactive> {
    /// Gets the plugin ready to process audio at a sample rate and a largest block.
    ///
    /// It returns the main thread's [`Plugin<Active>`] and the audio thread's [`Processor`]. This
    /// calls CLAP's `activate` (`[main-thread & !active]`).
    ///
    /// - `min_frames` and `max_frames` are the smallest and largest block `process` will be given,
    ///   both in `1..=i32::MAX` (plugin.h:61-67), with `min_frames <= max_frames`.
    /// - `events` is the most input events, and raw-event bytes, one `process` takes. The C event
    ///   structs the plugin reads are built in memory reserved here, so the audio thread allocates
    ///   nothing.
    /// - The plugin's audio ports are read here, and every `process` is checked against them.
    /// - `F` is the widest sample type the activation takes. `f32` blocks are always legal. `f64`
    ///   ones need `activate::<f64>`, and `CLAP_AUDIO_PORT_SUPPORTS_64BITS` on every *active* port.
    ///
    /// # Errors
    ///
    /// Returns the plugin, still inactive, in a `Failed<Inactive>`:
    ///
    /// - [`ErrorKind::InvalidInput`] if a frame count is outside the range, or the buffers need
    ///   more memory than there is;
    /// - [`ErrorKind::Refused`] if the plugin's `activate` returns false;
    /// - [`ErrorKind::Malformed`] if its ports cannot be read, or one declares more channels than a
    ///   buffer has;
    /// - [`ErrorKind::Unsupported`] if `F` is `f64` and an active port takes 32-bit audio only.
    ///
    /// `Failed` is `!Send` (it has the plugin). It converts into [`Error`] (`?` does it), dropping
    /// the plugin. [`into_inner`](Failed::into_inner) keeps the plugin and
    /// [`into_parts`](Failed::into_parts) keeps both.
    ///
    /// # Examples
    ///
    /// A refused activation returns the inactive plugin, so you can try again:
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
    ///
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
    /// Reads the ports and reserves everything `process` needs, before the plugin is activated, so
    /// a failure leaves it inactive.
    pub(super) fn prepare(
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
        self.host_state.threads.set_activating(true);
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
        self.host_state.threads.set_activating(false);
        if !accepted {
            #[cfg(feature = "unstable-drafts")]
            self.host_state.release_scratch();
            return Err(Error::new(
                ErrorKind::Refused,
                "activate",
                "the plugin refused to activate",
            ));
        }
        Ok(self.install(ready))
    }

    /// Makes the activation from what was prepared, after the plugin accepted.
    pub(super) fn install(&mut self, ready: Ready) -> Processor {
        let (writer, losses) = tutti_rt_metrics::counter::<Losses>();
        let activation = Arc::new(Activation {
            can_activate_while_processing: ready.can_activate_while_processing,
            f64: ready.f64,
            span: Span::open(self.host_state.audio_totals()),
            plugin: self.plugin,
            extensions: self.extensions,
            host_state: Arc::clone(&self.host_state),
            min_frames: ready.min,
            max_frames: ready.max,
            capacity: ready.capacity,
            state: Mutex::new_initialized(ActivationState {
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
        self.activation = Some(Arc::clone(&activation));
        Processor {
            activation,
            refused: losses,
            _control: ControlDrop::new(),
        }
    }
}
