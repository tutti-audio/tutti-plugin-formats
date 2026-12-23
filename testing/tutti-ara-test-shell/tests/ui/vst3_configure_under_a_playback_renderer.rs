use tutti_ara::ExtensionInstance;
use tutti_vst3::{Inactive, Plugin, ProcessSetup};

// The view holds the plug-in's `&mut` for as long as it lives: `configure` takes the plug-in by value.
fn configure_under_a_view(mut plugin: Plugin<Inactive>, mut bound: ExtensionInstance, setup: ProcessSetup) {
    let view = tutti_ara::vst3::playback_renderer(&mut bound, &mut plugin).unwrap();
    let _ = plugin.configure::<f32>(setup);
    drop(view);
}

fn main() {}
