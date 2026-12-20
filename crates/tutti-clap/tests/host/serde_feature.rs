//! The `serde` feature: plain data round-trips, a plugin's cookie is never written, and a value a type
//! refuses does not deserialize.

use serde_json::{from_str, json, to_string, to_value};
use tutti_clap::ErrorKind;

use tutti_clap::events::{BeatsTimeline, LoopRange};
use tutti_clap::events::{
    EventCapacity, NoteAddress, NoteId, NoteOn, NoteOnAddress, Pan, PortIndex, SecondsTimeline,
    SignatureNumber, Tempo, TimeSignature, Transport,
};
use tutti_clap::ext::audio_ports::{AudioPortInfo, PortType};
use tutti_clap::ext::gui::WindowApi;
use tutti_clap::ext::params::{ParamInfo, ParamInfoFlags};
use tutti_clap::ext::preset_load::PresetLocationOwned;
use tutti_clap::ext::track_info::{TrackFlags, TrackInfo};
use tutti_clap::id::Id;
use tutti_clap::timestamp::Timestamp;
use tutti_clap::version::Version;
use tutti_midi1::MidiChannel;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_param::ParamId;
use tutti_units::{Beat, Velocity};

use crate::fixture::{INSTRUMENT, Lib, make};

/// `value` as JSON text and back.
fn round_trip<T>(value: &T) -> T
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    from_str(&to_string(value).unwrap()).unwrap()
}

#[test]
fn a_parameters_cookie_is_not_written_and_reads_back_as_none() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let params = plugin.params().expect("the plugin has parameters");
    let info = params.iter().next().unwrap().unwrap();
    assert!(info.cookie.is_some(), "the plugin issued a cookie");

    let value = to_value(&info).unwrap();
    assert!(value.get("cookie").is_none(), "{value}");
    assert_eq!(value["name"], "Gain");
    let back: ParamInfo = from_str(&value.to_string()).unwrap();
    assert_eq!(back.cookie, None);
    assert_eq!(
        (back.id, back.flags, &back.name, &back.module),
        (info.id, info.flags, &info.name, &info.module)
    );
    assert_eq!(
        (back.min_value, back.max_value, back.default_value),
        (info.min_value, info.max_value, info.default_value)
    );
}

#[test]
fn a_plugins_descriptor_and_ports_round_trip() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    let descriptor = plugin.descriptor().clone();
    assert_eq!(round_trip(&descriptor), descriptor);

    let ports = plugin.audio_ports().expect("the plugin has audio ports");
    let info: AudioPortInfo = ports
        .ports(tutti_clap::ext::audio_ports::Direction::Output)
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(round_trip(&info), info);
}

#[test]
fn records_the_app_builds_round_trip() {
    let transport = Transport::default()
        .with_playing(true)
        .with_loop_active(true)
        .with_tempo(Tempo::new(tutti_units::Bpm::new(121.5).unwrap()))
        .with_beats(
            BeatsTimeline::new(Beat::new(3.0), Beat::new(2.0), 1)
                .with_loop_range(LoopRange::new(Beat::new(1.0), Beat::new(5.0)).unwrap()),
        )
        .with_seconds(SecondsTimeline::new(tutti_units::Seconds::new(1.5)))
        .with_time_signature(TimeSignature::new(
            SignatureNumber::new(7).unwrap(),
            SignatureNumber::new(8).unwrap(),
        ));
    assert_eq!(round_trip(&transport), transport);
    // A loop that ends before it starts is not a range.
    assert!(from_str::<LoopRange>("[5.0,1.0]").is_err());

    let address = NoteOnAddress::new(
        PortIndex::new(1).unwrap(),
        MidiChannel::new(2).unwrap(),
        NoteNumber::new(60).unwrap(),
    )
    .with_note_id(NoteId::new(9).unwrap());
    let on = NoteOn::new(address, Velocity::new(0.5).unwrap());
    assert_eq!(round_trip(&on), on);

    let wildcard = NoteAddress::default().with_key(NoteNumber::new(64).unwrap());
    assert_eq!(round_trip(&wildcard), wildcard);

    let track = TrackInfo::default()
        .with_name("Drums")
        .with_audio(2, Some(PortType::from("vendor.quad")))
        .with_flags(TrackFlags::BUS | TrackFlags::RETURN);
    assert_eq!(round_trip(&track), track);

    let capacity = EventCapacity::new(16, 256);
    assert_eq!(round_trip(&capacity), capacity);
}

#[test]
fn a_param_info_the_app_builds_has_no_cookie_to_lose() {
    let info = ParamInfo::new(ParamId::new(3), "Cutoff", 20.0, 20_000.0, 1_000.0)
        .with_flags(ParamInfoFlags::IS_AUTOMATABLE)
        .with_module("Filter");
    assert_eq!(round_trip(&info), info);
}

#[test]
fn ids_units_versions_flags_and_enums_round_trip() {
    assert_eq!(to_value(Id::new(7).unwrap()).unwrap(), json!(7));
    assert_eq!(round_trip(&Id::new(7).unwrap()), Id::new(7).unwrap());
    assert_eq!(
        round_trip(&Pan::new(0.25).unwrap()),
        Pan::new(0.25).unwrap()
    );
    assert_eq!(round_trip(&Timestamp::new(86_400)), Timestamp::new(86_400));
    assert_eq!(round_trip(&Version::CURRENT), Version::CURRENT);
    let flags = ParamInfoFlags::IS_STEPPED | ParamInfoFlags::IS_ENUM;
    assert_eq!(round_trip(&flags), flags);
    assert_eq!(round_trip(&ErrorKind::Malformed), ErrorKind::Malformed);
    let location = PresetLocationOwned::File("/presets/a.fxp".into());
    assert_eq!(round_trip(&location), location);
}

#[test]
fn a_name_is_one_value_whatever_the_text_it_came_from() {
    assert_eq!(to_value(PortType::Stereo).unwrap(), json!("stereo"));
    assert_eq!(
        from_str::<PortType>("\"stereo\"").unwrap(),
        PortType::Stereo
    );
    assert_eq!(
        from_str::<PortType>("\"vendor.quad\"").unwrap(),
        PortType::from("vendor.quad")
    );
    assert_eq!(from_str::<WindowApi>("\"x11\"").unwrap(), WindowApi::X11);
    let other = WindowApi::from("vendor.api");
    assert_eq!(round_trip(&other), other);
}

#[test]
fn a_value_a_type_refuses_does_not_deserialize() {
    // `CLAP_INVALID_ID` is not an `Id`.
    assert!(from_str::<Id>("4294967295").is_err());
    assert!(from_str::<Id>("-1").is_err());
    // A note port index is `0..=i16::MAX`.
    assert!(from_str::<PortIndex>("-1").is_err());
    assert!(from_str::<PortIndex>("32768").is_err());
    // Pan is `0..=1`.
    assert!(from_str::<Pan>("1.5").is_err());
    // A MIDI channel is four bits, inside a record too.
    let mut address =
        to_value(NoteAddress::default().with_channel(MidiChannel::new(3).unwrap())).unwrap();
    address["channel"] = json!(16);
    assert!(from_str::<NoteAddress>(&address.to_string()).is_err());
    assert!(
        from_str::<Version>("{\"major\":1}").is_err(),
        "a field is missing"
    );
}
