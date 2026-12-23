//! A plugin's state through a `.vstpreset` file into a second instance.

use tutti_param::ParamId;
use tutti_vst3::{ClassId, PresetFile};
use tutti_vst3_test_plugin::{GAIN_CLASS, which};

use crate::fixture::{Lib, make};

#[test]
fn a_preset_carries_the_state_to_a_second_instance() {
    // What the first instance's `getState` writes: a gain of 1.5 and three bytes of controller state.
    let first = Lib::new();
    first.set_state(0, &1.5f32.to_le_bytes());
    first.set_state(1, &[7, 8, 9]);
    let mut plugin = make(&first, GAIN_CLASS);
    let state = plugin.state();
    let mut component = Vec::new();
    state.save_component(&mut component).unwrap();
    let mut controller = Vec::new();
    state.save_controller(&mut controller).unwrap();

    let mut preset = PresetFile::new(ClassId::from_bytes(GAIN_CLASS));
    preset.component = Some(component);
    preset.controller = Some(controller);
    let mut file = Vec::new();
    preset.write(&mut file).unwrap();
    let preset = PresetFile::read(file.as_slice()).unwrap();
    assert_eq!(preset.class_id, ClassId::from_bytes(GAIN_CLASS));

    let second = Lib::new();
    let mut plugin = make(&second, GAIN_CLASS);
    let component = preset.component.as_deref().unwrap();
    let controller = preset.controller.as_deref().unwrap();
    plugin.state().load_component(component).unwrap();
    plugin.state().load_controller(controller).unwrap();
    let gain = plugin.params().unwrap().value(ParamId::new(7)).unwrap();
    assert_eq!(gain.get(), 0.75);
    assert_eq!(second.received_state(which::CONTROLLER).unwrap(), [7, 8, 9]);
}
