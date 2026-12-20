use tutti_ara::Bound;
use tutti_ara::clap::Clap;
use tutti_vst3::plugin::{Inactive, Plugin};

// The two format crates number their plug-ins alike, so a bound value of one format must not be taken by the
// other's glue: `Bound<Clap>` is not `Bound<Vst3>`.
fn mix_up(mut plugin: Plugin<Inactive>, mut bound: Bound<Clap>) {
    let _ = tutti_ara::vst3::playback_renderer(&mut bound, &mut plugin);
}

fn main() {}
