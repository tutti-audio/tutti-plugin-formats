use tutti_au::{
    ComponentId, Error, ErrorKind, FourCc, Inactive, Plugin, Preset, Status, component_type,
};
use tutti_au_test_plugin::{MUSIC_EFFECT, V2_EFFECT, Variant};

use super::support::{apple, instantiate, load, test_unit};

trials!(
    a_state_restores_the_values_it_was_saved_with,
    a_state_a_version_2_unit_does_not_take_is_an_error,
    bytes_that_are_no_state_do_not_reach_the_unit,
    factory_presets_are_listed_and_set,
    a_preset_a_version_2_unit_does_not_take_is_an_error,
    a_users_preset_is_saved_read_set_and_deleted,
    a_users_preset_of_a_version_2_unit_is_refused,
    a_list_the_unit_answers_with_nil_is_empty,
    a_state_says_which_unit_it_is_of,
);

fn a_list_the_unit_answers_with_nil_is_empty() {
    let plugin = load(Variant::NilAnswers);
    assert_eq!(plugin.user_presets(), []);
    assert!(plugin.midi_output_names().is_empty());
    assert_eq!(plugin.parameters_for_overview(4), []);
    assert!(plugin.input_buses().is_empty());
    let error = plugin.input_buses().set_count(1).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(plugin.output_buses().len(), 2);
    // A preset the unit gave no name.
    assert_eq!(plugin.factory_presets(), [preset(0, "")]);
}

/// An `.aupreset` file of the version 2 test unit, without the data the unit needs.
const NO_DATA: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>version</key><integer>0</integer></dict></plist>"#;

fn a_state_says_which_unit_it_is_of() {
    for id in [
        apple(component_type::EFFECT, *b"dely"),
        apple(FourCc::new(*b"aumu"), *b"dls "),
    ] {
        let plugin = instantiate(id).expect("Apple's unit");
        for state in [plugin.full_state(), plugin.full_state_for_document()] {
            let state = state.expect("a state");
            assert_eq!(ComponentId::from_state(&state).unwrap(), Some(id));
        }
    }
    assert_eq!(ComponentId::from_state(NO_DATA.as_bytes()).unwrap(), None);
    // Codes that do not fit in 32 bits name no unit.
    let codes = ["type", "subtype", "manufacturer"]
        .map(|key| format!("<key>{key}</key><integer>4294967297</integer>"));
    let too_large = NO_DATA.replace("<dict>", &format!("<dict>{}", codes.concat()));
    assert_eq!(ComponentId::from_state(too_large.as_bytes()).unwrap(), None);
    let error = ComponentId::from_state(b"no state").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
}

const INVALID_VALUE: Status = Status::new(-10851);

fn first_value(plugin: &Plugin<Inactive>) -> f32 {
    plugin.parameters()[0].value()
}

fn preset(number: isize, name: &str) -> Preset {
    Preset {
        number,
        name: name.to_owned(),
    }
}

fn a_state_restores_the_values_it_was_saved_with() {
    for (unit, value) in [(MUSIC_EFFECT, 440.0), (V2_EFFECT, 0.625)] {
        let mut plugin = test_unit(unit);
        let initial = first_value(&plugin);
        plugin.parameters()[0].set_value(value);
        let document = plugin.full_state_for_document().unwrap();
        let plain = plugin.full_state().unwrap();
        type Set = fn(&mut Plugin<Inactive>, &[u8]) -> Result<(), Error>;
        let ways: [(Set, _); 2] = [
            (Plugin::set_full_state_for_document, &document),
            (Plugin::set_full_state, &plain),
        ];
        for (set, state) in ways {
            // Taken before the state is set, it reads the new value too.
            let parameter = plugin.parameters().remove(0);
            parameter.set_value(initial);
            set(&mut plugin, state).unwrap();
            assert_eq!(parameter.value(), value);
        }
        // Another instance takes it as well.
        let mut other = test_unit(unit);
        other.set_full_state_for_document(&document).unwrap();
        assert_eq!(first_value(&other), value);
    }
}

fn a_state_a_version_2_unit_does_not_take_is_an_error() {
    let mut plugin = test_unit(V2_EFFECT);
    for result in [
        plugin.set_full_state(NO_DATA.as_bytes()),
        plugin.set_full_state_for_document(NO_DATA.as_bytes()),
    ] {
        let error = result.unwrap_err();
        assert_eq!(
            (error.kind(), error.status()),
            (ErrorKind::Refused, Some(INVALID_VALUE))
        );
    }
}

fn bytes_that_are_no_state_do_not_reach_the_unit() {
    let mut plugin = test_unit(MUSIC_EFFECT);
    let list = NO_DATA.replace(
        "<dict><key>version</key><integer>0</integer></dict>",
        "<array/>",
    );
    for bytes in [&b""[..], b"not a list", list.as_bytes()] {
        let error = plugin.set_full_state(bytes).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
    }
}

fn factory_presets_are_listed_and_set() {
    for (unit, names, values) in [
        (MUSIC_EFFECT, ["Dark", "Bright"], [100.0, 10_000.0]),
        (V2_EFFECT, ["Quiet", "Loud"], [0.1, 0.9]),
    ] {
        let mut plugin = test_unit(unit);
        let presets = plugin.factory_presets();
        assert_eq!(presets, [preset(0, names[0]), preset(1, names[1])]);
        for (preset, value) in presets.iter().zip(values) {
            assert!(!preset.is_user());
            plugin.set_current_preset(preset).unwrap();
            assert_eq!(first_value(&plugin), value);
            assert_eq!(plugin.current_preset().as_ref(), Some(preset));
        }
    }
}

fn a_preset_a_version_2_unit_does_not_take_is_an_error() {
    let mut plugin = test_unit(V2_EFFECT);
    let error = plugin.set_current_preset(&preset(7, "None")).unwrap_err();
    assert_eq!(
        (error.kind(), error.status()),
        (ErrorKind::Refused, Some(INVALID_VALUE))
    );
    assert_eq!(first_value(&plugin), 0.25);
}

fn a_users_preset_is_saved_read_set_and_deleted() {
    let mut plugin = test_unit(MUSIC_EFFECT);
    assert!(plugin.supports_user_presets());
    plugin.parameters()[0].set_value(440.0);
    let saved = plugin.save_user_preset(&Preset::user("Mine")).unwrap();
    // The number is the unit's own.
    assert_eq!(saved, preset(-10, "Mine"));
    assert_eq!(plugin.user_presets(), std::slice::from_ref(&saved));

    plugin.parameters()[0].set_value(20.0);
    let state = plugin.preset_state(&saved).unwrap();
    assert_eq!(first_value(&plugin), 20.0);
    plugin.set_full_state(&state).unwrap();
    assert_eq!(first_value(&plugin), 440.0);
    plugin.parameters()[0].set_value(20.0);
    plugin.set_current_preset(&saved).unwrap();
    assert_eq!(first_value(&plugin), 440.0);

    plugin.delete_user_preset(&saved).unwrap();
    assert!(plugin.user_presets().is_empty());
    assert_eq!(
        plugin.delete_user_preset(&saved).unwrap_err().kind(),
        ErrorKind::Refused
    );
    assert_eq!(
        plugin.preset_state(&saved).unwrap_err().kind(),
        ErrorKind::Refused
    );
}

fn a_users_preset_of_a_version_2_unit_is_refused() {
    let mut plugin = test_unit(V2_EFFECT);
    assert!(!plugin.supports_user_presets());
    let before = plugin.current_preset();
    let error = plugin.set_current_preset(&Preset::user("Mine"));
    assert_eq!(error.unwrap_err().kind(), ErrorKind::Refused);
    assert_eq!(plugin.current_preset(), before);
}
