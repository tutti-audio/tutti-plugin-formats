//! `AudioBusBuffers` (`ivstaudioprocessor.h`): one audio bus's data for one block, as `tutti-buffers` planar
//! views.
//!
//! A bus's buffer is planar: its channels are one plane each, back to back in one slice, built with
//! [`Planes::new`](tutti_buffers::Planes::new) (input) or [`PlanesMut::new`](tutti_buffers::PlanesMut::new)
//! (output) over the slice and a [`ChannelCount`](tutti_buffers::ChannelCount). [`AudioBuffer`] is an input
//! (shared) buffer, [`AudioBufferMut`] an output buffer and [`AudioInput`] the input bus of a block: its own
//! buffer, or [`InPlace`](AudioInput::InPlace) when it shares the buffer of the output bus of the same
//! index. Each carries the [`SilenceFlags`]: bit `c` set says channel `c` holds only zeros. After `process`
//! the flags of an output are what the plugin left.
//!
//! # Using it
//!
//! A block takes one input and one output buffer for each *active* audio bus, in bus order
//! ([`BusLayout`](crate::bus::BusLayout)); an inactive bus has none, and the plugin is given a silent buffer of
//! the binding's own for it. Each buffer has the bus's channel count and the block's frame count. A block
//! whose buffers differ is refused with [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) before the
//! plugin is called.
//!
//! An output's [`silence`](AudioBufferMut::silence) is not sent to the plugin (it sees no channel flagged); the
//! flags the plugin leaves are written back into it after `process`. An input's flags are sent as given.
//!
//! # Examples
//!
//! A stereo block's input flagged silent, and its output:
//!
//! ```
//! use tutti_vst3::audio_buffer::{AudioBuffer, AudioBufferMut, AudioInput, SilenceFlags};
//! use tutti_vst3::tutti_buffers::{ChannelCount, Planes, PlanesMut};
//!
//! let left_then_right = [0.0f32; 2 * 64];
//! let input = AudioInput::Buffer(
//!     AudioBuffer::from(Planes::new(&left_then_right, ChannelCount::STEREO)?)
//!         .with_silence(SilenceFlags::first(2)), // both channels are silence: say so
//! );
//! let mut data = [0.0f32; 2 * 64];
//! let output = AudioBufferMut::from(PlanesMut::new(&mut data, ChannelCount::STEREO)?);
//! # let _ = (input, output);
//! # Ok::<(), tutti_vst3::tutti_buffers::BufferError>(())
//! ```

use tutti_buffers::{Float, Planes, PlanesMut};

/// Which channels of a buffer hold only zeros (`AudioBusBuffers::silenceFlags`).
///
/// The flag is optional and never licenses a null or short buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct SilenceFlags(u64);

impl SilenceFlags {
    /// No channel is flagged.
    pub const NONE: Self = Self(0);

    /// The flags of VST3's bits (bit `c` is channel `c`).
    #[must_use]
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    /// VST3's bits.
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }

    /// The flags whose first `channels` channels are silent.
    #[must_use]
    pub const fn first(channels: usize) -> Self {
        if channels >= 64 {
            Self(u64::MAX)
        } else {
            Self((1u64 << channels) - 1)
        }
    }

    /// Whether channel `channel` is flagged silent; `false` for a channel the flags cannot name.
    #[must_use]
    pub const fn is_silent(self, channel: usize) -> bool {
        channel < 64 && self.0 >> channel & 1 == 1
    }
}

/// An input bus's buffer: its channels and their silence flags.
///
/// It is `Copy`: it borrows the app's samples and owns none.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct AudioBuffer<'a, F: Float> {
    /// The channels, one plane each.
    pub planes: Planes<'a, F>,
    /// Bit `c` set: channel `c` holds only zeros.
    pub silence: SilenceFlags,
}

impl<F: Float> AudioBuffer<'_, F> {
    /// The buffer with `silence` as the channels that hold only zeros.
    #[must_use]
    pub const fn with_silence(mut self, silence: SilenceFlags) -> Self {
        self.silence = silence;
        self
    }
}

impl<F: Float> std::fmt::Debug for AudioBuffer<'_, F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioBuffer")
            .field("channels", &self.planes.channels())
            .field("frames", &self.planes.frames())
            .field("silence", &self.silence)
            .finish()
    }
}

impl<'a, F: Float> From<Planes<'a, F>> for AudioBuffer<'a, F> {
    fn from(planes: Planes<'a, F>) -> Self {
        Self {
            planes,
            silence: SilenceFlags::NONE,
        }
    }
}

/// An output bus's buffer. The plugin is given no silence flag for it; after
/// [`process`](crate::plugin::AudioThread::process), `silence` is what the plugin set.
#[non_exhaustive]
pub struct AudioBufferMut<'a, F: Float> {
    /// The channels, one plane each.
    pub planes: PlanesMut<'a, F>,
    /// Bit `c` set: channel `c` holds only zeros.
    pub silence: SilenceFlags,
}

impl<F: Float> std::fmt::Debug for AudioBufferMut<'_, F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioBufferMut")
            .field("channels", &self.planes.channels())
            .field("frames", &self.planes.frames())
            .field("silence", &self.silence)
            .finish()
    }
}

impl<'a, F: Float> From<PlanesMut<'a, F>> for AudioBufferMut<'a, F> {
    fn from(planes: PlanesMut<'a, F>) -> Self {
        Self {
            planes,
            silence: SilenceFlags::NONE,
        }
    }
}

impl<'a, F: Float> AudioBufferMut<'a, F> {
    /// A buffer filled with zeros, every channel flagged silent in the value (the flags are not sent to the
    /// plugin: see [`AudioBufferMut`]).
    #[must_use]
    pub fn silent(mut planes: PlanesMut<'a, F>) -> Self {
        planes.silence();
        let silence = SilenceFlags::first(planes.channels().count());
        Self { planes, silence }
    }
}

/// An input bus of a block.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum AudioInput<'a, F: Float> {
    /// The bus's own buffer. The plugin is handed the pointers as `*mut`, because the C ABI has no `const`:
    /// a plugin must not write its inputs (the SDK's validator checks this with
    /// `ProcessInputOverwritingTest`, `processinputoverwriting.cpp`), and one that does breaks the app's `&[F]`.
    Buffer(AudioBuffer<'a, F>),
    /// The buffer of the output bus of the same index: input on entry, output after. The binding points each
    /// input channel at the output's channel, with no silence flag set, so the app's output buffer holds the input
    /// before the call. The output bus must be active and have the input's channel count, or the block is
    /// refused with [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) before the plugin is called. A
    /// plugin that mishandles an aliased pair is the plugin's fault.
    InPlace,
}
