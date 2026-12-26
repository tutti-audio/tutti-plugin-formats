use tutti_buffers::{Float, Planes, PlanesMut};

/// Which channels of a buffer hold only zeros.
///
/// A plugin can use this to skip work on a silent channel, and a host to skip work on a silent
/// output. A *channel* is one stream of samples, such as the left side of a stereo signal. Bit `c`
/// stands for channel `c`, for the first 64 channels.
///
/// The flag is optional and never licenses a null or short buffer
/// (`AudioBusBuffers::silenceFlags`).
///
/// # Examples
///
/// Flags for a stereo buffer:
///
/// ```
/// use tutti_vst3::SilenceFlags;
///
/// // Both channels of a stereo buffer are silent.
/// let flags = SilenceFlags::first_n(2);
/// assert_eq!(flags.bits(), 0b11);
/// assert!(flags.is_silent(1));
/// assert!(!flags.is_silent(2));
///
/// // The same value, built from the raw bits.
/// assert_eq!(SilenceFlags::from_bits(0b11), flags);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct SilenceFlags(u64);

impl SilenceFlags {
    /// No channel is flagged.
    pub const NONE: Self = Self(0);

    /// Creates flags from the bits VST 3 uses, where bit `c` is channel `c`.
    ///
    /// See [`SilenceFlags`] for an example.
    #[must_use]
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    /// Returns the bits VST 3 uses, where bit `c` is channel `c`.
    ///
    /// See [`SilenceFlags`] for an example.
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }

    /// Creates flags that mark the first `channels` channels as silent.
    ///
    /// From 64 channels on, every bit is set. See [`SilenceFlags`] for an example.
    #[must_use]
    pub const fn first_n(channels: usize) -> Self {
        if channels >= 64 {
            Self(u64::MAX)
        } else {
            Self((1u64 << channels) - 1)
        }
    }

    /// Returns `true` if `channel` is marked silent.
    ///
    /// Returns `false` for a channel past 63, which the flags cannot name. See [`SilenceFlags`] for
    /// an example.
    #[must_use]
    pub const fn is_silent(self, channel: usize) -> bool {
        channel < 64 && self.0 >> channel & 1 == 1
    }

    /// Returns the flags with `channel` also marked silent.
    ///
    /// A channel past 63 leaves the flags unchanged.
    ///
    /// # Examples
    ///
    /// Marking the right channel of a stereo pair:
    ///
    /// ```
    /// use tutti_vst3::SilenceFlags;
    ///
    /// let flags = SilenceFlags::NONE.with_silent(1);
    /// assert_eq!(flags.bits(), 0b10);
    /// // There is no bit for channel 64.
    /// assert_eq!(flags.with_silent(64), flags);
    /// ```
    #[must_use]
    pub const fn with_silent(self, channel: usize) -> Self {
        if channel < 64 {
            Self(self.0 | 1 << channel)
        } else {
            self
        }
    }
}

/// The samples a plugin reads from one input bus.
///
/// A *bus* is a group of channels that belong together, such as a stereo input. This type borrows
/// the app's samples and owns none, so it is `Copy`. For an output, use [`AudioBufferMut`].
///
/// The samples are *planar*: each channel's in turn, back to back in one slice. Build the views
/// with [`Planes::new`](tutti_buffers::Planes::new) and, for an output,
/// [`PlanesMut::new`](tutti_buffers::PlanesMut::new), over the slice and a
/// [`ChannelCount`](tutti_buffers::ChannelCount).
///
/// # Examples
///
/// A stereo buffer of four frames (a *frame* is one sample per channel), with a silent right side:
///
/// ```
/// use tutti_buffers::{ChannelCount, Planes};
/// use tutti_vst3::{AudioBuffer, SilenceFlags};
///
/// // The left channel's four samples, then the right channel's.
/// let data = [1.0f32, 0.5, 0.25, 0.0, 0.0, 0.0, 0.0, 0.0];
/// let planes = Planes::new(&data, ChannelCount::STEREO)?;
/// let buffer = AudioBuffer::from(planes).with_silence(SilenceFlags::NONE.with_silent(1));
///
/// assert_eq!(buffer.planes.frames().get(), 4);
/// assert!(buffer.silence.is_silent(1));
/// # Ok::<(), tutti_buffers::BufferError>(())
/// ```
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct AudioBuffer<'a, F: Float> {
    /// The channels, one plane each.
    pub planes: Planes<'a, F>,
    /// Bit `c` set: channel `c` holds only zeros.
    pub silence: SilenceFlags,
}

impl<F: Float> AudioBuffer<'_, F> {
    /// Returns the buffer with `silence` as the channels that hold only zeros.
    ///
    /// The samples are not checked against the flags. See [`AudioBuffer`] for an example.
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

/// The samples a plugin writes for one output bus.
///
/// The plugin is given no silence flags for it. After
/// [`process`](crate::Processing::process), `silence` holds what the plugin set.
///
/// # Examples
///
/// Starting from zeros:
///
/// ```
/// use tutti_buffers::{ChannelCount, PlanesMut};
/// use tutti_vst3::AudioBufferMut;
///
/// let mut data = [0.75f32; 8];
/// let buffer = AudioBufferMut::silent(PlanesMut::new(&mut data, ChannelCount::STEREO)?);
/// assert_eq!(buffer.silence.bits(), 0b11);
/// drop(buffer);
/// assert_eq!(data, [0.0; 8]);
/// # Ok::<(), tutti_buffers::BufferError>(())
/// ```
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
    /// Fills `planes` with zeros and returns them as a buffer with every channel marked silent.
    ///
    /// The flags are set in this value only. The plugin is not given them, as [`AudioBufferMut`]
    /// says. See [`AudioBufferMut`] for an example.
    #[must_use]
    pub fn silent(mut planes: PlanesMut<'a, F>) -> Self {
        planes.silence();
        let silence = SilenceFlags::first_n(planes.channels().count());
        Self { planes, silence }
    }
}

/// Where one input bus of a block takes its samples from.
///
/// An input's silence flags are sent to the plugin as given.
///
/// # Examples
///
/// A bus with its own buffer, and one that shares the output's:
///
/// ```
/// use tutti_buffers::{ChannelCount, Planes};
/// use tutti_vst3::AudioInput;
///
/// let data = [0.0f32; 8];
/// let own = AudioInput::from(Planes::new(&data, ChannelCount::STEREO)?);
/// assert!(matches!(own, AudioInput::Buffer(_)));
///
/// // The plugin reads its input from the output buffer of the same index, and writes over it.
/// let shared: AudioInput<'_, f32> = AudioInput::InPlace;
/// assert!(matches!(shared, AudioInput::InPlace));
/// # Ok::<(), tutti_buffers::BufferError>(())
/// ```
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum AudioInput<'a, F: Float> {
    /// The bus's own buffer. The plugin is handed the pointers as `*mut`, because the C ABI has no
    /// `const`: a plugin must not write its inputs (the SDK's validator checks this with
    /// `ProcessInputOverwritingTest`, `processinputoverwriting.cpp`), and one that does breaks the
    /// app's `&[F]`.
    Buffer(AudioBuffer<'a, F>),
    /// The buffer of the output bus of the same index: input on entry, output after. The binding
    /// points each input channel at the output's channel, with no silence flag set, so the app's
    /// output buffer holds the input before the call. The output bus must be active and have the
    /// input's channel count, or the block is refused with
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) before the plugin is called. A
    /// plugin that mishandles an aliased pair is the plugin's fault.
    InPlace,
}

/// The bus reads its own `buffer`.
///
/// ```
/// use tutti_buffers::{ChannelCount, Planes};
/// use tutti_vst3::{AudioBuffer, AudioInput};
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
