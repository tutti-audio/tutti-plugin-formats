use tutti_clap::plugin::{Inactive, Plugin};

fn raw_plugin_outlives_the_plugin(plugin: Plugin<Inactive>) {
    // SAFETY: the compile error below is the point of this program.
    let raw = unsafe { plugin.raw_plugin() };
    drop(plugin);
    let _ = raw.as_ptr();
}

fn main() {}
