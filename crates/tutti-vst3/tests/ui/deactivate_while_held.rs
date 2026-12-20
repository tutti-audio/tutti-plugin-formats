use tutti_vst3::plugin::{Active, Plugin, Processor};

fn deactivate_while_held(mut plugin: Plugin<Active>, mut processor: Processor) {
    let (audio, _plugin) = plugin.enter_here(&mut processor).unwrap();
    let _ = plugin.deactivate();
    drop(audio);
}

fn main() {}
