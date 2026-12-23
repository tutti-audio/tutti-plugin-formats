//! A port's channels as a [`ChannelMap`]: read from what a plugin declares, and asked for in a configuration
//! request.

use tutti_buffers::{AmbisonicOrder, ChannelCount, ChannelMap, MAX_CHANNELS};

use crate::error::{Error, ErrorKind};
use crate::ext::ambisonic::AmbisonicConfig;
use crate::ext::audio_ports::{AudioPortInfo, Direction, PortType};
use crate::ext::audio_ports_config::MainPort;
use crate::ext::configurable_audio_ports::{ConfigurationRequest, PortDetails};
use crate::ext::surround::{SurroundChannel, speaker_arrangement};
use crate::plugin::{Main, Plugin};

/// The map of a port of `count` channels, or `None` when only an extension can say what they are.
fn map_of_type(count: ChannelCount, port_type: Option<&PortType>) -> Option<ChannelMap> {
    match port_type {
        Some(PortType::Mono) if count == ChannelCount::MONO => Some(ChannelMap::MONO),
        Some(PortType::Stereo) if count == ChannelCount::STEREO => Some(ChannelMap::STEREO),
        Some(PortType::Surround | PortType::Ambisonic) => None,
        _ => Some(ChannelMap::Discrete(count)),
    }
}

impl AudioPortInfo {
    /// What the port's channels are, as far as its type and channel count say it.
    ///
    /// A mono port of one channel and a stereo port of two are those maps, and any other port is
    /// [`Discrete`](ChannelMap::Discrete) with its channel count. `None` for a surround or ambisonic port, whose
    /// channels only that extension describes: [`Plugin::port_channel_map`] asks it, for a port the plugin has now.
    #[must_use]
    pub fn channel_map(&self) -> Option<ChannelMap> {
        map_of_type(self.channel_count, self.port_type.as_ref())
    }
}

impl MainPort {
    /// What the port's channels are, as far as its type and channel count say it: see
    /// [`AudioPortInfo::channel_map`].
    #[must_use]
    pub fn channel_map(&self) -> Option<ChannelMap> {
        map_of_type(self.channel_count, self.port_type.as_ref())
    }
}

impl<C: Main> Plugin<C> {
    /// What the channels of the port at `index` of `direction` are (`[main-thread]`): its port type and, for a
    /// surround or ambisonic port, what that extension says of it.
    ///
    /// A mono port of one channel and a stereo port of two are those maps; a surround port is the speakers of its
    /// channel map; an ambisonic port is its ordering and scaling at the order its channel count is `(order + 1)²`
    /// of. Every other port is [`Discrete`](ChannelMap::Discrete) with its channel count: one with no type or a
    /// type of another extension, one whose extension the plugin lacks, a surround map with a repeated channel or
    /// an id CLAP does not define, and an ambisonic port with no configuration [`AmbisonicFormat`] holds.
    ///
    /// [`AmbisonicFormat`]: tutti_buffers::AmbisonicFormat
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`] when the plugin has no `audio-ports`; as
    /// [`PluginAudioPorts::port`](crate::PluginAudioPorts::port) for the port; as
    /// [`PluginSurround::channel_map`](crate::PluginSurround::channel_map) for a surround port's map.
    pub fn port_channel_map(
        &mut self,
        direction: Direction,
        index: u32,
    ) -> Result<ChannelMap, Error> {
        let ports = self.audio_ports().ok_or_else(|| {
            Error::new(
                ErrorKind::Unsupported,
                "read a port's channel map",
                "the plugin has no audio ports",
            )
        })?;
        let port = ports.port(index, direction)?;
        if let Some(map) = port.channel_map() {
            return Ok(map);
        }
        let count = port.channel_count;
        let discrete = ChannelMap::Discrete(count);
        Ok(match port.port_type {
            Some(PortType::Surround) if count.count() <= MAX_CHANNELS => {
                let Some(surround) = self.surround() else {
                    return Ok(discrete);
                };
                let mut ids = [0; MAX_CHANNELS];
                let stored = surround.channel_map(direction, index, &mut ids)?;
                speaker_arrangement(&ids[..stored]).map_or(discrete, ChannelMap::Speakers)
            }
            Some(PortType::Ambisonic) => self
                .ambisonic()
                .and_then(|ambisonic| ambisonic.config(direction, index))
                .zip(AmbisonicOrder::from_channels(count))
                .and_then(|(config, order)| config.format(order))
                .map_or(discrete, ChannelMap::Ambisonic),
            _ => discrete,
        })
    }
}

impl<'a> ConfigurationRequest<'a> {
    /// A request for the port at `port_index` of `direction` to carry `map`: mono and stereo by their port types,
    /// other speakers as a surround port whose channel map is written to `surround`, an ambisonic format as an
    /// ambisonic port, and discrete channels (or no channel at all) as a count with no port type.
    ///
    /// `None` when CLAP cannot say the map: a speaker it has no [`SurroundChannel`] for, or an ambisonic format it
    /// has no [`AmbisonicConfig`] for.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::tutti_buffers::{ChannelMap, MAX_CHANNELS, SoundSystem};
    /// use tutti_clap::{ConfigurationRequest, Direction, PortType};
    ///
    /// let mut surround = [0; MAX_CHANNELS];
    /// let five_one = ChannelMap::from(SoundSystem::Surround51);
    /// let request =
    ///     ConfigurationRequest::from_channel_map(Direction::Output, 0, &five_one, &mut surround);
    /// assert_eq!(request.unwrap().port_type, Some(PortType::Surround));
    /// ```
    #[must_use]
    pub fn from_channel_map(
        direction: Direction,
        port_index: u32,
        map: &ChannelMap,
        surround: &'a mut [u8; MAX_CHANNELS],
    ) -> Option<Self> {
        let request = Self::new(direction, port_index, map.channels());
        Some(match *map {
            ChannelMap::MONO => request.with_port_type(PortType::Mono),
            ChannelMap::STEREO => request.with_port_type(PortType::Stereo),
            ChannelMap::Speakers(speakers) if !speakers.as_slice().is_empty() => {
                let speakers = speakers.as_slice();
                for (id, &speaker) in surround.iter_mut().zip(speakers) {
                    *id = SurroundChannel::try_from(speaker).ok()?.into();
                }
                request
                    .with_port_type(PortType::Surround)
                    .with_details(PortDetails::Surround(&surround[..speakers.len()]))
            }
            ChannelMap::Ambisonic(format) => request
                .with_port_type(PortType::Ambisonic)
                .with_details(PortDetails::Ambisonic(
                    AmbisonicConfig::try_from(format).ok()?,
                )),
            ChannelMap::Speakers(_) | ChannelMap::Discrete(_) => request,
        })
    }
}

#[cfg(test)]
mod tests {
    use tutti_buffers::{
        AmbisonicFormat, AmbisonicNormalization, AmbisonicOrdering, Speaker, SpeakerArrangement,
    };

    use super::*;
    use crate::{
        AmbisonicNormalization as Scaling, AmbisonicOrdering as Order, ConfigurationRequest,
    };

    #[test]
    fn a_main_port_is_the_map_of_its_type_and_count() {
        let discrete = |count| Some(ChannelMap::Discrete(ChannelCount::from_count(count)));
        let cases = [
            (Some(PortType::Mono), 1, Some(ChannelMap::MONO)),
            (Some(PortType::Mono), 2, discrete(2)),
            (Some(PortType::Stereo), 2, Some(ChannelMap::STEREO)),
            (Some(PortType::Stereo), 1, discrete(1)),
            (Some(PortType::from("another")), 2, discrete(2)),
            (None, 2, discrete(2)),
            (Some(PortType::Surround), 2, None),
            (Some(PortType::Ambisonic), 4, None),
        ];
        for (port_type, count, map) in cases {
            let port = MainPort {
                channel_count: ChannelCount::from_count(count),
                port_type,
            };
            assert_eq!(port.channel_map(), map, "{port:?}");
        }
    }

    #[test]
    fn a_map_is_the_request_of_its_count_type_and_details() {
        use Speaker::*;
        let five_one = [
            FrontLeft,
            FrontRight,
            FrontCenter,
            LowFrequency,
            BackLeft,
            BackRight,
        ];
        let speakers = |list: &[Speaker]| {
            ChannelMap::Speakers(SpeakerArrangement::new(list.to_vec()).unwrap())
        };
        let ambix = AmbisonicFormat::ambix(AmbisonicOrder::new(1).unwrap());
        let three = ChannelMap::Discrete(ChannelCount::from_count(3));
        // CLAP_SURROUND_FL, FR, FC, LFE, BL, BR are 0 to 5, TSR is 19.
        let cases: [(ChannelMap, u16, Option<PortType>, PortDetails<'_>); 7] = [
            (ChannelMap::MONO, 1, Some(PortType::Mono), PortDetails::None),
            (
                ChannelMap::STEREO,
                2,
                Some(PortType::Stereo),
                PortDetails::None,
            ),
            (
                speakers(&five_one),
                6,
                Some(PortType::Surround),
                PortDetails::Surround(&[0, 1, 2, 3, 4, 5]),
            ),
            (
                speakers(&[TopSideRight, FrontLeft]),
                2,
                Some(PortType::Surround),
                PortDetails::Surround(&[19, 0]),
            ),
            (
                ChannelMap::Ambisonic(ambix),
                4,
                Some(PortType::Ambisonic),
                PortDetails::Ambisonic(AmbisonicConfig::new(Order::Acn, Scaling::Sn3d)),
            ),
            (three, 3, None, PortDetails::None),
            (ChannelMap::EMPTY, 0, None, PortDetails::None),
        ];
        for (map, count, port_type, details) in cases {
            let mut surround = [0; MAX_CHANNELS];
            let request =
                ConfigurationRequest::from_channel_map(Direction::Input, 3, &map, &mut surround)
                    .unwrap();
            let mut expected =
                ConfigurationRequest::new(Direction::Input, 3, ChannelCount::from_count(count));
            expected.port_type = port_type;
            expected.details = details;
            assert_eq!(request, expected, "{map:?}");
        }
    }

    #[test]
    fn each_surround_id_of_surround_h_is_its_speaker() {
        use Speaker::*;
        // CLAP_SURROUND_FL (0) to CLAP_SURROUND_TSR (19), in the header's order.
        let speakers = [
            FrontLeft,
            FrontRight,
            FrontCenter,
            LowFrequency,
            BackLeft,
            BackRight,
            FrontLeftOfCenter,
            FrontRightOfCenter,
            BackCenter,
            SideLeft,
            SideRight,
            TopCenter,
            TopFrontLeft,
            TopFrontCenter,
            TopFrontRight,
            TopBackLeft,
            TopBackCenter,
            TopBackRight,
            TopSideLeft,
            TopSideRight,
        ];
        for (id, speaker) in (0u8..).zip(speakers) {
            let channel = SurroundChannel::try_from(speaker).unwrap();
            assert_eq!(u8::from(channel), id, "{speaker:?}");
        }
        for speaker in [LowFrequency2, FrontLeftWide, Unassigned] {
            assert_eq!(SurroundChannel::try_from(speaker), Err(speaker));
        }
    }

    #[test]
    fn each_ambisonic_format_is_the_config_of_ambisonic_h() {
        use AmbisonicNormalization as N;
        use AmbisonicOrdering as O;
        let order = AmbisonicOrder::new(1).unwrap();
        // CLAP_AMBISONIC_ORDERING_FUMA 0, ACN 1; NORMALIZATION_MAXN 0, SN3D 1, N3D 2, SN2D 3, N2D 4.
        for (ordering, ordering_id) in [(O::FuMa, 0), (O::Acn, 1)] {
            for (normalization, normalization_id) in [
                (N::MaxN, 0),
                (N::Sn3d, 1),
                (N::N3d, 2),
                (N::Sn2d, 3),
                (N::N2d, 4),
            ] {
                let format = AmbisonicFormat::new(order, ordering, normalization).unwrap();
                let config = AmbisonicConfig::try_from(format).unwrap();
                assert_eq!(
                    (u32::from(config.ordering), u32::from(config.normalization)),
                    (ordering_id, normalization_id),
                    "{format:?}"
                );
            }
        }
    }

    #[test]
    fn a_map_clap_cannot_say_is_no_request() {
        let order = AmbisonicOrder::new(1).unwrap();
        let fuma_scaled =
            AmbisonicFormat::new(order, AmbisonicOrdering::Acn, AmbisonicNormalization::FuMa)
                .unwrap();
        for map in [
            ChannelMap::Speakers(SpeakerArrangement::new([Speaker::LowFrequency2]).unwrap()),
            ChannelMap::Speakers(SpeakerArrangement::new([Speaker::FrontLeftWide]).unwrap()),
            ChannelMap::Ambisonic(fuma_scaled),
        ] {
            let mut surround = [0; MAX_CHANNELS];
            let request =
                ConfigurationRequest::from_channel_map(Direction::Output, 0, &map, &mut surround);
            assert_eq!(request, None, "{map:?}");
        }
    }
}
