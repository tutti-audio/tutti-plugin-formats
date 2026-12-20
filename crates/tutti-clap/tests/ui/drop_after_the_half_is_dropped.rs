use tutti_clap::plugin::{Active, Plugin, Processor};

fn drop_after_the_half_is_dropped(mut plugin: Plugin<Active>, mut processor: Processor) {
    let (audio, half) = plugin.enter_on_main_thread(&mut processor).unwrap();
    let _ = half;
    drop(plugin);
    drop(audio);
}

fn main() {}
