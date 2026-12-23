//! A plugin's state through a `.vstpreset` file into a second instance.

use tutti_param::ParamId;
use tutti_vst3::{ClassId, ErrorKind, PresetFile};
use tutti_vst3_test_plugin::{GAIN_CLASS, INSTRUMENT_CLASS, which};

use crate::fixture::{Lib, make};

#[test]
fn a_preset_carries_the_state_to_a_second_instance() {
    // What the first instance's `getState` writes: a gain of 1.5 and three bytes of controller state.
    let first = Lib::new();
    first.set_state(0, &1.5f32.to_le_bytes());
    first.set_state(1, &[7, 8, 9]);
    let mut plugin = make(&first, GAIN_CLASS);
    let preset = plugin.state().save_preset().unwrap();
    assert_eq!(preset.class_id, ClassId::from_bytes(GAIN_CLASS));
    let mut file = Vec::new();
    preset.write(&mut file).unwrap();
    let preset = PresetFile::read(file.as_slice()).unwrap();

    let second = Lib::new();
    let mut plugin = make(&second, GAIN_CLASS);
    plugin.state().load_preset(&preset).unwrap();
    let gain = plugin.params().unwrap().value(ParamId::new(7)).unwrap();
    assert_eq!(gain.get(), 0.75);
    assert_eq!(second.received_state(which::CONTROLLER).unwrap(), [7, 8, 9]);
}

#[test]
fn a_preset_of_another_class_or_without_a_component_state_is_refused() {
    let lib = Lib::new();
    let mut plugin = make(&lib, GAIN_CLASS);
    let mut other = PresetFile::new(ClassId::from_bytes(INSTRUMENT_CLASS));
    other.component = Some(1.5f32.to_le_bytes().to_vec());
    let empty = PresetFile::new(ClassId::from_bytes(GAIN_CLASS));
    for preset in [other, empty] {
        let error = plugin.state().load_preset(&preset).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
    }
    assert_eq!(lib.received_state(which::COMPONENT), None);
}
