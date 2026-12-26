//! A [`SpeakerMask`] as a [`ChannelMap`] and back (`vstspeaker.h`).
//!
//! The bits of an arrangement, in ascending order, are its channels in order. Every named
//! [`Speaker`] has a bit except [`Unknown`](Speaker::Unknown) and
//! [`Unassigned`](Speaker::Unassigned). `Ls`/`Rs` are the back pair and `Sl`/`Sr` the side pair.

use tutti_buffers::{
    AmbisonicFormat, AmbisonicNormalization, AmbisonicOrder, AmbisonicOrdering, ChannelCount,
    ChannelMap, Speaker, SpeakerArrangement,
};
use tutti_vst3_sys::Steinberg::Vst::{self as vst, SpeakerArr};

use crate::id::SpeakerMask;

/// The bit of every speaker a mask and a [`Speaker`] both name, in ascending bit order. `kSpeakerM`
/// is not here: it is mono, not a position in an arrangement of several speakers.
const SPEAKERS: [(u64, Speaker); 23] = [
    (vst::kSpeakerL, Speaker::FrontLeft),
    (vst::kSpeakerR, Speaker::FrontRight),
    (vst::kSpeakerC, Speaker::FrontCenter),
    (vst::kSpeakerLfe, Speaker::LowFrequency),
    (vst::kSpeakerLs, Speaker::BackLeft),
    (vst::kSpeakerRs, Speaker::BackRight),
    (vst::kSpeakerLc, Speaker::FrontLeftOfCenter),
    (vst::kSpeakerRc, Speaker::FrontRightOfCenter),
    (vst::kSpeakerCs, Speaker::BackCenter),
    (vst::kSpeakerSl, Speaker::SideLeft),
    (vst::kSpeakerSr, Speaker::SideRight),
    (vst::kSpeakerTc, Speaker::TopCenter),
    (vst::kSpeakerTfl, Speaker::TopFrontLeft),
    (vst::kSpeakerTfc, Speaker::TopFrontCenter),
    (vst::kSpeakerTfr, Speaker::TopFrontRight),
    (vst::kSpeakerTrl, Speaker::TopBackLeft),
    (vst::kSpeakerTrc, Speaker::TopBackCenter),
    (vst::kSpeakerTrr, Speaker::TopBackRight),
    (vst::kSpeakerLfe2, Speaker::LowFrequency2),
    (vst::kSpeakerTsl, Speaker::TopSideLeft),
    (vst::kSpeakerTsr, Speaker::TopSideRight),
    (vst::kSpeakerLw, Speaker::FrontLeftWide),
    (vst::kSpeakerRw, Speaker::FrontRightWide),
];

/// The ambisonic arrangements (ACN ordering, SN3D scaling), the first to the seventh order.
const AMBISONIC: [u64; 7] = [
    SpeakerArr::kAmbi1stOrderACN,
    SpeakerArr::kAmbi2cdOrderACN,
    SpeakerArr::kAmbi3rdOrderACN,
    SpeakerArr::kAmbi4thOrderACN,
    SpeakerArr::kAmbi5thOrderACN,
    SpeakerArr::kAmbi6thOrderACN,
    SpeakerArr::kAmbi7thOrderACN,
];

/// Why a [`ChannelMap`] has no [`SpeakerMask`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TryFromChannelMapError {
    /// Numbered channels feed no speaker.
    #[error("{0:?} discrete channels have no VST 3 arrangement")]
    Discrete(ChannelCount),
    /// A speaker `vstspeaker.h` has no bit for.
    #[error("VST 3 has no speaker for {0:?}")]
    Speaker(Speaker),
    /// The speakers are not in the order of their bits, which is the order of an arrangement's
    /// channels.
    #[error("the speakers are not in the order VST 3 gives them")]
    Order,
    /// An ambisonic format other than ACN ordering with SN3D scaling at the first to seventh order.
    #[error("VST 3 has no arrangement for {0:?}")]
    Ambisonic(AmbisonicFormat),
}

/// What the arrangement's channels are. No speaker is [`ChannelMap::EMPTY`], `kSpeakerM` alone is
/// [`ChannelMap::MONO`], the `kAmbi*OrderACN` masks are ambiX, and an arrangement of speakers
/// [`Speaker`] names is those speakers in bit order. Anything else (`Lcs`, `Rcs`, the bottom and
/// proximity speakers, `kSpeakerM` beside other speakers, a lone ambisonic channel) is
/// [`Discrete`](ChannelMap::Discrete) with the mask's channel count.
///
/// The centre speaker alone (`kSpeakerC`) reads as mono too, and mono converts back to `kSpeakerM`;
/// every other mask that reads as speakers or ambisonic converts back to itself.
///
/// # Examples
///
/// ```
/// use tutti_vst3::SpeakerMask;
/// use tutti_vst3::tutti_buffers::ChannelMap;
///
/// assert_eq!(ChannelMap::from(SpeakerMask::STEREO), ChannelMap::STEREO);
/// assert_eq!(SpeakerMask::try_from(ChannelMap::MONO), Ok(SpeakerMask::MONO));
/// ```
impl From<SpeakerMask> for ChannelMap {
    fn from(mask: SpeakerMask) -> Self {
        let bits = mask.bits();
        if mask == SpeakerMask::EMPTY {
            return ChannelMap::EMPTY;
        }
        if mask == SpeakerMask::MONO {
            return ChannelMap::MONO;
        }
        if let Some(order) = (1..)
            .zip(AMBISONIC)
            .find(|&(_, ambisonic)| ambisonic == bits)
            .and_then(|(order, _)| AmbisonicOrder::new(order))
        {
            return ChannelMap::Ambisonic(AmbisonicFormat::ambix(order));
        }
        let named = SPEAKERS.iter().fold(0, |all, &(bit, _)| all | bit);
        let speakers = SPEAKERS
            .iter()
            .filter(|&&(bit, _)| bits & bit != 0)
            .map(|&(_, speaker)| speaker);
        match SpeakerArrangement::new(speakers) {
            Ok(arrangement) if bits & !named == 0 => ChannelMap::Speakers(arrangement),
            _ => ChannelMap::Discrete(mask.channels()),
        }
    }
}

/// The arrangement whose channels are the map's, in the map's order; [`ChannelMap::EMPTY`] is
/// [`SpeakerMask::EMPTY`].
impl TryFrom<ChannelMap> for SpeakerMask {
    type Error = TryFromChannelMapError;

    fn try_from(map: ChannelMap) -> Result<Self, TryFromChannelMapError> {
        match map {
            ChannelMap::MONO => Ok(SpeakerMask::MONO),
            ChannelMap::Discrete(ChannelCount::EMPTY) => Ok(SpeakerMask::EMPTY),
            ChannelMap::Discrete(count) => Err(TryFromChannelMapError::Discrete(count)),
            ChannelMap::Ambisonic(format) => {
                let order = usize::from(format.order().get());
                let ambix = format.ordering() == AmbisonicOrdering::Acn
                    && format.normalization() == AmbisonicNormalization::Sn3d;
                order
                    .checked_sub(1)
                    .filter(|_| ambix)
                    .and_then(|index| AMBISONIC.get(index))
                    .map(|&bits| SpeakerMask::from_bits(bits))
                    .ok_or(TryFromChannelMapError::Ambisonic(format))
            }
            ChannelMap::Speakers(arrangement) => {
                let mut bits = 0;
                for &speaker in arrangement.as_slice() {
                    let &(bit, _) = SPEAKERS
                        .iter()
                        .find(|&&(_, named)| named == speaker)
                        .ok_or(TryFromChannelMapError::Speaker(speaker))?;
                    // Every bit set so far is below `bit` exactly when their sum is.
                    if bits >= bit {
                        return Err(TryFromChannelMapError::Order);
                    }
                    bits |= bit;
                }
                Ok(SpeakerMask::from_bits(bits))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(bits: u64) -> SpeakerMask {
        SpeakerMask::from_bits(bits)
    }

    fn speakers(bits: u64) -> Vec<Speaker> {
        match ChannelMap::from(mask(bits)) {
            ChannelMap::Speakers(arrangement) => arrangement.as_slice().to_vec(),
            other => panic!("{bits:#x} is not speakers: {other:?}"),
        }
    }

    fn arrangement(list: &[Speaker]) -> ChannelMap {
        ChannelMap::Speakers(SpeakerArrangement::new(list.iter().copied()).unwrap())
    }

    fn ambix(order: u8) -> ChannelMap {
        ChannelMap::Ambisonic(AmbisonicFormat::ambix(AmbisonicOrder::new(order).unwrap()))
    }

    #[test]
    fn the_headers_surround_arrangements_are_their_speakers_in_bit_order() {
        use Speaker::*;
        let five_one = [
            FrontLeft,
            FrontRight,
            FrontCenter,
            LowFrequency,
            BackLeft,
            BackRight,
        ];
        assert_eq!(speakers(SpeakerArr::k51), five_one);
        let seven_one: Vec<_> = five_one.into_iter().chain([SideLeft, SideRight]).collect();
        assert_eq!(speakers(SpeakerArr::k71Music), seven_one);
        assert_eq!(
            speakers(SpeakerArr::k71Cine)[6..],
            [FrontLeftOfCenter, FrontRightOfCenter]
        );
        // The bits `vstspeaker.h` gives: Tc 11 to Trr 17, Lfe2 18, Tsl 24, Tsr 25, Lw 59, Rw 60.
        assert_eq!(speakers(1 << 3 | 1 << 18), [LowFrequency, LowFrequency2]);
        assert_eq!(
            speakers(1 << 11 | 1 << 17 | 1 << 24 | 1 << 25),
            [TopCenter, TopBackRight, TopSideLeft, TopSideRight]
        );
        assert_eq!(speakers(1 << 59 | 1 << 60), [FrontLeftWide, FrontRightWide]);
    }

    #[test]
    fn each_bit_of_vstspeaker_h_is_its_speaker() {
        use Speaker::*;
        // The bit positions `vstspeaker.h` gives L, R, C, Lfe, Ls, Rs, Lc, Rc, Cs, Sl, Sr, Tc, Tfl, Tfc, Tfr,
        // Trl, Trc, Trr, Lfe2, Tsl, Tsr, Lw and Rw.
        let table = [
            (0, FrontLeft),
            (1, FrontRight),
            (2, FrontCenter),
            (3, LowFrequency),
            (4, BackLeft),
            (5, BackRight),
            (6, FrontLeftOfCenter),
            (7, FrontRightOfCenter),
            (8, BackCenter),
            (9, SideLeft),
            (10, SideRight),
            (11, TopCenter),
            (12, TopFrontLeft),
            (13, TopFrontCenter),
            (14, TopFrontRight),
            (15, TopBackLeft),
            (16, TopBackCenter),
            (17, TopBackRight),
            (18, LowFrequency2),
            (24, TopSideLeft),
            (25, TopSideRight),
            (59, FrontLeftWide),
            (60, FrontRightWide),
        ];
        for (bit, speaker) in table {
            // The centre speaker alone reads as mono, so it is read beside `Lfe`.
            let bits = if bit == 2 { 1 << 2 | 1 << 3 } else { 1 << bit };
            assert_eq!(speakers(bits)[0], speaker, "bit {bit}");
            assert_eq!(
                SpeakerMask::try_from(arrangement(&[speaker])).map(SpeakerMask::bits),
                Ok(if speaker == FrontCenter {
                    1 << 19
                } else {
                    1 << bit
                }),
                "{speaker:?}"
            );
        }
    }

    #[test]
    fn mono_stereo_and_no_speaker_are_the_maps_of_those_names() {
        assert_eq!(ChannelMap::from(mask(1 << 19)), ChannelMap::MONO);
        assert_eq!(ChannelMap::from(mask(0b11)), ChannelMap::STEREO);
        assert_eq!(ChannelMap::from(mask(0)), ChannelMap::EMPTY);
        assert_eq!(SpeakerMask::try_from(ChannelMap::MONO), Ok(mask(1 << 19)));
        assert_eq!(SpeakerMask::try_from(ChannelMap::EMPTY), Ok(mask(0)));
        // The centre speaker alone is mono too, and mono is `kSpeakerM`.
        assert_eq!(ChannelMap::from(mask(1 << 2)), ChannelMap::MONO);
    }

    #[test]
    fn the_ambisonic_masks_are_ambix_at_their_order() {
        // ACN 0 to 3 are bits 20 to 23, ACN 4 to 24 bits 38 to 58.
        let acn = |n: u32| -> u64 {
            (0..n).fold(0, |all, i| all | 1 << if i < 4 { 20 + i } else { 34 + i })
        };
        for (order, bits) in [(1, acn(4)), (2, acn(9)), (3, acn(16)), (4, acn(25))] {
            assert_eq!(ChannelMap::from(mask(bits)), ambix(order), "order {order}");
        }
        // The fifth to seventh order are the header's own constants: 36, 49 and 64 low bits.
        for (order, bits) in [(5, (1 << 36) - 1), (6, (1 << 49) - 1), (7, u64::MAX)] {
            assert_eq!(ChannelMap::from(mask(bits)), ambix(order), "order {order}");
        }
        for order in 1..=7 {
            let found = SpeakerMask::try_from(ambix(order)).unwrap();
            assert_eq!(found.channels(), ambix(order).channels());
            assert_eq!(ChannelMap::from(found), ambix(order));
        }
    }

    #[test]
    fn what_the_map_cannot_name_is_discrete_with_its_count() {
        // Lcs, Rcs, Bfl.
        let unnamed = 1 << 26 | 1 << 27 | 1 << 28;
        // A lone ambisonic channel, and mono beside a speaker.
        for (bits, count) in [(unnamed, 3), (1 << 20, 1), (1 << 19 | 1, 2), (1 << 63, 1)] {
            assert_eq!(
                ChannelMap::from(mask(bits)),
                ChannelMap::Discrete(ChannelCount::from_count(count)),
                "{bits:#x}"
            );
        }
    }

    #[test]
    fn every_pair_of_named_speakers_converts_back_to_its_mask() {
        for (i, &(a, _)) in SPEAKERS.iter().enumerate() {
            for &(b, _) in &SPEAKERS[i + 1..] {
                let map = ChannelMap::from(mask(a | b));
                assert_eq!(SpeakerMask::try_from(map), Ok(mask(a | b)), "{:#x}", a | b);
            }
        }
    }

    #[test]
    fn a_map_vst3_cannot_say_is_refused_with_what_it_cannot_say() {
        use Speaker::*;
        use TryFromChannelMapError as E;
        let refusal = |map| SpeakerMask::try_from(map).unwrap_err();
        let three = ChannelCount::from_count(3);
        assert_eq!(refusal(ChannelMap::Discrete(three)), E::Discrete(three));
        assert_eq!(refusal(arrangement(&[FrontRight, FrontLeft])), E::Order);
        assert_eq!(
            refusal(arrangement(&[FrontLeft, Unassigned])),
            E::Speaker(Unassigned)
        );
        assert_eq!(
            refusal(arrangement(&[Unknown(26)])),
            E::Speaker(Unknown(26))
        );
        let order = |n| AmbisonicOrder::new(n).unwrap();
        for format in [
            AmbisonicFormat::fuma(order(1)).unwrap(),
            AmbisonicFormat::ambix(order(0)),
            AmbisonicFormat::new(
                order(1),
                AmbisonicOrdering::Acn,
                AmbisonicNormalization::N3d,
            )
            .unwrap(),
        ] {
            assert_eq!(refusal(ChannelMap::Ambisonic(format)), E::Ambisonic(format));
        }
    }
}
