use std::ffi::CString;

use rgb::Rgb;
use tutti_ara_sys as sys;
use tutti_buffers::ChannelCount;
use tutti_units::{SampleRate, Samples};

use crate::error::Error;
use crate::value::{
    ChannelArrangement, ModificationTime, MusicalContextId, PersistentId, PlaybackTime,
    RegionSequenceId, TimeRange, TransformationFlags,
};

fn c_name(call: &'static str, name: Option<&str>) -> Result<Option<CString>, Error> {
    name.map(|name| {
        CString::new(name).map_err(|_| Error::invalid(call, "the name contains a NUL byte"))
    })
    .transpose()
}

fn ptr_or_null(name: &Option<CString>) -> sys::ARAUtf8String {
    name.as_ref().map_or(std::ptr::null(), |c| c.as_ptr())
}

/// The `ARAColor` of the app's color: `ARAInterface.h` says "values range from 0.0f to 1.0f" and names no color
/// space, so the bindings pass the three components as given and do no color maths. A component outside that range
/// or NaN is refused before the plug-in is reached.
fn color_c(call: &'static str, color: Option<Rgb<f32>>) -> Result<Option<sys::ARAColor>, Error> {
    color
        .map(|color| {
            let Rgb { r, g, b } = color;
            if ![r, g, b].iter().all(|c| (0.0..=1.0).contains(c)) {
                return Err(Error::invalid(
                    call,
                    format_args!("the color {:?} has a component outside 0..=1", [r, g, b]),
                ));
            }
            Ok(sys::ARAColor { r, g, b })
        })
        .transpose()
}

fn color_ptr(color: &Option<sys::ARAColor>) -> *const sys::ARAColor {
    color.as_ref().map_or(std::ptr::null(), std::ptr::from_ref)
}

/// The properties of the document (`ARADocumentProperties`).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DocumentProperties<'a> {
    #[cfg_attr(feature = "serde", serde(borrow))]
    pub(crate) name: Option<&'a str>,
}

impl<'a> DocumentProperties<'a> {
    /// Properties with no name.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The document's name.
    #[must_use]
    pub fn with_name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    pub(crate) fn with_raw<R>(
        &self,
        call: &'static str,
        f: impl FnOnce(&sys::ARADocumentProperties) -> R,
    ) -> Result<R, Error> {
        let name = c_name(call, self.name)?;
        let raw = sys::ARADocumentProperties {
            structSize: sys::implemented_size::<sys::ARADocumentProperties>("name"),
            name: ptr_or_null(&name),
        };
        Ok(f(&raw))
    }
}

/// The properties of a musical context (`ARAMusicalContextProperties`).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MusicalContextProperties<'a> {
    #[cfg_attr(feature = "serde", serde(borrow))]
    pub(crate) name: Option<&'a str>,
    pub(crate) order_index: i32,
    pub(crate) color: Option<Rgb<f32>>,
}

impl<'a> MusicalContextProperties<'a> {
    /// Properties with no name or color and order index 0.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The context's name.
    #[must_use]
    pub fn with_name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    /// The order the host shows the contexts in. The indices "can be arbitrary, but must increase strictly
    /// monotonically" in that order: the app keeps them so, and the binding does not check them (it does not know
    /// the order, and a renumbering may collide for a moment inside one edit cycle).
    #[must_use]
    pub fn with_order_index(mut self, order_index: i32) -> Self {
        self.order_index = order_index;
        self
    }

    /// The context's color: three components in `0..=1`; ARA names no color space and the bindings do no color maths.
    #[must_use]
    pub fn with_color(mut self, color: Rgb<f32>) -> Self {
        self.color = Some(color);
        self
    }

    pub(crate) fn with_raw<R>(
        &self,
        call: &'static str,
        f: impl FnOnce(&sys::ARAMusicalContextProperties) -> R,
    ) -> Result<R, Error> {
        let name = c_name(call, self.name)?;
        let color = color_c(call, self.color)?;
        let raw = sys::ARAMusicalContextProperties {
            structSize: sys::implemented_size::<sys::ARAMusicalContextProperties>("color"),
            name: ptr_or_null(&name),
            orderIndex: self.order_index,
            color: color_ptr(&color),
        };
        Ok(f(&raw))
    }
}

/// The properties of a region sequence (`ARARegionSequenceProperties`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RegionSequenceProperties<'a> {
    #[cfg_attr(feature = "serde", serde(borrow))]
    pub(crate) name: Option<&'a str>,
    pub(crate) order_index: i32,
    pub(crate) musical_context: MusicalContextId,
    pub(crate) color: Option<Rgb<f32>>,
}

impl<'a> RegionSequenceProperties<'a> {
    /// Properties of a sequence in `musical_context`, with no name or color and order index 0.
    #[must_use]
    pub fn new(musical_context: MusicalContextId) -> Self {
        Self {
            name: None,
            order_index: 0,
            musical_context,
            color: None,
        }
    }

    /// The sequence's name.
    #[must_use]
    pub fn with_name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    /// The order the host shows the sequences in; the indices must increase strictly monotonically in that order
    /// (the app keeps them so, as for [`MusicalContextProperties::with_order_index`]).
    #[must_use]
    pub fn with_order_index(mut self, order_index: i32) -> Self {
        self.order_index = order_index;
        self
    }

    /// The sequence's color: three components in `0..=1`; ARA names no color space and the bindings do no color maths.
    #[must_use]
    pub fn with_color(mut self, color: Rgb<f32>) -> Self {
        self.color = Some(color);
        self
    }

    pub(crate) fn with_raw<R>(
        &self,
        call: &'static str,
        context: sys::ARAMusicalContextRef,
        f: impl FnOnce(&sys::ARARegionSequenceProperties) -> R,
    ) -> Result<R, Error> {
        let name = c_name(call, self.name)?;
        let color = color_c(call, self.color)?;
        let raw = sys::ARARegionSequenceProperties {
            structSize: sys::implemented_size::<sys::ARARegionSequenceProperties>("color"),
            name: ptr_or_null(&name),
            orderIndex: self.order_index,
            musicalContextRef: context,
            color: color_ptr(&color),
        };
        Ok(f(&raw))
    }
}

/// An `AudioChannelLayout` that is only a tag: the tag, the bitmap and the number of descriptions, then the one
/// description the C struct declares, which the number leaves out.
type CoreAudioLayout = [u32; 8];

fn core_audio_layout(
    call: &'static str,
    tag: u32,
    channel_count: i32,
) -> Result<CoreAudioLayout, Error> {
    /// `kAudioChannelLayoutTag_UseChannelDescriptions` and `kAudioChannelLayoutTag_UseChannelBitmap`.
    const ELSEWHERE: [u32; 2] = [0, 1 << 16];
    if ELSEWHERE.contains(&(tag & !0xffff)) {
        return Err(Error::invalid(
            call,
            "the Core Audio layout tag names no layout by itself",
        ));
    }
    if i64::from(tag & 0xffff) != i64::from(channel_count) {
        return Err(Error::invalid(
            call,
            "the Core Audio layout tag is of another number of channels",
        ));
    }
    Ok([tag, 0, 0, 0, 0, 0, 0, 0])
}

/// The bytes of a CLAP ambisonic arrangement: `clap_ambisonic_config`, two `u32` (see [`ClapAmbisonic`]).
#[repr(C)]
struct Ambisonic {
    ordering: u32,
    normalization: u32,
}

/// The properties of an audio source (`ARAAudioSourceProperties`).
///
/// The sample count, sample rate and channel count may only change while access to the source is
/// disabled.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AudioSourceProperties<'a> {
    #[cfg_attr(feature = "serde", serde(borrow))]
    pub(crate) name: Option<&'a str>,
    #[cfg_attr(feature = "serde", serde(borrow))]
    pub(crate) persistent_id: PersistentId<'a>,
    pub(crate) sample_count: Samples,
    pub(crate) sample_rate: SampleRate,
    pub(crate) channel_count: ChannelCount,
    pub(crate) merits_64_bit_samples: bool,
    pub(crate) channel_arrangement: ChannelArrangement,
}

impl<'a> AudioSourceProperties<'a> {
    /// Properties of a source of `channel_count` channels with no name and no channel arrangement
    /// ([`ChannelArrangement::Undefined`]; [`with_channel_arrangement`](Self::with_channel_arrangement) says
    /// one). The persistent id must be unique among the document's audio sources.
    ///
    /// ```
    /// use tutti_ara::tutti_buffers::ChannelCount;
    /// use tutti_ara::tutti_units::{SampleRate, Samples};
    /// use tutti_ara::{AudioSourceProperties, ChannelArrangement, PersistentId};
    ///
    /// let id = PersistentId::try_from("kick")?;
    /// let source = AudioSourceProperties::new(id, Samples::new(48_000), SampleRate::HZ_48000, ChannelCount::STEREO);
    /// // A VST 3 speaker arrangement: left and right.
    /// let arranged = source.clone().with_channel_arrangement(ChannelArrangement::Vst3(0b11));
    /// assert_ne!(source, arranged);
    /// # Ok::<(), tutti_ara::PersistentIdError>(())
    /// ```
    #[must_use]
    pub fn new(
        persistent_id: PersistentId<'a>,
        sample_count: Samples,
        sample_rate: SampleRate,
        channel_count: ChannelCount,
    ) -> Self {
        Self {
            name: None,
            persistent_id,
            sample_count,
            sample_rate,
            channel_count,
            merits_64_bit_samples: false,
            channel_arrangement: ChannelArrangement::Undefined,
        }
    }

    /// The speaker arrangement of the channels.
    #[must_use]
    pub fn with_channel_arrangement(mut self, arrangement: ChannelArrangement) -> Self {
        self.channel_arrangement = arrangement;
        self
    }

    /// The source's name.
    #[must_use]
    pub fn with_name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    /// Whether the data has a resolution that 32 bit samples cannot hold: a hint the plug-in may ignore.
    #[must_use]
    pub fn with_merits_64_bit_samples(mut self, merits: bool) -> Self {
        self.merits_64_bit_samples = merits;
        self
    }

    pub(crate) fn with_raw<R>(
        &self,
        call: &'static str,
        f: impl FnOnce(&sys::ARAAudioSourceProperties) -> R,
    ) -> Result<R, Error> {
        let name = c_name(call, self.name)?;
        let id = CString::new(self.persistent_id.as_str())
            .map_err(|_| Error::invalid(call, "the persistent id contains a NUL byte"))?;
        if self.channel_count == ChannelCount::EMPTY {
            return Err(Error::invalid(call, "the channel count is 0"));
        }
        let channel_count = i32::from(u16::from(self.channel_count));
        let sample_count = i64::try_from(self.sample_count.get())
            .map_err(|_| Error::invalid(call, "the sample count exceeds i64::MAX"))?;
        // A word-aligned scratch for the arrangement data the plug-in reads through a `const void *`.
        let ambisonic = match &self.channel_arrangement {
            ChannelArrangement::ClapAmbisonic(arrangement) => {
                let (ordering, normalization) = arrangement.get();
                Ambisonic {
                    ordering,
                    normalization,
                }
            }
            _ => Ambisonic {
                ordering: 0,
                normalization: 0,
            },
        };
        let layout = match self.channel_arrangement {
            ChannelArrangement::CoreAudio(tag) => {
                Some(core_audio_layout(call, tag, channel_count)?)
            }
            _ => None,
        };
        let (data_type, vst3, map): (_, u64, &[u8]) = match &self.channel_arrangement {
            ChannelArrangement::Undefined => (sys::kARAChannelArrangementUndefined, 0, &[]),
            ChannelArrangement::Vst3(speakers) => (
                sys::kARAChannelArrangementVST3SpeakerArrangement,
                *speakers,
                &[],
            ),
            ChannelArrangement::CoreAudio(_) => {
                (sys::kARAChannelArrangementCoreAudioChannelLayout, 0, &[])
            }
            ChannelArrangement::ClapMap(map) => {
                if map.len() != self.channel_count.count() {
                    return Err(Error::invalid(
                        call,
                        "a CLAP channel map has one byte per channel",
                    ));
                }
                (sys::kARAChannelArrangementCLAPChannelMap, 0, map.as_slice())
            }
            ChannelArrangement::ClapAmbisonic(_) => {
                (sys::kARAChannelArrangementCLAPAmbisonicInfo, 0, &[])
            }
        };
        let data: *const std::ffi::c_void = match &self.channel_arrangement {
            ChannelArrangement::Undefined => std::ptr::null(),
            ChannelArrangement::Vst3(_) => std::ptr::from_ref(&vst3).cast(),
            ChannelArrangement::CoreAudio(_) => layout
                .as_ref()
                .map_or(std::ptr::null(), |layout| layout.as_ptr().cast()),
            ChannelArrangement::ClapMap(_) => map.as_ptr().cast(),
            ChannelArrangement::ClapAmbisonic(_) => std::ptr::from_ref(&ambisonic).cast(),
        };
        let raw = sys::ARAAudioSourceProperties {
            structSize: sys::implemented_size::<sys::ARAAudioSourceProperties>(
                "channelArrangement",
            ),
            name: ptr_or_null(&name),
            persistentID: id.as_ptr(),
            sampleCount: sample_count,
            sampleRate: self.sample_rate.get(),
            channelCount: channel_count,
            merits64BitSamples: sys::ARABool::from(self.merits_64_bit_samples),
            channelArrangementDataType: data_type,
            channelArrangement: data,
        };
        Ok(f(&raw))
    }
}

/// The properties of an audio modification (`ARAAudioModificationProperties`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AudioModificationProperties<'a> {
    #[cfg_attr(feature = "serde", serde(borrow))]
    pub(crate) name: Option<&'a str>,
    #[cfg_attr(feature = "serde", serde(borrow))]
    pub(crate) persistent_id: PersistentId<'a>,
}

impl<'a> AudioModificationProperties<'a> {
    /// Properties with no name. The persistent id must be unique among the document's audio modifications.
    #[must_use]
    pub fn new(persistent_id: PersistentId<'a>) -> Self {
        Self {
            name: None,
            persistent_id,
        }
    }

    /// The modification's name.
    #[must_use]
    pub fn with_name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    pub(crate) fn with_raw<R>(
        &self,
        call: &'static str,
        f: impl FnOnce(&sys::ARAAudioModificationProperties) -> R,
    ) -> Result<R, Error> {
        let name = c_name(call, self.name)?;
        let id = CString::new(self.persistent_id.as_str())
            .map_err(|_| Error::invalid(call, "the persistent id contains a NUL byte"))?;
        let raw = sys::ARAAudioModificationProperties {
            structSize: sys::implemented_size::<sys::ARAAudioModificationProperties>(
                "persistentID",
            ),
            name: ptr_or_null(&name),
            persistentID: id.as_ptr(),
        };
        Ok(f(&raw))
    }
}

/// The properties of a playback region (`ARAPlaybackRegionProperties`).
///
/// Without [`TransformationFlags::TIMESTRETCH`] the two durations must be equal. A duration of zero is
/// passed through ("Plug-ins must deal with durationInModificationTime being 0.0").
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PlaybackRegionProperties<'a> {
    pub(crate) transformation: TransformationFlags,
    pub(crate) modification_time: TimeRange<ModificationTime>,
    pub(crate) playback_time: TimeRange<PlaybackTime>,
    pub(crate) region_sequence: RegionSequenceId,
    #[cfg_attr(feature = "serde", serde(borrow))]
    pub(crate) name: Option<&'a str>,
    pub(crate) color: Option<Rgb<f32>>,
}

impl<'a> PlaybackRegionProperties<'a> {
    /// Properties of a region on `region_sequence` that plays `modification_time` of its modification at
    /// `playback_time`, with no transformation, name or color.
    #[must_use]
    pub fn new(
        region_sequence: RegionSequenceId,
        modification_time: TimeRange<ModificationTime>,
        playback_time: TimeRange<PlaybackTime>,
    ) -> Self {
        Self {
            transformation: TransformationFlags::NO_CHANGES,
            modification_time,
            playback_time,
            region_sequence,
            name: None,
            color: None,
        }
    }

    /// How the region's audio is transformed: a subset of the factory's supported flags.
    #[must_use]
    pub fn with_transformation(mut self, transformation: TransformationFlags) -> Self {
        self.transformation = transformation;
        self
    }

    /// The region's name.
    #[must_use]
    pub fn with_name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    /// The region's color: three components in `0..=1`; ARA names no color space and the bindings do no color maths.
    #[must_use]
    pub fn with_color(mut self, color: Rgb<f32>) -> Self {
        self.color = Some(color);
        self
    }

    /// The rules the header states for a region's times and flags, checked before the plug-in is reached.
    pub(crate) fn check(
        &self,
        call: &'static str,
        supported: TransformationFlags,
    ) -> Result<(), Error> {
        if !self.modification_time.is_valid() || !self.playback_time.is_valid() {
            return Err(Error::invalid(
                call,
                "a region's times are finite and its durations are not negative",
            ));
        }
        let flags = self.transformation;
        if !supported.contains(flags) {
            return Err(Error::in_call(
                crate::ErrorKind::Unsupported,
                call,
                "the transformation flags are not a subset of the plug-in's supported flags",
            ));
        }
        if flags.contains(TransformationFlags::TIMESTRETCH_REFLECTING_TEMPO)
            && !flags.contains(TransformationFlags::TIMESTRETCH)
        {
            return Err(Error::invalid(
                call,
                "TIMESTRETCH_REFLECTING_TEMPO needs TIMESTRETCH",
            ));
        }
        if !flags.contains(TransformationFlags::TIMESTRETCH)
            && self.modification_time.duration() != self.playback_time.duration()
        {
            return Err(Error::invalid(
                call,
                "without TIMESTRETCH the durations in modification and playback time are equal",
            ));
        }
        Ok(())
    }

    pub(crate) fn with_raw<R>(
        &self,
        call: &'static str,
        sequence: sys::ARARegionSequenceRef,
        f: impl FnOnce(&sys::ARAPlaybackRegionProperties) -> R,
    ) -> Result<R, Error> {
        let name = c_name(call, self.name)?;
        let color = color_c(call, self.color)?;
        let raw = sys::ARAPlaybackRegionProperties {
            structSize: sys::implemented_size::<sys::ARAPlaybackRegionProperties>("color"),
            transformationFlags: self.transformation.bits(),
            startInModificationTime: self.modification_time.start().get(),
            durationInModificationTime: self.modification_time.duration().get(),
            startInPlaybackTime: self.playback_time.start().get(),
            durationInPlaybackTime: self.playback_time.duration().get(),
            // The deprecated musical context of a region is NULL: the sequence names it.
            musicalContextRef: std::ptr::null_mut(),
            regionSequenceRef: sequence,
            name: ptr_or_null(&name),
            color: color_ptr(&color),
        };
        Ok(f(&raw))
    }
}
