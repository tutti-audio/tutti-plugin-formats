use std::borrow::Cow;
use std::error::Error as StdError;
use std::ffi::c_void;
use std::fmt;
use std::sync::Arc;
use tutti_buffers::ChannelCount;

use tutti_rt_lock::Mutex;
use tutti_units::{FrameOffset, SampleRate, Samples};

use crate::value::AudioSourceId;

/// Why your application could not give the plug-in samples.
///
/// # Examples
///
/// ```
/// use tutti_ara::ReadError;
///
/// fn check_drive(present: bool) -> Result<(), ReadError> {
///     if present {
///         Ok(())
///     } else {
///         Err(ReadError::new("the network drive is gone"))
///     }
/// }
/// assert!(check_drive(false).is_err());
/// ```
#[derive(Clone, Debug)]
pub struct ReadError {
    source: Arc<dyn StdError + Send + Sync>,
}

impl ReadError {
    /// Creates an error from any error value or message.
    ///
    /// See [`ReadError`] for an example.
    pub fn new(error: impl Into<Box<dyn StdError + Send + Sync>>) -> Self {
        Self {
            source: Arc::from(error.into()),
        }
    }
}

/// Two errors are equal when they are the same error or say the same thing.
impl PartialEq for ReadError {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.source, &other.source) || self.to_string() == other.to_string()
    }
}

/// Written as what it says and the text of its cause; read back as an error that says the same.
#[cfg(feature = "serde")]
impl serde::Serialize for ReadError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        crate::error::Text::of_error(&*self.source).serialize(serializer)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for ReadError {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::new(crate::error::Text::deserialize(deserializer)?))
    }
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.source.fmt(f)
    }
}

impl StdError for ReadError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&*self.source)
    }
}

/// A read, or the making of a reader, that your application failed, as reported in
/// [`Notices`](crate::Notices).
///
/// The header makes the host responsible for telling the user. Its
/// [`source`](StdError::source) is the error your code returned.
///
/// # Examples
///
/// ```
/// use tutti_ara::Notices;
///
/// fn report(notices: &Notices) {
///     for failure in &notices.read_failures {
///         let cause = std::error::Error::source(failure);
///         println!("could not read the recording: {failure} ({cause:?})");
///     }
/// }
/// report(&Notices::default());
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReadFailure {
    /// The audio source that could not be read. (Not `source`: [`Error::source`](StdError::source)
    /// is the cause.)
    pub audio_source: AudioSourceId,
    /// What the app said.
    pub error: ReadError,
}

impl fmt::Display for ReadFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "audio source {:?} could not be read", self.audio_source)
    }
}

impl StdError for ReadFailure {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.error)
    }
}

/// What a reader will be asked to read: the recording's format, and the sample width the plug-in
/// wants.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReaderFormat {
    /// The channels of the source, and of every read.
    pub channels: ChannelCount,
    /// The source's sample rate.
    pub sample_rate: SampleRate,
    /// The length of the source.
    pub frames: Samples,
    /// Whether the plug-in reads 64-bit samples: [`AudioBuffers::channel_f64`] then answers, not
    /// [`channel_f32`](AudioBuffers::channel_f32).
    pub is_64_bit: bool,
}

impl ReaderFormat {
    /// Creates the format of 32-bit reads, for testing an [`AudioAccess`] of your own.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::tutti_buffers::ChannelCount;
    /// use tutti_ara::tutti_units::{SampleRate, Samples};
    /// use tutti_ara::ReaderFormat;
    ///
    /// let take = ReaderFormat::new(ChannelCount::STEREO, SampleRate::HZ_48000, Samples::new(4 * 48_000));
    /// assert!(!take.is_64_bit);
    /// assert!(take.with_64_bit().is_64_bit);
    /// ```
    #[must_use]
    pub const fn new(
        channels: ChannelCount,
        sample_rate: SampleRate,
        frames: Samples,
    ) -> ReaderFormat {
        ReaderFormat {
            channels,
            sample_rate,
            frames,
            is_64_bit: false,
        }
    }

    /// Returns the same format with 64-bit reads.
    ///
    /// See [`ReaderFormat::new`] for an example.
    #[must_use]
    pub const fn with_64_bit(mut self) -> ReaderFormat {
        self.is_64_bit = true;
        self
    }
}

/// Your application's recordings, which the plug-in reads.
///
/// The plug-in does not get files. It asks the host for the samples of an
/// [audio source](crate::AudioSourceId), and may ask for any part of it at any time. To answer, you
/// make an [`AudioReader`] for it.
///
/// Give your implementation to [`HostServices::builder`](crate::HostServices::builder). An `Arc` or
/// a `Box` of one works too.
///
/// # Examples
///
/// A recording kept in memory, here a constant signal:
///
/// ```
/// use tutti_ara::tutti_units::FrameOffset;
/// use tutti_ara::{AudioAccess, AudioBuffers, AudioReader, AudioSourceId, ReadError, ReaderFormat};
///
/// struct Takes;
///
/// impl AudioAccess for Takes {
///     fn open(
///         &self,
///         source: AudioSourceId,
///         _format: ReaderFormat,
///     ) -> Result<Box<dyn AudioReader>, ReadError> {
///         if source != AudioSourceId::new(1) {
///             return Err(ReadError::new("no such recording"));
///         }
///         Ok(Box::new(HalfVolume { frames: 4 }))
///     }
/// }
///
/// struct HalfVolume {
///     frames: i64,
/// }
///
/// impl AudioReader for HalfVolume {
///     fn read(
///         &mut self,
///         position: FrameOffset,
///         buffers: &mut AudioBuffers<'_>,
///     ) -> Result<(), ReadError> {
///         for channel in 0..buffers.channels().count() {
///             // `None` for a 64-bit reader, which would use `channel_f64`.
///             let Some(samples) = buffers.channel_f32(channel) else { continue };
///             for (frame, sample) in (position.get()..).zip(samples) {
///                 // Outside the recording the buffer is already silent.
///                 if (0..self.frames).contains(&frame) {
///                     *sample = 0.5;
///                 }
///             }
///         }
///         Ok(())
///     }
/// }
/// ```
///
/// # Threads
///
/// The plug-in reads "from any non-realtime thread (including threads for offline rendering), but
/// not from more than one thread per reader at the same time". So reads of different readers run at
/// once, and this trait is `Send + Sync`. A second thread inside one reader is refused and counted
/// in [`Counts::concurrent_reads`](crate::Counts::concurrent_reads).
///
/// A read on a marked audio thread gets silence before anything is looked up. It is counted in
/// [`Counts::realtime_reads`](crate::Counts::realtime_reads) and
/// [`thread_realtime_reads`](crate::thread_realtime_reads). Offline rendering may read, and marks
/// no thread.
///
/// The crate keeps no lock across a call into your code but the one reader's own, which it only
/// tries to take.
///
/// A reader is made on the main thread only; a request on another thread is refused and counted in
/// [`Counts::off_model_thread`](crate::Counts::off_model_thread). Which call the request comes from
/// is not checked: the header names the "audio source management" calls and `endEditing`, but JUCE
/// plug-ins make their playback renderer's reader as they are activated.
pub trait AudioAccess: Send + Sync + 'static {
    /// Returns a reader of `source`'s samples in `format`.
    ///
    /// It is called on the main thread. An error refuses the reader: the plug-in gets null, and the
    /// error reaches you as a [`ReadFailure`].
    ///
    /// # Errors
    ///
    /// Your reason for having no samples for the source.
    ///
    /// # Examples
    ///
    /// See [`AudioAccess`].
    fn open(
        &self,
        source: AudioSourceId,
        format: ReaderFormat,
    ) -> Result<Box<dyn AudioReader>, ReadError>;
}

/// A handle to an app's samples is the samples:
/// [`HostServices::builder`](crate::HostServices::builder) takes an `Arc` the app keeps a clone of,
/// the `Arc<dyn AudioAccess>` of [`HostServices::audio_access`](crate::HostServices::audio_access)
/// included.
///
/// ```
/// use std::sync::Arc;
/// use tutti_ara::{AudioAccess, AudioReader, AudioSourceId, ReadError, ReaderFormat};
///
/// struct NoSamples;
///
/// impl AudioAccess for NoSamples {
///     fn open(&self, _: AudioSourceId, _: ReaderFormat) -> Result<Box<dyn AudioReader>, ReadError> {
///         Err(ReadError::new("no samples"))
///     }
/// }
///
/// fn takes(_: impl AudioAccess) {}
/// let shared: Arc<dyn AudioAccess> = Arc::new(NoSamples);
/// takes(Arc::clone(&shared));
/// takes(Box::new(NoSamples));
/// ```
impl<T: AudioAccess + ?Sized> AudioAccess for Arc<T> {
    fn open(
        &self,
        source: AudioSourceId,
        format: ReaderFormat,
    ) -> Result<Box<dyn AudioReader>, ReadError> {
        (**self).open(source, format)
    }
}

impl<T: AudioAccess + ?Sized> AudioAccess for Box<T> {
    fn open(
        &self,
        source: AudioSourceId,
        format: ReaderFormat,
    ) -> Result<Box<dyn AudioReader>, ReadError> {
        (**self).open(source, format)
    }
}

/// Reads the samples of one recording, for one plug-in reader.
///
/// It is called by one thread at a time, which may be any thread. See [`AudioAccess`] for an
/// example.
pub trait AudioReader: Send {
    /// Writes [`frames`](AudioBuffers::frames) samples of every channel, starting at frame
    /// `position` of the recording.
    ///
    /// `position` is negative before its start. The buffers are zeroed on entry, and a frame
    /// outside the recording stays silent; that is not an error.
    ///
    /// # Errors
    ///
    /// A failure to get the samples, such as "a network failure while the file is being read from a
    /// server". The buffers are made silent, and you find your error in
    /// [`Notices`](crate::Notices). A panic is caught and counted, and the reader answers every
    /// later read with failure.
    ///
    /// # Examples
    ///
    /// See [`AudioAccess`].
    fn read(
        &mut self,
        position: FrameOffset,
        buffers: &mut AudioBuffers<'_>,
    ) -> Result<(), ReadError>;
}

/// The sample buffers of one read, one per channel.
///
/// The crate makes one over the plug-in's memory. To call an [`AudioReader`] yourself, as a test or
/// a host that runs the plug-in in another process does, make one over your own with
/// [`from_f32`](Self::from_f32) or [`from_f64`](Self::from_f64).
///
/// # Examples
///
/// ```
/// use tutti_ara::tutti_units::Samples;
/// use tutti_ara::AudioBuffers;
///
/// let mut left = [1.0_f32; 4];
/// let mut right = [1.0_f32; 4];
/// let channels = [&mut left[..], &mut right[..]];
/// let mut buffers = AudioBuffers::from_f32(Samples::new(4), channels)?;
/// assert_eq!(buffers.channels().count(), 2);
/// assert_eq!(buffers.frames(), Samples::new(4));
/// // They start silent, and are 32-bit.
/// assert_eq!(buffers.channel_f32(0).unwrap(), [0.0; 4]);
/// assert!(buffers.channel_f64(0).is_none());
/// assert!(buffers.channel_f32(2).is_none());
/// # Ok::<(), tutti_ara::ChannelLengthError>(())
/// ```
pub struct AudioBuffers<'a> {
    /// Each pointer is null or, for `'a`, the only way to `frames` samples of the width.
    channels: Cow<'a, [*mut c_void]>,
    frames: usize,
    is_64_bit: bool,
}

/// The error for a channel given to [`AudioBuffers::from_f32`] or
/// [`from_f64`](AudioBuffers::from_f64) that is not of the length asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChannelLengthError {
    /// The index of the channel.
    pub channel: usize,
    /// The samples it has.
    pub len: usize,
    /// The samples asked for.
    pub frames: usize,
}

impl fmt::Display for ChannelLengthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "channel {} has {} samples, not {}",
            self.channel, self.len, self.frames
        )
    }
}

impl StdError for ChannelLengthError {}

impl<'a> AudioBuffers<'a> {
    /// Makes 32-bit buffers of `frames` samples over `channels`, each set to silence.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelLengthError`] for a channel that does not have `frames` samples.
    ///
    /// # Panics
    ///
    /// Panics on more than `u16::MAX` channels.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::tutti_units::Samples;
    /// use tutti_ara::AudioBuffers;
    ///
    /// let mut short = [0.0_f32; 3];
    /// let error = AudioBuffers::from_f32(Samples::new(4), [&mut short[..]]).unwrap_err();
    /// assert_eq!((error.channel, error.len, error.frames), (0, 3, 4));
    /// ```
    pub fn from_f32(
        frames: Samples,
        channels: impl IntoIterator<Item = &'a mut [f32]>,
    ) -> Result<Self, ChannelLengthError> {
        Self::over(frames.get(), false, channels)
    }

    /// Makes 64-bit buffers, as [`from_f32`](Self::from_f32) makes 32-bit ones.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelLengthError`] for a channel that does not have `frames` samples.
    ///
    /// # Panics
    ///
    /// Panics on more than `u16::MAX` channels.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::tutti_units::Samples;
    /// use tutti_ara::AudioBuffers;
    ///
    /// let mut mono = [1.0_f64; 2];
    /// let mut buffers = AudioBuffers::from_f64(Samples::new(2), [&mut mono[..]])?;
    /// assert!(buffers.is_64_bit());
    /// assert_eq!(buffers.channel_f64(0).unwrap(), [0.0, 0.0]);
    /// # Ok::<(), tutti_ara::ChannelLengthError>(())
    /// ```
    pub fn from_f64(
        frames: Samples,
        channels: impl IntoIterator<Item = &'a mut [f64]>,
    ) -> Result<Self, ChannelLengthError> {
        Self::over(frames.get(), true, channels)
    }

    fn over<T: Copy + Default + 'a>(
        frames: usize,
        is_64_bit: bool,
        channels: impl IntoIterator<Item = &'a mut [T]>,
    ) -> Result<Self, ChannelLengthError> {
        let channels = channels
            .into_iter()
            .enumerate()
            .map(|(channel, samples)| {
                if samples.len() != frames {
                    return Err(ChannelLengthError {
                        channel,
                        len: samples.len(),
                        frames,
                    });
                }
                samples.fill(T::default());
                Ok(samples.as_mut_ptr().cast::<c_void>())
            })
            .collect::<Result<Vec<_>, _>>()?;
        assert!(
            u16::try_from(channels.len()).is_ok(),
            "more channels than a ChannelCount holds"
        );
        Ok(Self {
            channels: Cow::Owned(channels),
            frames,
            is_64_bit,
        })
    }

    /// Returns how many samples each channel has.
    #[must_use]
    pub fn frames(&self) -> Samples {
        Samples::new(self.frames)
    }

    /// Returns the number of channels.
    #[must_use]
    pub fn channels(&self) -> ChannelCount {
        // A reader's ref says at most 255 channels, and `over` refuses more than `u16::MAX`.
        ChannelCount::from_count(self.channels.len() as u16)
    }

    /// Returns whether the samples are 64-bit.
    #[must_use]
    pub fn is_64_bit(&self) -> bool {
        self.is_64_bit
    }

    /// Returns channel `index` as 32-bit samples.
    ///
    /// Returns `None` for 64-bit buffers, an index past the channels, or a channel the plug-in gave
    /// no usable buffer for.
    ///
    /// See [`AudioBuffers`] for an example.
    pub fn channel_f32(&mut self, index: usize) -> Option<&mut [f32]> {
        if self.is_64_bit {
            return None;
        }
        let pointer = self.pointer(index)?.cast::<f32>();
        // SAFETY: the pointer is non-null and aligned (see `pointer`), has room for `frames` samples (the
        // contract of `readAudioSamples`, checked against the length by the callback, or the length of the
        // caller's slice, checked by `over`), and is borrowed from `self` mutably: one channel at a time.
        Some(unsafe { std::slice::from_raw_parts_mut(pointer, self.frames) })
    }

    /// Returns channel `index` as 64-bit samples, or `None` as
    /// [`channel_f32`](Self::channel_f32) does with the widths swapped.
    ///
    /// See [`from_f64`](Self::from_f64) for an example.
    pub fn channel_f64(&mut self, index: usize) -> Option<&mut [f64]> {
        if !self.is_64_bit {
            return None;
        }
        let pointer = self.pointer(index)?.cast::<f64>();
        // SAFETY: as in `channel_f32`.
        Some(unsafe { std::slice::from_raw_parts_mut(pointer, self.frames) })
    }

    fn pointer(&self, index: usize) -> Option<*mut c_void> {
        let pointer = *self.channels.get(index)?;
        let align = if self.is_64_bit { 8 } else { 4 };
        (!pointer.is_null() && pointer.addr() % align == 0).then_some(pointer)
    }
}

impl fmt::Debug for AudioBuffers<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioBuffers")
            .field("channels", &self.channels.len())
            .field("frames", &self.frames)
            .field("is_64_bit", &self.is_64_bit)
            .finish()
    }
}

/// The binding's side of one reader of the plug-in.
pub(crate) struct ReaderSlot {
    pub(crate) source: AudioSourceId,
    /// What the host recorded when it made the reader: a read's ref must say the same.
    pub(crate) channels: u8,
    pub(crate) is_64_bit: bool,
    state: Mutex<State>,
}

struct State {
    reader: Box<dyn AudioReader>,
    /// The app's read panicked: every later read fails.
    broken: bool,
}

impl ReaderSlot {
    pub(crate) fn new(
        source: AudioSourceId,
        channels: u8,
        is_64_bit: bool,
        reader: Box<dyn AudioReader>,
    ) -> Arc<Self> {
        Arc::new(Self {
            source,
            channels,
            is_64_bit,
            // Taken from the plug-in's threads, so built initialized.
            state: Mutex::new_initialized(State {
                reader,
                broken: false,
            }),
        })
    }
}

/// What a read of one slot came to.
pub(crate) enum Read {
    Done,
    /// Another thread is inside the reader.
    Busy,
    /// The reader panicked before, or in this read (counted by the guard).
    Broken,
    Failed(ReadError),
}

impl ReaderSlot {
    /// Reads into `buffers` under the controller's panic guard; a panic leaves the reader broken.
    pub(crate) fn read(
        &self,
        state: &crate::controller_state::ControllerState,
        position: FrameOffset,
        buffers: &mut AudioBuffers<'_>,
    ) -> Read {
        let Some(mut reader_state) = self.state.try_lock() else {
            return Read::Busy;
        };
        if reader_state.broken {
            return Read::Broken;
        }
        reader_state.broken = true;
        let outcome = state.try_guarded(|| reader_state.reader.read(position, buffers));
        match outcome {
            Some(result) => {
                reader_state.broken = false;
                match result {
                    Ok(()) => Read::Done,
                    Err(error) => Read::Failed(error),
                }
            }
            None => Read::Broken,
        }
    }
}

impl fmt::Debug for ReaderSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReaderSlot")
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

/// The channel buffers of a read as the app sees them: the plug-in's own when every one is aligned
/// for the width, otherwise a private copy that is written back bytewise.
pub(crate) struct Staged {
    /// The first `channels` are the channels' buffers; a fixed array, so a read allocates nothing
    /// unless a buffer is misaligned.
    pointers: [*mut c_void; MAX_CHANNELS],
    channels: usize,
    scratch: Option<Scratch>,
}

/// The most channels a reader's ref can say.
const MAX_CHANNELS: usize = 255;

enum Scratch {
    F32(Vec<f32>),
    F64(Vec<f64>),
}

impl Staged {
    /// # Safety
    ///
    /// `buffers` has `channels` pointers (at most 255), each null or with room for `frames` samples
    /// of the width.
    pub(crate) unsafe fn new(
        buffers: *const *mut c_void,
        channels: usize,
        frames: usize,
        is_64_bit: bool,
    ) -> Self {
        let width = if is_64_bit { 8 } else { 4 };
        let channels = channels.min(MAX_CHANNELS);
        let mut pointers = [std::ptr::null_mut(); MAX_CHANNELS];
        if !buffers.is_null() {
            for (channel, pointer) in pointers.iter_mut().take(channels).enumerate() {
                // SAFETY: one pointer per channel, per the contract.
                *pointer = unsafe { buffers.add(channel).read() };
            }
        }
        let aligned = pointers[..channels]
            .iter()
            .all(|pointer| pointer.is_null() || pointer.addr() % width == 0);
        let mut staged = Self {
            pointers,
            channels,
            scratch: None,
        };
        if !aligned {
            // `fill_silence` accepted the length, so the product fits; a plug-in that breaks the contract with
            // a count that does not fit gets no channels staged, and nothing is written for it.
            let Some(total) = channels.checked_mul(frames) else {
                staged.channels = 0;
                return staged;
            };
            let mut scratch = if is_64_bit {
                Scratch::F64(vec![0.0; total])
            } else {
                Scratch::F32(vec![0.0; total])
            };
            for (channel, pointer) in staged.pointers[..channels].iter_mut().enumerate() {
                if !pointer.is_null() {
                    let offset = channel * frames;
                    *pointer = match &mut scratch {
                        // SAFETY: `offset + frames <= total`.
                        Scratch::F32(v) => unsafe { v.as_mut_ptr().add(offset).cast() },
                        // SAFETY: as above.
                        Scratch::F64(v) => unsafe { v.as_mut_ptr().add(offset).cast() },
                    };
                }
            }
            staged.scratch = Some(scratch);
        }
        staged
    }

    pub(crate) fn buffers(&self, frames: usize, is_64_bit: bool) -> AudioBuffers<'_> {
        AudioBuffers {
            channels: Cow::Borrowed(&self.pointers[..self.channels]),
            frames,
            is_64_bit,
        }
    }

    /// Copies a private copy back to the plug-in's buffers.
    ///
    /// # Safety
    ///
    /// The contract of [`new`](Self::new) still holds for `buffers`.
    pub(crate) unsafe fn write_back(
        &self,
        buffers: *const *mut c_void,
        frames: usize,
        is_64_bit: bool,
    ) {
        let Some(scratch) = &self.scratch else {
            return;
        };
        let width = if is_64_bit { 8 } else { 4 };
        let base: *const u8 = match scratch {
            Scratch::F32(v) => v.as_ptr().cast(),
            Scratch::F64(v) => v.as_ptr().cast(),
        };
        for (channel, staged) in self.pointers[..self.channels].iter().enumerate() {
            if staged.is_null() {
                continue;
            }
            // SAFETY: one pointer per channel, per the contract; a non-null staged pointer came from a
            // non-null original.
            let target = unsafe { buffers.add(channel).read() };
            // SAFETY: both ranges are `frames * width` bytes; a byte copy has no alignment need.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    base.add(channel * frames * width),
                    target.cast::<u8>(),
                    frames * width,
                );
            }
        }
    }
}
