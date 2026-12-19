//! `clap_audio_buffer` (audio-buffer.h): one audio port's data for one block, as `tutti-buffers` planar views.

use tutti_buffers::{Float, Planes, PlanesMut};
use tutti_units_buffers::Samples;

/// An input port's buffer: its channels, and what CLAP's `clap_audio_buffer` carries beside them.
#[derive(Clone, Copy)]
pub struct AudioBuffer<'a, F: Float> {
    /// The channels, one plane each.
    pub planes: Planes<'a, F>,
    /// The latency of this buffer from the audio interface, in frames: an I/O delay
    /// (audio-buffer.h:31), not processing latency.
    pub latency: Samples,
    /// Bit `c` set: channel `c` holds one constant value for the block.
    pub constant_mask: u64,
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
            constant_mask: 0,
        }
    }
}

/// An output port's buffer. After [`process`](crate::plugin::AudioThread::process), `constant_mask` is what
/// the plugin set.
pub struct AudioBufferMut<'a, F: Float> {
    /// The channels, one plane each.
    pub planes: PlanesMut<'a, F>,
    /// The latency of this buffer to the audio interface, in frames.
    pub latency: Samples,
    /// Bit `c` set: channel `c` holds one constant value for the block.
    pub constant_mask: u64,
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
            constant_mask: 0,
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
    /// use tutti_clap::audio_buffer::AudioBufferMut;
    ///
    /// let mut data = [1.0f32; 6];
    /// let silent = AudioBufferMut::silent(PlanesMut::new(&mut data, ChannelCount::STEREO)?);
    /// assert_eq!(silent.constant_mask, 0b11);
    /// drop(silent);
    /// assert_eq!(data, [0.0; 6]);
    /// # Ok::<(), tutti_buffers::BufferError>(())
    /// ```
    #[must_use]
    pub fn silent(mut planes: PlanesMut<'a, F>) -> Self {
        planes.silence();
        let channels = planes.channels().count();
        let constant_mask = if channels >= 64 {
            u64::MAX
        } else {
            (1u64 << channels) - 1
        };
        Self {
            planes,
            latency: Samples::ZERO,
            constant_mask,
        }
    }
}

/// An input port of a block.
#[derive(Clone, Copy, Debug)]
pub enum AudioInput<'a, F: Float> {
    /// The port's own buffer.
    Buffer(AudioBuffer<'a, F>),
    /// The buffer of the output this port's `in_place_pair` names: input on entry, output after. It is
    /// accepted only when the plugin declared that pair and the output is in the same call.
    InPlace,
}
