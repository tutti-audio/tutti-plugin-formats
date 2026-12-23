//! The audio-thread half of one activation.

use super::counts::Span;
use super::layout::PortLayout;
use super::{Inner, PluginPtr};
use crate::events::EventCapacity;
use crate::ext::Extensions;
use crate::host_state::HostState;
use crate::port_activation::ActiveFlags;
use crate::process::Scratch;
use std::sync::Arc;
use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::MainThreadCell;
use tutti_rt_metrics::CounterWriter;
use tutti_units::Losses;

/// What the holder of the audio-thread role reads and writes, behind the role's lock.
pub(crate) struct ActivationState {
    pub(crate) gone: bool,
    pub(crate) processing: bool,
    /// The least steady time the next block may set.
    pub(crate) next_steady: Option<u64>,
    pub(crate) scratch: Scratch,
    pub(crate) ports: ActiveFlags,
    pub(crate) refused: CounterWriter<Losses>,
}

/// The audio-thread half of one activation.
pub(crate) struct Activation {
    pub(crate) plugin: PluginPtr,
    pub(super) extensions: Extensions,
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
    pub(crate) state: Mutex<ActivationState>,
    /// A plugin dropped on its own thread while that thread holds the role through `enter_on_main_thread`, until the
    /// `AudioThread` that holds it ends.
    pub(super) parked: MainThreadCell<Box<Inner>>,
}
