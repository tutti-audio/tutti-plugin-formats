use std::mem::{offset_of, size_of};
use std::ptr::{self, NonNull};

use objc2_core_audio_types::{AudioBuffer, AudioBufferList};
use tutti_buffers::ChannelCount;

/// An `AudioBufferList` of one buffer per channel, in memory of its own.
pub(crate) struct BufferList {
    /// Whole lists, for the alignment; the buffers after the first use the memory of the later
    /// elements.
    memory: Box<[AudioBufferList]>,
    channels: ChannelCount,
}

impl BufferList {
    /// A list of no buffers.
    pub(crate) const EMPTY: AudioBufferList = AudioBufferList {
        mNumberBuffers: 0,
        mBuffers: [AudioBuffer {
            mNumberChannels: 0,
            mDataByteSize: 0,
            mData: ptr::null_mut(),
        }],
    };

    pub(crate) fn new(channels: ChannelCount) -> Self {
        let bytes =
            offset_of!(AudioBufferList, mBuffers) + channels.count() * size_of::<AudioBuffer>();
        let len = bytes.div_ceil(size_of::<AudioBufferList>()).max(1);
        Self {
            memory: vec![Self::EMPTY; len].into_boxed_slice(),
            channels,
        }
    }

    pub(crate) fn channels(&self) -> ChannelCount {
        self.channels
    }

    /// Points the list at one plane of `frames` samples per channel.
    pub(crate) fn fill(
        &mut self,
        planes: impl Iterator<Item = *mut f32>,
        frames: u32,
    ) -> NonNull<AudioBufferList> {
        let channels = self.channels.count();
        let list = NonNull::from(&mut *self.memory).cast::<AudioBufferList>();
        // SAFETY: the memory has room for the header and `channels` buffers, and `list` points to the whole of it.
        unsafe {
            (*list.as_ptr()).mNumberBuffers = channels as u32;
            let first = buffers(list);
            for (index, plane) in planes.take(channels).enumerate() {
                first.add(index).write(AudioBuffer {
                    mNumberChannels: 1,
                    mDataByteSize: frames * size_of::<f32>() as u32,
                    mData: plane.cast(),
                });
            }
        }
        list
    }
}

/// The first buffer of a list; the others follow it.
pub(crate) fn buffers(list: NonNull<AudioBufferList>) -> *mut AudioBuffer {
    list.as_ptr()
        .wrapping_byte_add(offset_of!(AudioBufferList, mBuffers))
        .cast()
}
