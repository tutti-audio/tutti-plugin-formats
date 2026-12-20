//! The text of the plain data types, and the conversions of the ids.

use tutti_param::ParamId;
use tutti_units::Normalized;
use tutti_vst3::bus::{BusInfo, BusType, Direction, MediaType, ProposalReply};
use tutti_vst3::events::BusChannel;
use tutti_vst3::ext::controller::ParamInfo;
use tutti_vst3::factory::{Category, ClassInfo, InfoSource};
use tutti_vst3::host::ProgressKind;
use tutti_vst3::id::{ClassId, InterfaceId, SpeakerMask, inline_uid};
use tutti_vst3::process::ProcessMode;

#[test]
fn the_closed_enums_print_one_lowercase_word() {
    assert_eq!(MediaType::Audio.to_string(), "audio");
    assert_eq!(MediaType::Event.to_string(), "event");
    assert_eq!(Direction::Input.to_string(), "input");
    assert_eq!(Direction::Output.to_string(), "output");
    assert_eq!(BusType::Main.to_string(), "main");
    assert_eq!(BusType::Aux.to_string(), "aux");
    assert_eq!(ProposalReply::Accepted.to_string(), "accepted");
    assert_eq!(ProposalReply::Adapted.to_string(), "adapted");
    assert_eq!(ProcessMode::Realtime.to_string(), "realtime");
    assert_eq!(ProcessMode::Offline.to_string(), "offline");
    assert_eq!(
        InfoSource::ClassInfoUnicode.to_string(),
        "getClassInfoUnicode"
    );
    assert_eq!(InfoSource::ModuleInfo.to_string(), "moduleinfo.json");
}

#[test]
fn a_category_prints_the_text_the_sdk_gives_it_and_parses_back() {
    assert_eq!(Category::AudioEffect.to_string(), "Audio Module Class");
    assert_eq!(
        Category::ComponentController.to_string(),
        "Component Controller Class"
    );
    assert_eq!(
        Category::Other("Test Class".into()).to_string(),
        "Test Class"
    );
    let class = ClassInfo::new(inline_uid(1, 2, 3, 4), "Synth", InfoSource::ClassInfo)
        .with_category(Category::AudioEffect);
    assert_eq!(class.category.to_string(), "Audio Module Class");
}

#[test]
fn a_class_prints_its_name_and_vendor() {
    let class = ClassInfo::new(inline_uid(1, 2, 3, 4), "Synth", InfoSource::ClassInfo);
    assert_eq!(class.to_string(), "Synth");
    assert_eq!(class.with_vendor("Acme").to_string(), "Synth (Acme)");
}

#[test]
fn a_class_names_its_kind_by_its_sub_categories() {
    let class = |subs: &str| {
        ClassInfo::new(inline_uid(1, 2, 3, 4), "X", InfoSource::ClassInfoUnicode)
            .with_sub_categories(subs)
    };
    assert!(class("Fx|Reverb").is_effect());
    assert!(!class("Fx|Reverb").is_instrument());
    assert!(class("Instrument|Synth").is_instrument());
    assert!(!class("Instrument|Synth").is_effect());
    assert!(!class("").is_effect() && !class("").is_instrument());
    assert!(class("Fx|Reverb").has_sub_category("Reverb"));
    assert!(
        !class("Fx|Reverb").has_sub_category("Rev"),
        "an exact match"
    );
}

#[test]
fn a_bus_a_channel_a_mask_and_a_parameter_print_what_names_them() {
    let bus = BusInfo::new(MediaType::Audio, Direction::Input, 2, "Main In");
    assert_eq!(bus.to_string(), "Main In (input audio, main, 2 channels)");
    assert_eq!(BusChannel::new(3).to_string(), "channel 3");
    assert_eq!(SpeakerMask::STEREO.to_string(), "0x3");
    let param = ParamInfo::new(ParamId::new(7), "Gain", Normalized::new(0.5).unwrap());
    assert_eq!(param.to_string(), "Gain (id 7)");
}

#[test]
fn an_interface_id_prints_and_parses_as_a_class_id_does() {
    let words = (0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
    let id = InterfaceId::from_inline_uid(words.0, words.1, words.2, words.3);
    assert_eq!(id.to_string(), "E831FF31F2D54301928EBBEE25697802");
    assert_eq!(id.to_string().parse::<InterfaceId>(), Ok(id));
    assert_eq!(
        id.to_string(),
        inline_uid(words.0, words.1, words.2, words.3).to_string()
    );
    assert!("E831".parse::<InterfaceId>().is_err());
    assert!("+1".repeat(16).parse::<InterfaceId>().is_err());
}

#[test]
fn a_class_id_converts_to_and_from_its_bytes() {
    let id = inline_uid(1, 2, 3, 4);
    let bytes: [u8; 16] = id.into();
    assert_eq!(bytes, id.to_bytes());
    assert_eq!(ClassId::from(bytes), id);
    assert_eq!(ClassId::from_bytes(bytes), id);
}

#[test]
fn a_progress_kind_made_from_a_number_is_never_other_for_a_known_one() {
    assert_eq!(ProgressKind::from(0), ProgressKind::AsyncStateRestoration);
    assert_eq!(ProgressKind::from(1), ProgressKind::UiBackgroundTask);
    assert!(ProgressKind::from(2) == ProgressKind::Other(2));
    assert!(matches!(
        ProgressKind::from(u32::MAX),
        ProgressKind::Other(..)
    ));
}
