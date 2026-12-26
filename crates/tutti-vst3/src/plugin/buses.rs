//! The plugin's buses: what it has, their arrangements and which are active.

use tutti_buffers::ChannelCount;
use tutti_vst3_sys::Steinberg::Vst::{
    BusInfo as RawBusInfo, IAudioProcessorTrait, IComponentTrait, RoutingInfo as RawRouting,
};
use tutti_vst3_sys::Steinberg::int32;

use crate::bus::{
    AudioBusLayout, BusFlags, BusInfo, BusLayout, BusType, Direction, MediaType, ProposalReply,
    RoutingInfo,
};
use crate::error::{Call, Error, ErrorKind};
use crate::ext::walk::{Source, walk_type};
use crate::id::SpeakerMask;
use crate::text;
use crate::tresult::{Reading, only_ok, read, refusal};

use super::states::PreActive;
use super::{Inner, Plugin};

/// The most buses of one media type and direction the binding reads from a plugin.
const MAX_BUSES: usize = 4096;

/// What `activate` reads once: the buses of the plugin.
#[derive(Clone, Debug)]
pub(super) struct Layout {
    pub(super) audio_in: Vec<u32>,
    pub(super) audio_out: Vec<u32>,
    pub(super) event_in: Vec<u32>,
    pub(super) event_out: Vec<u32>,
    /// Whether each audio bus is active, and the bus indexes of the active ones in order: the
    /// blocks carry buffers for those only.
    pub(super) active_in: Vec<bool>,
    pub(super) active_out: Vec<bool>,
    pub(super) idx_in: Vec<usize>,
    pub(super) idx_out: Vec<usize>,
    pub(super) public: BusLayout,
}

/// A bus index as the C ABI's `int32`.
pub(crate) fn bus_index(operation: Call, index: usize) -> Result<int32, Error> {
    int32::try_from(index).map_err(|_| {
        Error::new(
            operation,
            ErrorKind::InvalidInput,
            "the bus index does not fit an int32",
        )
    })
}

pub(crate) fn media_raw(media: MediaType) -> i32 {
    match media {
        MediaType::Audio => 0,
        MediaType::Event => 1,
    }
}

pub(crate) fn direction_raw(direction: Direction) -> i32 {
    match direction {
        Direction::Input => 0,
        Direction::Output => 1,
    }
}

impl Inner {
    fn bus_count(&self, media: MediaType, direction: Direction) -> Result<usize, Error> {
        // SAFETY: `[UI-thread & Initialized]`.
        let n = unsafe {
            self.component()
                .getBusCount(media_raw(media), direction_raw(direction))
        };
        usize::try_from(n).map_err(|_| {
            Error::malformed(
                Call::BusInfo,
                "the component counted a negative number of buses",
            )
        })
    }

    fn bus_info(
        &self,
        media: MediaType,
        direction: Direction,
        index: usize,
    ) -> Result<BusInfo, Error> {
        let op = Call::BusInfo;
        // SAFETY: an all-zero `BusInfo` is valid plain data.
        let mut raw: RawBusInfo = unsafe { std::mem::zeroed() };
        // SAFETY: `raw` is the plugin's out-parameter.
        let r = unsafe {
            self.component().getBusInfo(
                media_raw(media),
                direction_raw(direction),
                index as int32,
                &mut raw,
            )
        };
        only_ok(op, r, "the component declined to describe a bus it counted")?;
        let Ok(channels) = u32::try_from(raw.channelCount) else {
            return Err(Error::malformed(op, "a bus has a negative channel count"));
        };
        let channels = ChannelCount::try_from(channels)
            .map_err(|_| Error::malformed(op, "a bus has more channels than a host can hold"))?;
        let name = text::utf16(&raw.name)
            .ok_or_else(|| Error::malformed(op, "a bus's name has an unpaired surrogate"))?;
        let info = BusInfo::new(media, direction, channels, name)
            .with_kind(if raw.busType == 1 {
                BusType::Aux
            } else {
                BusType::Main
            })
            .with_flags(BusFlags::from_bits_retain(raw.flags));
        if media != MediaType::Audio {
            return Ok(info);
        }
        // The SDK's host sizes a bus's buffers from `BusInfo::channelCount` and never asks for the arrangement
        // (hosting/processdata.cpp), and its AU wrapper uses a bus whose arrangement is refused
        // (auwrapper/auwrapper.mm, `AUWrapper::Initialize`). So a refusal leaves the bus without one, and the two
        // counts are not compared, although they "should be always return the same information"
        // (ivstaudioprocessor.h).
        Ok(match self.arrangement(direction, index) {
            Ok(arrangement) => info.with_arrangement(arrangement),
            Err(_) => info,
        })
    }

    fn arrangement(&self, direction: Direction, index: usize) -> Result<SpeakerMask, Error> {
        let index = bus_index(Call::SetBusArrangements, index)?;
        let mut raw = 0u64;
        // SAFETY: `raw` is the plugin's out-parameter.
        let r = unsafe {
            self.processor()
                .getBusArrangement(direction_raw(direction), index, &mut raw)
        };
        only_ok(
            Call::SetBusArrangements,
            r,
            "the plugin declined to give a bus arrangement",
        )?;
        Ok(SpeakerMask::from_bits(raw))
    }

    /// Everything `activate` needs to know of the buses, read once.
    pub(super) fn read_layout(&self) -> Result<Layout, Error> {
        let read = |media, direction| -> Result<Vec<BusInfo>, Error> {
            let count = self.bus_count(media, direction)?;
            if count > MAX_BUSES {
                return Err(Error::malformed(
                    Call::BusInfo,
                    "the component counted more buses than any host supports",
                ));
            }
            (0..count)
                .map(|i| self.bus_info(media, direction, i))
                .collect()
        };
        let audio_in = read(MediaType::Audio, Direction::Input)?;
        let audio_out = read(MediaType::Audio, Direction::Output)?;
        let event_in = read(MediaType::Event, Direction::Input)?;
        let event_out = read(MediaType::Event, Direction::Output)?;
        let active = |output: bool, n: usize| -> Vec<bool> {
            (0..n)
                .map(|i| self.bus_active.contains(&(output, i)))
                .collect()
        };
        let records = |output: bool, buses: &[BusInfo]| -> Vec<AudioBusLayout> {
            buses
                .iter()
                .zip(active(output, buses.len()))
                .map(|(bus, on)| AudioBusLayout::new(bus.channels, bus.arrangement, on))
                .collect()
        };
        let public = BusLayout::new(
            records(false, &audio_in),
            records(true, &audio_out),
            event_in.iter().map(|b| u32::from(b.channels)).collect(),
            event_out.iter().map(|b| u32::from(b.channels)).collect(),
        );
        let active_in = active(false, audio_in.len());
        let active_out = active(true, audio_out.len());
        let indexes =
            |flags: &[bool]| -> Vec<usize> { (0..flags.len()).filter(|&i| flags[i]).collect() };
        Ok(Layout {
            audio_in: audio_in.iter().map(|b| u32::from(b.channels)).collect(),
            audio_out: audio_out.iter().map(|b| u32::from(b.channels)).collect(),
            event_in: event_in.iter().map(|b| u32::from(b.channels)).collect(),
            event_out: event_out.iter().map(|b| u32::from(b.channels)).collect(),
            idx_in: indexes(&active_in),
            idx_out: indexes(&active_out),
            active_in,
            active_out,
            public,
        })
    }
}

walk_type! {
    /// The buses of one media type and direction: see [`Plugin::buses`].
    Buses<'a> over BusSource<'a> => BusInfo
}

/// What [`Buses`] reads an index with.
#[derive(Clone, Copy)]
pub(crate) struct BusSource<'a> {
    inner: &'a Inner,
    media: MediaType,
    direction: Direction,
}

impl Source for BusSource<'_> {
    type Item = BusInfo;

    fn read(&mut self, index: usize) -> Result<BusInfo, Error> {
        self.inner.bus_info(self.media, self.direction, index)
    }
}

impl<S: PreActive> Plugin<S> {
    /// Returns the plugin's buses of one kind (`media`) and direction.
    ///
    /// The count is read once. An item the plugin refuses is that item's `Err`, and the walk goes
    /// on. Every state before activation offers this, as the header marks the bus calls
    /// "Initialized".
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] if the count is negative.
    ///
    /// # Examples
    ///
    /// Looking at the buses of the test effect, and changing one:
    ///
    /// ```
    /// use tutti_vst3::{BusType, Direction, MediaType, ProposalReply, SpeakerMask};
    /// # use tutti_vst3::{Host, Module};
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, tutti_vst3_test_plugin::library_path())?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.filter_map(Result::ok)
    /// #     .find(|c| c.is_effect()).ok_or("none")?;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "docs")?, &class.id)?;
    ///
    /// let inputs: Vec<_> = plugin
    ///     .buses(MediaType::Audio, Direction::Input)?
    ///     .collect::<Result<_, _>>()?;
    /// assert_eq!(inputs.len(), 2);
    /// assert_eq!(inputs[1].kind, BusType::Aux);
    /// assert_eq!(plugin.bus_info(MediaType::Audio, Direction::Input, 1)?, inputs[1]);
    ///
    /// // Switch the side input on and off again.
    /// plugin.activate_bus(MediaType::Audio, Direction::Input, 1)?;
    /// plugin.deactivate_bus(MediaType::Audio, Direction::Input, 1)?;
    ///
    /// // Ask for a mono output, leaving the other buses as they are.
    /// let reply = plugin.propose_arrangements(&[(Direction::Output, 0, SpeakerMask::MONO)])?;
    /// assert_eq!(reply, ProposalReply::Accepted);
    /// assert_eq!(plugin.bus_arrangement(Direction::Output, 0)?, SpeakerMask::MONO);
    ///
    /// // Or give every audio bus an arrangement at once: two inputs, one output.
    /// let reply = plugin.set_bus_arrangements(
    ///     &[SpeakerMask::STEREO, SpeakerMask::MONO],
    ///     &[SpeakerMask::STEREO],
    /// )?;
    /// assert_eq!(reply, ProposalReply::Accepted);
    /// # Ok(())
    /// # }
    /// ```
    pub fn buses(&self, media: MediaType, direction: Direction) -> Result<Buses<'_>, Error> {
        Ok(Buses::new(
            Call::BusInfo,
            Ok(self.inner.bus_count(media, direction)?),
            BusSource {
                inner: &self.inner,
                media,
                direction,
            },
        ))
    }

    /// Returns one bus by its index.
    ///
    /// The index is what [`activate_bus`](Self::activate_bus) takes, and the order of the buses is
    /// the order of a block's buffers.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::NotFound`] for an index the plugin does not have.
    /// - [`ErrorKind::Malformed`] for a bad reply.
    ///
    /// See [`buses`](Self::buses) for an example.
    pub fn bus_info(
        &self,
        media: MediaType,
        direction: Direction,
        index: usize,
    ) -> Result<BusInfo, Error> {
        if index >= self.inner.bus_count(media, direction)? {
            return Err(Error::new(
                Call::BusInfo,
                ErrorKind::NotFound,
                "the plugin has no such bus",
            ));
        }
        self.inner.bus_info(media, direction, index)
    }

    /// Returns the output that the input named by `routing` goes to, when the plugin says
    /// (`getRoutingInfo`).
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Refused`] for `kResultFalse` and [`ErrorKind::Unsupported`] for
    ///   `kNotImplemented`: there is no route.
    /// - [`ErrorKind::Malformed`] for a reply that cannot be legal.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::{Inactive, MediaType, Plugin, RoutingInfo};
    ///
    /// fn where_does_it_go(plugin: &Plugin<Inactive>) {
    ///     match plugin.routing_info(&RoutingInfo::new(MediaType::Event, 0)) {
    ///         Ok(out) => println!("event bus 0 goes to {:?} bus {}", out.media, out.bus),
    ///         Err(no_route) => println!("{no_route}"),
    ///     }
    /// }
    /// ```
    pub fn routing_info(&self, routing: &RoutingInfo) -> Result<RoutingInfo, Error> {
        let mut input = RawRouting {
            mediaType: media_raw(routing.media),
            busIndex: bus_index(Call::BusInfo, routing.bus as usize)?,
            channel: routing
                .channel
                .and_then(|c| i32::try_from(c).ok())
                .unwrap_or(-1),
        };
        let mut output = input;
        // SAFETY: both are the plugin's in- and out-parameters.
        let r = unsafe {
            self.inner
                .component()
                .getRoutingInfo(&mut input, &mut output)
        };
        match read(r) {
            Reading::Ok => {
                let media = match output.mediaType {
                    0 => MediaType::Audio,
                    1 => MediaType::Event,
                    _ => {
                        return Err(Error::malformed(
                            Call::BusInfo,
                            "a routing names a media type that does not exist",
                        ));
                    }
                };
                let bus = u32::try_from(output.busIndex).map_err(|_| {
                    Error::malformed(Call::BusInfo, "a routing names a negative bus")
                })?;
                let mut out = RoutingInfo::new(media, bus);
                if output.channel >= 0 {
                    out = out.with_channel(output.channel as u32);
                }
                Ok(out)
            }
            Reading::Other => Err(refusal(
                Call::BusInfo,
                r,
                "the plugin answered a tresult outside the set",
            )),
            _ => Err(refusal(Call::BusInfo, r, "the plugin gave no route")),
        }
    }

    /// Returns which speakers an audio bus feeds, as the plugin says now.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] if the plugin declines.
    ///
    /// See [`buses`](Self::buses) for an example.
    pub fn bus_arrangement(
        &self,
        direction: Direction,
        index: usize,
    ) -> Result<SpeakerMask, Error> {
        self.inner.arrangement(direction, index)
    }

    /// Asks for new speaker arrangements on some audio buses, and keeps the rest
    /// (`setBusArrangements`).
    ///
    /// The VST 3 call takes one arrangement for every bus. So each bus not named in `changes` is
    /// sent the one `getBusArrangement` answers now, as the SDK's side chain test does
    /// (`testsuite/bus/sidechainarrangement.cpp`). Nothing is filled in or altered: an empty
    /// arrangement, asked for or current, is offered as it is.
    ///
    /// What the plugin did is read back with [`bus_info`](Self::bus_info) or
    /// [`bus_arrangement`](Self::bus_arrangement), whatever the reply.
    ///
    /// # Errors
    ///
    /// Before the plugin is offered anything:
    ///
    /// - [`ErrorKind::InvalidInput`] for a bus named twice.
    /// - [`ErrorKind::NotFound`] for a bus the plugin does not have.
    /// - [`ErrorKind::Refused`] or [`ErrorKind::Malformed`] for an unnamed bus whose arrangement
    ///   cannot be read (so name it in `changes`).
    ///
    /// Then as [`set_bus_arrangements`](Self::set_bus_arrangements).
    ///
    /// See [`buses`](Self::buses) for an example.
    pub fn propose_arrangements(
        &mut self,
        changes: &[(Direction, usize, SpeakerMask)],
    ) -> Result<ProposalReply, Error> {
        let error = |kind, what| Error::new(Call::SetBusArrangements, kind, what);
        let buses = |direction| -> Result<Vec<Option<SpeakerMask>>, Error> {
            let count = self.inner.bus_count(MediaType::Audio, direction)?;
            if count > MAX_BUSES {
                return Err(Error::malformed(
                    Call::BusInfo,
                    "the component counted more buses than any host supports",
                ));
            }
            Ok(vec![None; count])
        };
        let mut inputs = buses(Direction::Input)?;
        let mut outputs = buses(Direction::Output)?;
        for &(direction, index, mask) in changes {
            let list = match direction {
                Direction::Input => &mut inputs,
                Direction::Output => &mut outputs,
            };
            let slot = list
                .get_mut(index)
                .ok_or_else(|| error(ErrorKind::NotFound, "no such audio bus"))?;
            if slot.replace(mask).is_some() {
                return Err(error(
                    ErrorKind::InvalidInput,
                    "a bus is given two arrangements",
                ));
            }
        }
        let complete = |direction, list: Vec<Option<SpeakerMask>>| {
            list.into_iter()
                .enumerate()
                .map(|(index, asked)| {
                    asked.map_or_else(|| self.inner.arrangement(direction, index), Ok)
                })
                .collect::<Result<Vec<_>, Error>>()
        };
        let inputs = complete(Direction::Input, inputs)?;
        let outputs = complete(Direction::Output, outputs)?;
        self.set_bus_arrangements(&inputs, &outputs)
    }

    /// Offers the plugin a speaker arrangement for every audio bus (`setBusArrangements`).
    ///
    /// [`ProposalReply::Accepted`] means it took them. [`ProposalReply::Adapted`] means it kept or
    /// chose others.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`] if there are more buses than an `int32` counts, or not one
    ///   arrangement per audio bus (the plugin is not called).
    /// - [`ErrorKind::Refused`] or [`ErrorKind::Malformed`] for the plugin's answer.
    ///
    /// See [`buses`](Self::buses) for an example.
    ///
    /// Read what the plugin kept with [`bus_arrangement`](Self::bus_arrangement), and propose again
    /// or accept it.
    ///
    /// # How this follows the SDK
    ///
    /// The binding does with arrangements what the SDK's hosting code does, and nothing more (paths
    /// are under `public.sdk/source/vst`):
    ///
    /// - A bus's buffers have `BusInfo::channelCount` channels (`hosting/processdata.cpp`,
    ///   `HostProcessData::createBuffers`), which asks for no arrangement. `ivstaudioprocessor.h`
    ///   says `getBusInfo` and `getBusArrangement` "should be always return the same information",
    ///   and the validator fails a plugin whose counts differ
    ///   (`testsuite/bus/checkaudiobusarrangement.cpp`), but the host side does not compare them:
    ///   the arrangement is reported as read.
    /// - A plugin that declines `getBusArrangement` still has its buses used, without one
    ///   (`auwrapper/auwrapper.mm`, `AUWrapper::Initialize`).
    /// - The unnamed buses of a proposal are offered their current arrangements
    ///   (`testsuite/bus/sidechainarrangement.cpp`); the header: "The host should always deliver
    ///   the same number of input and output busses than the plug-in needs". No arrangement is
    ///   substituted, so a bus of no channels is offered the empty one, which the wrappers also
    ///   send (`auwrapper/auwrapper.mm`, `numChannelsToSpeakerArrangement`). The SDK does not say
    ///   what to send for a bus whose arrangement cannot be read, so such a proposal is an error.
    pub fn set_bus_arrangements(
        &mut self,
        inputs: &[SpeakerMask],
        outputs: &[SpeakerMask],
    ) -> Result<ProposalReply, Error> {
        let (Ok(ni), Ok(no)) = (
            int32::try_from(inputs.len()),
            int32::try_from(outputs.len()),
        ) else {
            return Err(Error::new(
                Call::SetBusArrangements,
                ErrorKind::InvalidInput,
                "too many buses",
            ));
        };
        // The header: the host delivers as many arrangements as the plugin has buses.
        if self.inner.bus_count(MediaType::Audio, Direction::Input)? != inputs.len()
            || self.inner.bus_count(MediaType::Audio, Direction::Output)? != outputs.len()
        {
            return Err(Error::new(
                Call::SetBusArrangements,
                ErrorKind::InvalidInput,
                "the arrangements are not one per audio bus of the plugin",
            ));
        }
        let mut ins: Vec<u64> = inputs.iter().map(|m| m.bits()).collect();
        let mut outs: Vec<u64> = outputs.iter().map(|m| m.bits()).collect();
        // SAFETY: the arrays are valid for the counts; the plugin reads them during the call.
        let r = unsafe {
            self.inner
                .processor()
                .setBusArrangements(ins.as_mut_ptr(), ni, outs.as_mut_ptr(), no)
        };
        match read(r) {
            Reading::Ok => Ok(ProposalReply::Accepted),
            Reading::False => Ok(ProposalReply::Adapted),
            _ => Err(refusal(
                Call::SetBusArrangements,
                r,
                "the plugin refused the bus arrangements",
            )),
        }
    }

    /// Switches a bus on (`activateBus`). All buses start off.
    ///
    /// It is allowed before `setupProcessing`, which widens the header's "Setup Done".
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] if the plugin declines.
    ///
    /// See [`buses`](Self::buses) for an example.
    pub fn activate_bus(
        &mut self,
        media: MediaType,
        direction: Direction,
        index: usize,
    ) -> Result<(), Error> {
        self.set_bus_active(media, direction, index, true)
    }

    /// Switches a bus off. It is the reverse of [`activate_bus`](Self::activate_bus).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] if the plugin declines.
    ///
    /// See [`buses`](Self::buses) for an example.
    pub fn deactivate_bus(
        &mut self,
        media: MediaType,
        direction: Direction,
        index: usize,
    ) -> Result<(), Error> {
        self.set_bus_active(media, direction, index, false)
    }

    fn set_bus_active(
        &mut self,
        media: MediaType,
        direction: Direction,
        index: usize,
        active: bool,
    ) -> Result<(), Error> {
        let index_raw = bus_index(Call::ActivateBus, index)?;
        // SAFETY: `[UI-thread]`.
        let r = unsafe {
            self.inner.component().activateBus(
                media_raw(media),
                direction_raw(direction),
                index_raw,
                u8::from(active),
            )
        };
        only_ok(
            Call::ActivateBus,
            r,
            "the plugin refused to (de)activate the bus",
        )?;
        if media == MediaType::Audio {
            let key = (direction == Direction::Output, index);
            if active {
                self.inner.bus_active.insert(key);
            } else {
                self.inner.bus_active.remove(&key);
            }
        }
        Ok(())
    }
}
