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

/// The `ARAColor` of the app's color: `ARAInterface.h` says "values range from 0.0f to 1.0f" and
/// names no color space, so the bindings pass the three components as given and do no color maths.
/// A component outside that range or NaN is refused before the plug-in is reached.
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

/// What the host says about the document.
///
/// # Examples
///
/// ```
/// use tutti_ara::DocumentProperties;
///
/// let properties = DocumentProperties::new().with_name("demo song");
/// ```
///
/// # Memory
///
/// This and the other properties types are borrowed for one call; the plug-in copies what it keeps.
/// A name that is not set reaches it as null: a host that has none "should not make up a dummy
/// name".
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DocumentProperties<'a> {
    #[cfg_attr(feature = "serde", serde(borrow))]
    pub(crate) name: Option<&'a str>,
}

impl<'a> DocumentProperties<'a> {
    /// Creates properties with no name.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the document's name.
    ///
    /// See [`DocumentProperties`] for an example.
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
        // Every properties struct gets the `structSize` of the part the binding writes, never
        // `size_of`: all the fields of the generations it speaks.
        let raw = sys::ARADocumentProperties {
            structSize: sys::implemented_size::<sys::ARADocumentProperties>("name"),
            name: ptr_or_null(&name),
        };
        Ok(f(&raw))
    }
}

/// What the host says about a musical context: the song's tempo and bar grid.
///
/// # Examples
///
/// ```
/// use tutti_ara::rgb::Rgb;
/// use tutti_ara::MusicalContextProperties;
///
/// let properties = MusicalContextProperties::new()
///     .with_name("Song")
///     .with_order_index(0)
///     .with_color(Rgb::new(0.2, 0.4, 0.8));
/// ```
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
    /// Creates properties with no name or color and order index 0.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the context's name.
    ///
    /// See [`MusicalContextProperties`] for an example.
    #[must_use]
    pub fn with_name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    /// Sets where the host shows this context among the others.
    ///
    /// The indices "can be arbitrary, but must increase strictly monotonically" in the order shown.
    /// Keeping them so is your task. This crate does not check them: a renumbering may collide for
    /// a moment inside one edit cycle.
    ///
    /// See [`MusicalContextProperties`] for an example.
    #[must_use]
    pub fn with_order_index(mut self, order_index: i32) -> Self {
        self.order_index = order_index;
        self
    }

    /// Sets the context's color, each part in `0..=1`. ARA names no color space, and none is
    /// converted.
    ///
    /// A part outside that range, or NaN, makes the call that takes the properties return
    /// [`InvalidInput`](crate::ErrorKind::InvalidInput).
    ///
    /// See [`MusicalContextProperties`] for an example.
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

/// What the host says about a region sequence: a track.
///
/// # Examples
///
/// ```
/// use tutti_ara::{MusicalContextId, RegionSequenceProperties};
///
/// // The "Vocals" track follows the tempo of context 1.
/// let vocals = RegionSequenceProperties::new(MusicalContextId::new(1))
///     .with_name("Vocals")
///     .with_order_index(0);
/// ```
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
    /// Creates the properties of a track in `musical_context`, with no name or color and order
    /// index 0.
    ///
    /// See [`RegionSequenceProperties`] for an example.
    #[must_use]
    pub fn new(musical_context: MusicalContextId) -> Self {
        Self {
            name: None,
            order_index: 0,
            musical_context,
            color: None,
        }
    }

    /// Sets the track's name.
    ///
    /// See [`RegionSequenceProperties`] for an example.
    #[must_use]
    pub fn with_name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    /// Sets where the host shows this track among the others, as
    /// [`MusicalContextProperties::with_order_index`] does for contexts.
    ///
    /// See [`RegionSequenceProperties`] for an example.
    #[must_use]
    pub fn with_order_index(mut self, order_index: i32) -> Self {
        self.order_index = order_index;
        self
    }

    /// Sets the track's color, as [`MusicalContextProperties::with_color`] does.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::rgb::Rgb;
    /// use tutti_ara::{MusicalContextId, RegionSequenceProperties};
    ///
    /// let red = RegionSequenceProperties::new(MusicalContextId::new(1)).with_color(Rgb::new(1.0, 0.0, 0.0));
    /// ```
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

/// An `AudioChannelLayout` that is only a tag: the tag, the bitmap and the number of descriptions,
/// then the one description the C struct declares, which the number leaves out.
type CoreAudioLayout = [u32; 8];

fn core_audio_layout(
    call: &'static str,
    tag: u32,
    channel_count: i32,
) -> Result<CoreAudioLayout, Error> {
    /// `kAudioChannelLayoutTag_UseChannelDescriptions` and
    /// `kAudioChannelLayoutTag_UseChannelBitmap`.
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

/// The bytes of a CLAP ambisonic arrangement: `clap_ambisonic_config`, two `u32` (see
/// [`ClapAmbisonic`](crate::ClapAmbisonic)).
#[repr(C)]
struct Ambisonic {
    ordering: u32,
    normalization: u32,
}

/// What the host says about an audio source: a recording, its length and its format.
///
/// The length, sample rate and channel count may change only while access to the source's samples
/// is disabled.
///
/// # Examples
///
/// A four second stereo take recorded at 48 kHz:
///
/// ```
/// use tutti_ara::tutti_buffers::ChannelCount;
/// use tutti_ara::tutti_units::{SampleRate, Samples};
/// use tutti_ara::{AudioSourceProperties, PersistentId};
///
/// let take = AudioSourceProperties::new(
///     PersistentId::try_from("vocal-take-1")?,
///     Samples::new(4 * 48_000),
///     SampleRate::HZ_48000,
///     ChannelCount::STEREO,
/// )
/// .with_name("Vocal, take 1");
/// # Ok::<(), tutti_ara::PersistentIdError>(())
/// ```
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
    /// Creates the properties of a recording of `sample_count` samples in each of `channel_count`
    /// channels.
    ///
    /// It has no name and no [`ChannelArrangement`]. `persistent_id` must be unique among the
    /// document's audio sources.
    ///
    /// See [`AudioSourceProperties`] for an example.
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

    /// Says which speaker each channel is for.
    ///
    /// # Examples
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
    pub fn with_channel_arrangement(mut self, arrangement: ChannelArrangement) -> Self {
        self.channel_arrangement = arrangement;
        self
    }

    /// Sets the recording's name.
    ///
    /// See [`AudioSourceProperties`] for an example.
    #[must_use]
    pub fn with_name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    /// Says that the recording is finer than 32-bit samples can hold. The plug-in may ignore it.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::tutti_buffers::ChannelCount;
    /// use tutti_ara::tutti_units::{SampleRate, Samples};
    /// use tutti_ara::{AudioSourceProperties, PersistentId};
    ///
    /// let id = PersistentId::try_from("master")?;
    /// let source = AudioSourceProperties::new(id, Samples::new(48_000), SampleRate::HZ_48000, ChannelCount::STEREO)
    ///     .with_merits_64_bit_samples(true);
    /// # Ok::<(), tutti_ara::PersistentIdError>(())
    /// ```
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

/// What the host says about an audio modification: the plug-in's edits of one recording.
///
/// # Examples
///
/// ```
/// use tutti_ara::{AudioModificationProperties, PersistentId};
///
/// let tuned = AudioModificationProperties::new(PersistentId::try_from("vocal-take-1-tuned")?)
///     .with_name("tuned");
/// # Ok::<(), tutti_ara::PersistentIdError>(())
/// ```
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
    /// Creates properties with no name. `persistent_id` must be unique among the document's
    /// modifications.
    ///
    /// See [`AudioModificationProperties`] for an example.
    #[must_use]
    pub fn new(persistent_id: PersistentId<'a>) -> Self {
        Self {
            name: None,
            persistent_id,
        }
    }

    /// Sets the modification's name.
    ///
    /// See [`AudioModificationProperties`] for an example.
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

/// Where part of a modification is heard: which part, on which track, and when.
///
/// Without [`TransformationFlags::TIMESTRETCH`] the two durations must be equal. A duration of zero
/// is passed on: "Plug-ins must deal with durationInModificationTime being 0.0".
///
/// # Examples
///
/// The first two seconds of the take, stretched to fill three seconds of the song:
///
/// ```
/// use tutti_ara::tutti_units::Seconds;
/// use tutti_ara::{PlaybackRegionProperties, RegionSequenceId, TimeRange, TransformationFlags};
///
/// let region = PlaybackRegionProperties::new(
///     RegionSequenceId::new(1),
///     TimeRange::new(Seconds::new(0.0), Seconds::new(2.0)), // in the recording
///     TimeRange::new(Seconds::new(8.0), Seconds::new(3.0)), // in the song
/// )
/// .with_transformation(TransformationFlags::TIMESTRETCH);
/// ```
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
    /// Creates a region on the track `region_sequence` that plays `modification_time` of its
    /// modification at `playback_time`.
    ///
    /// It has no transformation, name or color.
    ///
    /// See [`PlaybackRegionProperties`] for an example.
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

    /// Sets how the sound is transformed: a subset of the flags the factory supports.
    ///
    /// See [`PlaybackRegionProperties`] for an example.
    #[must_use]
    pub fn with_transformation(mut self, transformation: TransformationFlags) -> Self {
        self.transformation = transformation;
        self
    }

    /// Sets the region's name.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::tutti_units::Seconds;
    /// use tutti_ara::{PlaybackRegionProperties, RegionSequenceId, TimeRange};
    ///
    /// let bar = Seconds::new(2.0);
    /// let region = PlaybackRegionProperties::new(
    ///     RegionSequenceId::new(1),
    ///     TimeRange::new(Seconds::new(0.0), bar),
    ///     TimeRange::new(Seconds::new(8.0), bar),
    /// )
    /// .with_name("chorus");
    /// ```
    #[must_use]
    pub fn with_name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    /// Sets the region's color, as [`MusicalContextProperties::with_color`] does.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::rgb::Rgb;
    /// use tutti_ara::tutti_units::Seconds;
    /// use tutti_ara::{PlaybackRegionProperties, RegionSequenceId, TimeRange};
    ///
    /// let bar = Seconds::new(2.0);
    /// let region = PlaybackRegionProperties::new(
    ///     RegionSequenceId::new(1),
    ///     TimeRange::new(Seconds::new(0.0), bar),
    ///     TimeRange::new(Seconds::new(8.0), bar),
    /// )
    /// .with_color(Rgb::new(0.0, 1.0, 0.0));
    /// ```
    #[must_use]
    pub fn with_color(mut self, color: Rgb<f32>) -> Self {
        self.color = Some(color);
        self
    }

    /// The rules the header states for a region's times and flags, checked before the plug-in is
    /// reached.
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
