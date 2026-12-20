use tutti_ara::Bound;
use tutti_vst3::plugin::{Inactive, Plugin};
use tutti_vst3::process::ProcessSetup;

// The view holds the plug-in's `&mut` for as long as it lives: `configure` takes the plug-in by value.
fn configure_under_a_view(mut plugin: Plugin<Inactive>, mut bound: Bound<tutti_ara::vst3::Vst3>, setup: ProcessSetup) {
    let view = tutti_ara::vst3::playback_renderer(&mut bound, &mut plugin).unwrap();
    let _ = plugin.configure::<f32>(setup);
    drop(view);
}

fn main() {}
