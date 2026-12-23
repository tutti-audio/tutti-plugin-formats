use std::borrow::Cow;
use std::error::Error as StdError;
use std::ffi::c_void;
use std::fmt;
use std::sync::Arc;
use tutti_buffers::ChannelCount;

use tutti_rt_lock::Mutex;
use tutti_units::{FrameOffset, SampleRate, Samples};

use crate::value::AudioSourceId;

/// Why a read or the creation of a reader failed, as the app says it.
#[derive(Clone, Debug)]
pub struct ReadError {
    source: Arc<dyn StdError + Send + Sync>,
}

impl ReadError {
    /// An error from any error value or message.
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

/// A failed read or reader creation the app reported, left in [`Notices`](crate::Notices).
///
/// An error whose [`source`](StdError::source) is what the app said.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReadFailure {
    /// The audio source that could not be read. (Not `source`: [`Error::source`](StdError::source) is the cause.)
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

/// What a reader reads: the source's format and the width the plug-in asked for.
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
    /// The format of 32-bit reads of a source, as a test of an [`AudioAccess`] gives it.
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

    /// The same, of 64-bit reads.
    #[must_use]
    pub const fn with_64_bit(mut self) -> ReaderFormat {
        self.is_64_bit = true;
        self
    }
}

/// The app's samples. Shared by every reader of the controller and called from any thread.
pub trait AudioAccess: Send + Sync + 'static {
    /// A reader of `source`'s samples in `format`, asked for on the model thread; `Err` refuses it (the
    /// plug-in gets a null reader and the error reaches the app as a [`ReadFailure`]).
    ///
    /// # Errors
    ///
    /// The app's reason for having no samples for the source.
    fn open(
        &self,
        source: AudioSourceId,
        format: ReaderFormat,
    ) -> Result<Box<dyn AudioReader>, ReadError>;
}

/// A handle to an app's samples is the samples: [`HostServices::builder`](crate::HostServices::builder) takes an
/// `Arc` the app keeps a clone of, the `Arc<dyn AudioAccess>` of
/// [`HostServices::audio_access`](crate::HostServices::audio_access) included.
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

/// One reader of one source, called by one thread at a time but any thread.
pub trait AudioReader: Send {
    /// Writes `buffers.frames()` samples of every channel, starting at `position` (a frame of the source;
    /// negative before its start). The buffers are zeroed on entry; a frame outside the source stays silence,
    /// and is not an error.
    ///
    /// # Errors
    ///
    /// A failure to get the samples ("a network failure while the file is being read from a server"); the
    /// buffers are made silence.
    fn read(
        &mut self,
        position: FrameOffset,
        buffers: &mut AudioBuffers<'_>,
    ) -> Result<(), ReadError>;
}

/// The channels of one read: `frames()` samples of each, at the width the reader was made with.
///
/// The binding makes one over the plug-in's buffers; an app that calls an [`AudioReader`] itself, as one that
/// serves a plug-in in another process does, makes one over its own with [`from_f32`](Self::from_f32) or
/// [`from_f64`](Self::from_f64).
pub struct AudioBuffers<'a> {
    /// Each pointer is null or, for `'a`, the only way to `frames` samples of the width.
    channels: Cow<'a, [*mut c_void]>,
    frames: usize,
    is_64_bit: bool,
}

/// A channel given to [`AudioBuffers::from_f32`] or [`AudioBuffers::from_f64`] is not of the length asked for.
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
    /// 32-bit buffers of `frames` samples over `channels`, each made silence, as a reader finds them.
    ///
    /// # Errors
    ///
    /// A channel that does not have `frames` samples.
    ///
    /// # Panics
    ///
    /// On more than `u16::MAX` channels.
    pub fn from_f32(
        frames: Samples,
        channels: impl IntoIterator<Item = &'a mut [f32]>,
    ) -> Result<Self, ChannelLengthError> {
        Self::over(frames.get(), false, channels)
    }

    /// 64-bit buffers, as [`from_f32`](Self::from_f32).
    ///
    /// # Errors
    ///
    /// A channel that does not have `frames` samples.
    ///
    /// # Panics
    ///
    /// On more than `u16::MAX` channels.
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

    /// The samples of each channel.
    #[must_use]
    pub fn frames(&self) -> Samples {
        Samples::new(self.frames)
    }

    /// The number of channels.
    #[must_use]
    pub fn channels(&self) -> ChannelCount {
        // A reader's ref says at most 255 channels, and `over` refuses more than `u16::MAX`.
        ChannelCount::from_count(self.channels.len() as u16)
    }

    /// Whether the samples are 64-bit.
    #[must_use]
    pub fn is_64_bit(&self) -> bool {
        self.is_64_bit
    }

    /// Channel `index` as 32-bit samples; `None` for a reader of 64-bit samples, an index past the channels, or
    /// a channel the plug-in gave no buffer for.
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

    /// Channel `index` as 64-bit samples; `None` as for [`channel_f32`](Self::channel_f32) with the widths
    /// swapped.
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

/// The channel buffers of a read as the app sees them: the plug-in's own when every one is aligned for the
/// width, otherwise a private copy that is written back bytewise.
pub(crate) struct Staged {
    /// The first `channels` are the channels' buffers; a fixed array, so a read allocates nothing unless a
    /// buffer is misaligned.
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
    /// `buffers` has `channels` pointers (at most 255), each null or with room for `frames` samples of the
    /// width.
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
