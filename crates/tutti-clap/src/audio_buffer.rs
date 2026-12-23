use tutti_buffers::{Float, Planes, PlanesMut};
use tutti_units::Samples;

/// Which channels of a buffer hold one constant value for the whole block (`clap_audio_buffer::constant_mask`).
///
/// Channel `c` is constant when bit `c` is set; a buffer has at most 64 channels the mask can name, and a
/// channel past that is never reported constant.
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

    /// The mask of CLAP's bits (bit `c` is channel `c`).
    #[must_use]
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    /// CLAP's bits.
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }

    /// The mask whose first `channels` channels are constant (every channel the mask can name when
    /// `channels` is 64 or more).
    #[must_use]
    pub const fn first_n(channels: usize) -> Self {
        if channels >= 64 {
            Self(u64::MAX)
        } else {
            Self((1u64 << channels) - 1)
        }
    }

    /// Whether channel `channel` holds one constant value; `false` for a channel the mask cannot name.
    #[must_use]
    pub const fn is_constant(self, channel: usize) -> bool {
        channel < 64 && self.0 >> channel & 1 == 1
    }

    /// The mask with channel `channel` marked constant; unchanged for a channel the mask cannot name.
    #[must_use]
    pub const fn with_constant(self, channel: usize) -> Self {
        if channel < 64 {
            Self(self.0 | 1 << channel)
        } else {
            self
        }
    }
}

/// An input port's buffer: its channels, and what CLAP's `clap_audio_buffer` carries beside them.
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
    /// The buffer with the I/O `latency` of its port.
    #[must_use]
    pub const fn with_latency(mut self, latency: Samples) -> Self {
        self.latency = latency;
        self
    }

    /// The buffer with `constant_mask` as the channels that hold one constant value.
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

/// An output port's buffer. After [`process`](crate::Processing::process), `constant_mask` is what
/// the plugin set.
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
    /// The buffer with the I/O `latency` of its port.
    #[must_use]
    pub const fn with_latency(mut self, latency: Samples) -> Self {
        self.latency = latency;
        self
    }

    /// The buffer with `constant_mask` as the channels that hold one constant value.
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
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum AudioInput<'a, F: Float> {
    /// The port's own buffer.
    Buffer(AudioBuffer<'a, F>),
    /// The buffer of the output this port's `in_place_pair` names: input on entry, output after. It is
    /// accepted only when the plugin declared that pair and the output is in the same call.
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
