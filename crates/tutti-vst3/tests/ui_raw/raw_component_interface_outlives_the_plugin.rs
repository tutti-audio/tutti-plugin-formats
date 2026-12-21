use tutti_vst3::{InterfaceId, Inactive, Plugin};

fn raw_component_interface_outlives_the_plugin(mut plugin: Plugin<Inactive>, iid: InterfaceId) {
    let raw = plugin.raw_component_interface(&iid).unwrap();
    drop(plugin);
    let _ = raw.as_ptr();
}

fn main() {}
