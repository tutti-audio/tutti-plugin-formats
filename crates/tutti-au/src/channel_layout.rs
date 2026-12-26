//! Between Apple's `AudioChannelLayout` and [`ChannelMap`].
//!
//! Apple names some two hundred layouts by a tag. The system itself turns a tag into its list of
//! channel labels and back, so only the labels are named here.

use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::ptr::{self, NonNull};

use objc2::AllocAnyThread;
use objc2::rc::Retained;
use objc2_audio_toolbox::{
    AudioFormatGetProperty, AudioFormatGetPropertyInfo, kAudioFormatProperty_ChannelLayoutForTag,
    kAudioFormatProperty_TagForChannelLayout,
};
use objc2_avf_audio::AVAudioChannelLayout;
use objc2_core_audio_types::{
    AudioChannelBitmap, AudioChannelDescription, AudioChannelFlags, AudioChannelLabel,
    AudioChannelLayout, AudioChannelLayoutTag, kAudioChannelLabel_Center,
    kAudioChannelLabel_CenterSurround, kAudioChannelLabel_CenterTopRear, kAudioChannelLabel_LFE2,
    kAudioChannelLabel_LFEScreen, kAudioChannelLabel_Left, kAudioChannelLabel_LeftBackSurround,
    kAudioChannelLabel_LeftCenter, kAudioChannelLabel_LeftSideSurround,
    kAudioChannelLabel_LeftSurround, kAudioChannelLabel_LeftTopMiddle,
    kAudioChannelLabel_LeftTopRear, kAudioChannelLabel_LeftWide, kAudioChannelLabel_Mono,
    kAudioChannelLabel_RearSurroundLeft, kAudioChannelLabel_RearSurroundRight,
    kAudioChannelLabel_Right, kAudioChannelLabel_RightBackSurround, kAudioChannelLabel_RightCenter,
    kAudioChannelLabel_RightSideSurround, kAudioChannelLabel_RightSurround,
    kAudioChannelLabel_RightTopMiddle, kAudioChannelLabel_RightTopRear,
    kAudioChannelLabel_RightWide, kAudioChannelLabel_TopBackCenter, kAudioChannelLabel_TopBackLeft,
    kAudioChannelLabel_TopBackRight, kAudioChannelLabel_TopCenterSurround,
    kAudioChannelLabel_Unused, kAudioChannelLabel_VerticalHeightCenter,
    kAudioChannelLabel_VerticalHeightLeft, kAudioChannelLabel_VerticalHeightRight,
    kAudioChannelLayoutTag_DiscreteInOrder, kAudioChannelLayoutTag_HOA_ACN_N3D,
    kAudioChannelLayoutTag_HOA_ACN_SN3D, kAudioChannelLayoutTag_Unknown,
    kAudioChannelLayoutTag_UseChannelBitmap, kAudioChannelLayoutTag_UseChannelDescriptions,
};
use tutti_buffers::{
    AmbisonicFormat, AmbisonicNormalization, AmbisonicOrder, AmbisonicOrdering, ChannelCount,
    ChannelMap, Speaker, SpeakerArrangement,
};

/// The low half of a tag is its number of channels.
const COUNT_MASK: AudioChannelLayoutTag = 0xFFFF;

/// The speaker of a label. `centre` says whether the layout has a centre: Apple's plain "surround"
/// pair is at the sides of a layout with one (5.1) and at the back of one without (quadraphonic).
fn speaker(label: AudioChannelLabel, centre: bool) -> Speaker {
    #[allow(non_upper_case_globals, reason = "Apple's constants")]
    match label {
        kAudioChannelLabel_Left => Speaker::FrontLeft,
        kAudioChannelLabel_Right => Speaker::FrontRight,
        kAudioChannelLabel_Center | kAudioChannelLabel_Mono => Speaker::FrontCenter,
        kAudioChannelLabel_LFEScreen => Speaker::LowFrequency,
        kAudioChannelLabel_LFE2 => Speaker::LowFrequency2,
        kAudioChannelLabel_LeftSurround if centre => Speaker::SideLeft,
        kAudioChannelLabel_RightSurround if centre => Speaker::SideRight,
        kAudioChannelLabel_LeftSurround => Speaker::BackLeft,
        kAudioChannelLabel_RightSurround => Speaker::BackRight,
        kAudioChannelLabel_LeftCenter => Speaker::FrontLeftOfCenter,
        kAudioChannelLabel_RightCenter => Speaker::FrontRightOfCenter,
        kAudioChannelLabel_CenterSurround => Speaker::BackCenter,
        kAudioChannelLabel_LeftSideSurround => Speaker::SideLeft,
        kAudioChannelLabel_RightSideSurround => Speaker::SideRight,
        kAudioChannelLabel_RearSurroundLeft | kAudioChannelLabel_LeftBackSurround => {
            Speaker::BackLeft
        }
        kAudioChannelLabel_RearSurroundRight | kAudioChannelLabel_RightBackSurround => {
            Speaker::BackRight
        }
        kAudioChannelLabel_LeftWide => Speaker::FrontLeftWide,
        kAudioChannelLabel_RightWide => Speaker::FrontRightWide,
        kAudioChannelLabel_TopCenterSurround => Speaker::TopCenter,
        kAudioChannelLabel_VerticalHeightLeft => Speaker::TopFrontLeft,
        kAudioChannelLabel_VerticalHeightCenter => Speaker::TopFrontCenter,
        kAudioChannelLabel_VerticalHeightRight => Speaker::TopFrontRight,
        kAudioChannelLabel_LeftTopMiddle => Speaker::TopSideLeft,
        kAudioChannelLabel_RightTopMiddle => Speaker::TopSideRight,
        kAudioChannelLabel_TopBackLeft | kAudioChannelLabel_LeftTopRear => Speaker::TopBackLeft,
        kAudioChannelLabel_TopBackCenter | kAudioChannelLabel_CenterTopRear => {
            Speaker::TopBackCenter
        }
        kAudioChannelLabel_TopBackRight | kAudioChannelLabel_RightTopRear => Speaker::TopBackRight,
        label => u16::try_from(label)
            .ok()
            .filter(|&label| u32::from(label) != kAudioChannelLabel_Unused)
            .map_or(Speaker::Unassigned, Speaker::Unknown),
    }
}

/// The label of a speaker, the inverse of [`speaker`] with the same `centre`.
fn label(speaker: Speaker, centre: bool) -> AudioChannelLabel {
    match speaker {
        Speaker::FrontLeft => kAudioChannelLabel_Left,
        Speaker::FrontRight => kAudioChannelLabel_Right,
        Speaker::FrontCenter => kAudioChannelLabel_Center,
        Speaker::LowFrequency => kAudioChannelLabel_LFEScreen,
        Speaker::LowFrequency2 => kAudioChannelLabel_LFE2,
        Speaker::SideLeft if centre => kAudioChannelLabel_LeftSurround,
        Speaker::SideRight if centre => kAudioChannelLabel_RightSurround,
        Speaker::SideLeft => kAudioChannelLabel_LeftSideSurround,
        Speaker::SideRight => kAudioChannelLabel_RightSideSurround,
        Speaker::BackLeft if centre => kAudioChannelLabel_RearSurroundLeft,
        Speaker::BackRight if centre => kAudioChannelLabel_RearSurroundRight,
        Speaker::BackLeft => kAudioChannelLabel_LeftSurround,
        Speaker::BackRight => kAudioChannelLabel_RightSurround,
        Speaker::BackCenter => kAudioChannelLabel_CenterSurround,
        Speaker::FrontLeftOfCenter => kAudioChannelLabel_LeftCenter,
        Speaker::FrontRightOfCenter => kAudioChannelLabel_RightCenter,
        Speaker::FrontLeftWide => kAudioChannelLabel_LeftWide,
        Speaker::FrontRightWide => kAudioChannelLabel_RightWide,
        Speaker::TopCenter => kAudioChannelLabel_TopCenterSurround,
        Speaker::TopFrontLeft => kAudioChannelLabel_VerticalHeightLeft,
        Speaker::TopFrontCenter => kAudioChannelLabel_VerticalHeightCenter,
        Speaker::TopFrontRight => kAudioChannelLabel_VerticalHeightRight,
        Speaker::TopSideLeft => kAudioChannelLabel_LeftTopMiddle,
        Speaker::TopSideRight => kAudioChannelLabel_RightTopMiddle,
        Speaker::TopBackLeft => kAudioChannelLabel_TopBackLeft,
        Speaker::TopBackCenter => kAudioChannelLabel_TopBackCenter,
        Speaker::TopBackRight => kAudioChannelLabel_TopBackRight,
        Speaker::Unknown(label) => u32::from(label),
        Speaker::Unassigned => kAudioChannelLabel_Unused,
    }
}

/// An `AudioChannelLayout` in memory of its own, with room for its descriptions.
struct LayoutBuf {
    /// Words, for the layout's alignment.
    words: Vec<u32>,
}

impl LayoutBuf {
    fn with_bytes(bytes: usize) -> Self {
        let bytes = bytes.max(size_of::<AudioChannelLayout>());
        Self {
            words: vec![0; bytes.div_ceil(size_of::<u32>())],
        }
    }

    /// The layout that lists `labels`.
    fn from_labels(labels: &[AudioChannelLabel]) -> Self {
        let descriptions = offset_of!(AudioChannelLayout, mChannelDescriptions);
        let mut layout =
            Self::with_bytes(descriptions + labels.len() * size_of::<AudioChannelDescription>());
        let raw = layout.as_mut_ptr();
        // SAFETY: the buffer is aligned as the struct is and has room for the header and `labels.len()`
        // descriptions, which are written through a pointer to the whole of it.
        unsafe {
            (*raw).mChannelLayoutTag = kAudioChannelLayoutTag_UseChannelDescriptions;
            (*raw).mChannelBitmap = AudioChannelBitmap(0);
            (*raw).mNumberChannelDescriptions = labels.len() as u32;
            let first = raw.byte_add(descriptions).cast::<AudioChannelDescription>();
            for (index, &label) in labels.iter().enumerate() {
                first.add(index).write(AudioChannelDescription {
                    mChannelLabel: label,
                    mChannelFlags: AudioChannelFlags(0),
                    mCoordinates: [0.0; 3],
                });
            }
        }
        layout
    }

    fn byte_len(&self) -> u32 {
        size_of_val(self.words.as_slice()) as u32
    }

    fn as_ptr(&self) -> *const AudioChannelLayout {
        self.words.as_ptr().cast()
    }

    fn as_mut_ptr(&mut self) -> *mut AudioChannelLayout {
        self.words.as_mut_ptr().cast()
    }
}

/// The labels a layout lists.
///
/// # Safety
///
/// `layout` points to a layout followed by as many descriptions as it counts.
unsafe fn labels(layout: *const AudioChannelLayout) -> Vec<AudioChannelLabel> {
    // SAFETY: the caller's.
    let count = unsafe { (*layout).mNumberChannelDescriptions } as usize;
    (0..count)
        .map(|index| {
            // SAFETY: the caller's: `index` is below the count.
            unsafe {
                (*layout
                    .byte_add(offset_of!(AudioChannelLayout, mChannelDescriptions))
                    .cast::<AudioChannelDescription>()
                    .add(index))
                .mChannelLabel
            }
        })
        .collect()
}

fn from_labels(labels: &[AudioChannelLabel]) -> ChannelMap {
    let centre = labels.contains(&kAudioChannelLabel_Center);
    SpeakerArrangement::from_format(labels.iter().map(|&label| speaker(label, centre)))
        .filter(|speakers| !speakers.is_unassigned())
        .map_or_else(
            || ChannelMap::Discrete(ChannelCount::clamped(labels.len())),
            ChannelMap::Speakers,
        )
}

/// The channel map of a layout, or `None` when it states none.
///
/// # Safety
///
/// `layout` points to a layout followed by as many descriptions as it counts.
pub(crate) unsafe fn read(layout: *const AudioChannelLayout) -> Option<ChannelMap> {
    // SAFETY: the caller's.
    let tag = unsafe { (*layout).mChannelLayoutTag };
    if tag == kAudioChannelLayoutTag_UseChannelDescriptions {
        // SAFETY: the caller's.
        Some(from_labels(&unsafe { labels(layout) }))
    } else {
        from_tag(tag)
    }
}

/// The channel map of a layout that is only a tag, or `None` when the tag states none.
pub(crate) fn from_tag(tag: AudioChannelLayoutTag) -> Option<ChannelMap> {
    let count = ChannelCount::from_count((tag & COUNT_MASK) as u16);
    let ambisonic = |normalization| {
        let order = AmbisonicOrder::from_channels(count)?;
        AmbisonicFormat::new(order, AmbisonicOrdering::Acn, normalization)
            .map(ChannelMap::Ambisonic)
    };
    #[allow(non_upper_case_globals, reason = "Apple's constants")]
    match tag & !COUNT_MASK {
        // Neither is a layout by itself, and Audio Units do not use the bitmap.
        kAudioChannelLayoutTag_UseChannelDescriptions | kAudioChannelLayoutTag_UseChannelBitmap => {
            None
        }
        kAudioChannelLayoutTag_DiscreteInOrder | kAudioChannelLayoutTag_Unknown => {
            Some(ChannelMap::Discrete(count))
        }
        kAudioChannelLayoutTag_HOA_ACN_SN3D => ambisonic(AmbisonicNormalization::Sn3d),
        kAudioChannelLayoutTag_HOA_ACN_N3D => ambisonic(AmbisonicNormalization::N3d),
        _ => {
            let layout = layout_for_tag(tag)?;
            // SAFETY: the system wrote the layout, whose descriptions `layout_for_tag` checked to fit.
            Some(from_labels(&unsafe { labels(layout.as_ptr()) }))
        }
    }
}

/// The labels of a tag, from the system.
fn layout_for_tag(tag: AudioChannelLayoutTag) -> Option<LayoutBuf> {
    let specifier = ptr::from_ref(&tag).cast::<c_void>();
    let specifier_len = size_of_val(&tag) as u32;
    let mut len = 0u32;
    // SAFETY: the specifier of this property is a tag, and `len` is a place for the size.
    let status = unsafe {
        AudioFormatGetPropertyInfo(
            kAudioFormatProperty_ChannelLayoutForTag,
            specifier_len,
            specifier,
            NonNull::from(&mut len),
        )
    };
    if status != 0 {
        return None;
    }
    let mut layout = LayoutBuf::with_bytes(len as usize);
    let mut len = layout.byte_len();
    // SAFETY: as above, with `len` bytes to write the layout to.
    let status = unsafe {
        AudioFormatGetProperty(
            kAudioFormatProperty_ChannelLayoutForTag,
            specifier_len,
            specifier,
            &raw mut len,
            layout.as_mut_ptr().cast(),
        )
    };
    // SAFETY: the buffer holds at least the header, zeroed or written.
    let count = unsafe { (*layout.as_ptr()).mNumberChannelDescriptions } as usize;
    let needed = offset_of!(AudioChannelLayout, mChannelDescriptions)
        + count * size_of::<AudioChannelDescription>();
    (status == 0 && count > 0 && needed <= layout.byte_len() as usize).then_some(layout)
}

/// The tag of a layout that lists its channels, or `None` when Apple names no such layout.
fn tag_for_layout(layout: &LayoutBuf) -> Option<AudioChannelLayoutTag> {
    let mut tag: AudioChannelLayoutTag = 0;
    let mut len = size_of_val(&tag) as u32;
    // SAFETY: the specifier of this property is a layout of the given size, and its value a tag.
    let status = unsafe {
        AudioFormatGetProperty(
            kAudioFormatProperty_TagForChannelLayout,
            layout.byte_len(),
            layout.as_ptr().cast(),
            &raw mut len,
            (&raw mut tag).cast(),
        )
    };
    (status == 0 && tag & !COUNT_MASK != 0).then_some(tag)
}

/// Apple's layout of a channel map, by its tag when it has one (units list the tags they take);
/// `None` for a map Apple cannot say.
pub(crate) fn new(map: &ChannelMap) -> Option<Retained<AVAudioChannelLayout>> {
    let count = u32::try_from(map.channels().count()).ok()?;
    if count == 0 {
        return None;
    }
    let with_tag = |tag| {
        // SAFETY: an initialiser that takes any tag and gives `None` for one it does not know.
        unsafe { AVAudioChannelLayout::initWithLayoutTag(AVAudioChannelLayout::alloc(), tag) }
    };
    match map {
        ChannelMap::Discrete(_) => with_tag(kAudioChannelLayoutTag_DiscreteInOrder | count),
        ChannelMap::Ambisonic(format) => match (format.ordering(), format.normalization()) {
            (AmbisonicOrdering::Acn, AmbisonicNormalization::Sn3d) => {
                with_tag(kAudioChannelLayoutTag_HOA_ACN_SN3D | count)
            }
            (AmbisonicOrdering::Acn, AmbisonicNormalization::N3d) => {
                with_tag(kAudioChannelLayoutTag_HOA_ACN_N3D | count)
            }
            _ => None,
        },
        ChannelMap::Speakers(speakers) => {
            let speakers = speakers.as_slice();
            let centre = speakers.contains(&Speaker::FrontCenter);
            let labels: Vec<_> = speakers.iter().map(|&s| label(s, centre)).collect();
            let mut layout = LayoutBuf::from_labels(&labels);
            if let Some(tag) = tag_for_layout(&layout) {
                return with_tag(tag);
            }
            let raw = NonNull::new(layout.as_mut_ptr())?;
            // SAFETY: an initialiser that copies the layout, which lists its descriptions.
            Some(unsafe {
                AVAudioChannelLayout::initWithLayout(AVAudioChannelLayout::alloc(), raw)
            })
        }
    }
}
