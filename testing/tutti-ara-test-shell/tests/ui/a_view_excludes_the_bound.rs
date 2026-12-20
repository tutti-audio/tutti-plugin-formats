use tutti_ara::Bound;
use tutti_clap::plugin::{Inactive, Plugin};

// A view holds the bound handle `&mut`: another view needs the first to end.
fn two_views(mut plugin: Plugin<Inactive>, mut bound: Bound<tutti_ara::clap::Clap>) {
    let first = tutti_ara::clap::playback_renderer(&mut bound, &mut plugin).unwrap();
    let second = bound.editor_renderer();
    drop((first, second));
}

fn main() {}
