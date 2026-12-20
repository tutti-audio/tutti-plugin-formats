use tutti_ara::Bound;
use tutti_buffers::MaxBlock;
use tutti_clap::events::EventCapacity;
use tutti_clap::plugin::{Inactive, Plugin};
use tutti_units::{SampleRate, Samples};

// The view holds the plug-in's `&mut` for as long as it lives: `activate` takes the plug-in by value.
fn activate_under_a_view(mut plugin: Plugin<Inactive>, mut bound: Bound<tutti_ara::clap::Clap>, rate: SampleRate) {
    let view = tutti_ara::clap::playback_renderer(&mut bound, &mut plugin).unwrap();
    let _ = plugin.activate(
        rate,
        Samples::new(1),
        MaxBlock::new(Samples::new(64)).unwrap(),
        EventCapacity::new(4, 0),
    );
    drop(view);
}

fn main() {}
