use tutti_clap::plugin::{Active, Plugin, Processor};

fn move_while_held(mut plugin: Plugin<Active>, mut processor: Processor) {
    let (audio, _plugin) = plugin.enter_on_main_thread(&mut processor).unwrap();
    let moved = plugin;
    drop(audio);
    drop(moved);
}

fn main() {}
