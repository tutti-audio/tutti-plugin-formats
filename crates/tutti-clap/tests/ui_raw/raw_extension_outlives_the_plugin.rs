use tutti_clap::plugin::{Inactive, Plugin};

fn raw_extension_outlives_the_plugin(mut plugin: Plugin<Inactive>) {
    let raw = plugin.raw_extension(c"clap.params").unwrap();
    drop(plugin);
    let _ = raw.as_ptr();
}

fn main() {}
