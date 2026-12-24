use tutti_au::tutti_buffers::MaxBlock;
use tutti_au::tutti_units::SampleRate;
use tutti_au::{Active, Plugin};

fn activate(plugin: Plugin<Active>, rate: SampleRate, block: MaxBlock) {
    let _ = plugin.activate(rate, block);
}

fn main() {}
