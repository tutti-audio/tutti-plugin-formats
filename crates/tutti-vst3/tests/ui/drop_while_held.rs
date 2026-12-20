use tutti_vst3::plugin::{Active, Plugin, Processor};

fn drop_while_held(mut plugin: Plugin<Active>, mut processor: Processor) {
    let (audio, _plugin) = plugin.enter_on_main_thread(&mut processor).unwrap();
    drop(plugin);
    drop(audio);
}

fn main() {}
