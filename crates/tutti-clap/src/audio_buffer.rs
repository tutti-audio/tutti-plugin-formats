use tutti_buffers::{Float, Planes, PlanesMut};
use tutti_units::Samples;

/// Which channels of a buffer hold one constant value for the whole block
/// (`clap_audio_buffer::constant_mask`).
///
/// Channel `c` is constant when bit `c` is set; a buffer has at most 64 channels the mask can name,
/// and a channel past that is never reported constant.
///
/// # Examples
///
/// ```
/// use tutti_clap::ConstantMask;
///
/// let mask = ConstantMask::from_bits(0b101);
/// assert!(mask.is_constant(0) && !mask.is_constant(1) && mask.is_constant(2));
/// assert!(!mask.is_constant(64));
/// assert_eq!(ConstantMask::first_n(2).bits(), 0b11);
/// assert_eq!(ConstantMask::NONE, ConstantMask::default());
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct ConstantMask(u64);

impl ConstantMask {
    /// No channel is constant.
    pub const NONE: Self = Self(0);

    /// Creates a mask from CLAP's bits (bit `c` is channel `c`).
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    /// Returns CLAP's bits.
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }

    /// Creates a mask whose first `channels` channels are constant.
    ///
    /// With `channels` at 64 or more, that is every channel the mask can name. See the
    /// [type's example](Self#examples).
    #[must_use]
    pub const fn first_n(channels: usize) -> Self {
        if channels >= 64 {
            Self(u64::MAX)
        } else {
            Self((1u64 << channels) - 1)
        }
    }

    /// Returns `true` if channel `channel` has one constant value.
    ///
    /// Returns `false` for a channel the mask cannot name. See the [type's example](Self#examples).
    #[must_use]
    pub const fn is_constant(self, channel: usize) -> bool {
        channel < 64 && self.0 >> channel & 1 == 1
    }

    /// Returns the mask with channel `channel` marked constant.
    ///
    /// A channel the mask cannot name leaves it unchanged. See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_constant(self, channel: usize) -> Self {
        if channel < 64 {
            Self(self.0 | 1 << channel)
        } else {
            self
        }
    }
}

/// An input port's buffer.
///
/// A *port* is one input of a plugin, with one or more channels. `planes` borrows the samples: one
/// channel's samples after another's (planar). The other fields are what CLAP's `clap_audio_buffer`
/// carries beside them.
///
/// # Examples
///
/// A stereo buffer of 4 frames, with its second channel silent and marked so:
///
/// ```
/// use tutti_clap::{AudioBuffer, ConstantMask};
/// use tutti_clap::tutti_buffers::{ChannelCount, Planes};
/// use tutti_clap::tutti_units::Samples;
///
/// let data = [1.0f32, 0.5, 0.25, 0.125, 0.0, 0.0, 0.0, 0.0];
/// let buffer = AudioBuffer::from(Planes::new(&data, ChannelCount::STEREO)?)
///     .with_constant_mask(ConstantMask::NONE.with_constant(1))
///     .with_latency(Samples::new(32));
/// assert!(buffer.constant_mask.is_constant(1));
/// assert_eq!(buffer.latency, Samples::new(32));
///
/// # Ok::<(), tutti_clap::tutti_buffers::BufferError>(())
/// ```
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct AudioBuffer<'a, F: Float> {
    /// The channels, one plane each.
    pub planes: Planes<'a, F>,
    /// The latency of this buffer from the audio interface, in frames: an I/O delay
    /// (audio-buffer.h:31), not processing latency.
    pub latency: Samples,
    /// Bit `c` set: channel `c` holds one constant value for the block.
    pub constant_mask: ConstantMask,
}

impl<F: Float> AudioBuffer<'_, F> {
    /// Sets the I/O latency of the buffer's port.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_latency(mut self, latency: Samples) -> Self {
        self.latency = latency;
        self
    }

    /// Sets which channels have one constant value.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_constant_mask(mut self, constant_mask: ConstantMask) -> Self {
        self.constant_mask = constant_mask;
        self
    }
}

impl<F: Float> std::fmt::Debug for AudioBuffer<'_, F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioBuffer")
            .field("channels", &self.planes.channels())
            .field("frames", &self.planes.frames())
            .field("latency", &self.latency)
            .field("constant_mask", &self.constant_mask)
            .finish()
    }
}

impl<'a, F: Float> From<Planes<'a, F>> for AudioBuffer<'a, F> {
    fn from(planes: Planes<'a, F>) -> Self {
        Self {
            planes,
            latency: Samples::ZERO,
            constant_mask: ConstantMask::NONE,
        }
    }
}

/// An output port's buffer.
///
/// After [`process`](crate::Processing::process), `constant_mask` is what the plugin set.
///
/// # Examples
///
/// A stereo output buffer of 4 frames:
///
/// ```
/// use tutti_clap::{AudioBufferMut, ConstantMask};
/// use tutti_clap::tutti_buffers::{ChannelCount, PlanesMut};
/// use tutti_clap::tutti_units::Samples;
///
/// let mut data = [0.0f32; 2 * 4];
/// let buffer = AudioBufferMut::from(PlanesMut::new(&mut data, ChannelCount::STEREO)?)
///     .with_latency(Samples::new(32));
/// assert_eq!(buffer.constant_mask, ConstantMask::NONE);
/// assert_eq!(buffer.latency, Samples::new(32));
///
/// # Ok::<(), tutti_clap::tutti_buffers::BufferError>(())
/// ```
#[non_exhaustive]
pub struct AudioBufferMut<'a, F: Float> {
    /// The channels, one plane each.
    pub planes: PlanesMut<'a, F>,
    /// The latency of this buffer to the audio interface, in frames.
    pub latency: Samples,
    /// Bit `c` set: channel `c` holds one constant value for the block.
    pub constant_mask: ConstantMask,
}

impl<F: Float> AudioBufferMut<'_, F> {
    /// Sets the I/O latency of the buffer's port.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_latency(mut self, latency: Samples) -> Self {
        self.latency = latency;
        self
    }

    /// Sets which channels have one constant value.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub const fn with_constant_mask(mut self, constant_mask: ConstantMask) -> Self {
        self.constant_mask = constant_mask;
        self
    }
}

impl<F: Float> std::fmt::Debug for AudioBufferMut<'_, F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioBufferMut")
            .field("channels", &self.planes.channels())
            .field("frames", &self.planes.frames())
            .field("latency", &self.latency)
            .field("constant_mask", &self.constant_mask)
            .finish()
    }
}

impl<'a, F: Float> From<PlanesMut<'a, F>> for AudioBufferMut<'a, F> {
    fn from(planes: PlanesMut<'a, F>) -> Self {
        Self {
            planes,
            latency: Samples::ZERO,
            constant_mask: ConstantMask::NONE,
        }
    }
}

impl<'a, F: Float> AudioBufferMut<'a, F> {
    /// A buffer for a deactivated port: filled with zeros, every channel marked constant
    /// (audio-ports-activation.h:17-19).
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_buffers::{ChannelCount, PlanesMut};
    /// use tutti_clap::{AudioBufferMut, ConstantMask};
    ///
    /// let mut data = [1.0f32; 6];
    /// let silent = AudioBufferMut::silent(PlanesMut::new(&mut data, ChannelCount::STEREO)?);
    /// assert_eq!(silent.constant_mask, ConstantMask::first_n(2));
    /// assert_eq!(data, [0.0; 6]);
    ///
    /// # Ok::<(), tutti_buffers::BufferError>(())
    /// ```
    #[must_use]
    pub fn silent(mut planes: PlanesMut<'a, F>) -> Self {
        planes.silence();
        let constant_mask = ConstantMask::first_n(planes.channels().count());
        Self {
            planes,
            latency: Samples::ZERO,
            constant_mask,
        }
    }
}

/// An input port of a block.
///
/// It is its own buffer, or [`InPlace`](Self::InPlace) when it shares the buffer of the output that
/// its `in_place_pair` names. A buffer carries the I/O `latency` and the [`ConstantMask`] of the
/// channels that have one value for the whole block.
///
/// # Examples
///
/// A port's buffer is planar: its channels are one plane each, back to back in one slice, built
/// with [`Planes::new`](tutti_buffers::Planes::new) (input) or
/// [`PlanesMut::new`](tutti_buffers::PlanesMut::new) (output). A silent stereo input marked as
/// constant, and an output:
///
/// ```
/// use tutti_clap::{AudioBuffer, AudioBufferMut, AudioInput, ConstantMask};
/// use tutti_clap::tutti_buffers::{ChannelCount, Planes, PlanesMut};
///
/// let left_then_right = [0.0f32; 2 * 64];
/// let input = AudioInput::from(
///     AudioBuffer::from(Planes::new(&left_then_right, ChannelCount::STEREO)?)
///         .with_constant_mask(ConstantMask::first_n(2)), // both channels are silence: say so
/// );
/// let mut data = [0.0f32; 2 * 64];
/// let output = AudioBufferMut::from(PlanesMut::new(&mut data, ChannelCount::STEREO)?);
/// # let _ = (input, output);
/// # Ok::<(), tutti_clap::tutti_buffers::BufferError>(())
/// ```
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum AudioInput<'a, F: Float> {
    /// The port's own buffer.
    Buffer(AudioBuffer<'a, F>),
    /// The buffer of the output this port's `in_place_pair` names: input on entry, output after. It
    /// is accepted only when the plugin declared that pair and the output is in the same call.
    InPlace,
}

/// The port reads its own `buffer`.
///
/// ```
/// use tutti_buffers::{ChannelCount, Planes};
/// use tutti_clap::{AudioBuffer, AudioInput};
///
/// let data = [0f32; 8];
/// let planes = Planes::new(&data, ChannelCount::STEREO)?;
/// let from_planes = AudioInput::from(planes);
/// let from_buffer = AudioInput::from(AudioBuffer::from(planes));
/// assert!(matches!(from_planes, AudioInput::Buffer(_)));
/// assert!(matches!(from_buffer, AudioInput::Buffer(_)));
///
/// # Ok::<(), tutti_buffers::BufferError>(())
/// ```
impl<'a, F: Float> From<AudioBuffer<'a, F>> for AudioInput<'a, F> {
    fn from(buffer: AudioBuffer<'a, F>) -> Self {
        Self::Buffer(buffer)
    }
}

impl<'a, F: Float> From<Planes<'a, F>> for AudioInput<'a, F> {
    fn from(planes: Planes<'a, F>) -> Self {
        Self::Buffer(planes.into())
    }
}
