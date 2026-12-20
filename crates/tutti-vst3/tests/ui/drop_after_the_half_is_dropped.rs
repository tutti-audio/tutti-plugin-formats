use tutti_vst3::plugin::{Active, Plugin, Processor};

fn drop_after_the_half_is_dropped(mut plugin: Plugin<Active>, mut processor: Processor) {
    let (audio, half) = plugin.enter_here(&mut processor).unwrap();
    let _ = half;
    drop(plugin);
    drop(audio);
}

fn main() {}
