use tutti_au::{Active, Plugin};

fn set(plugin: &mut Plugin<Active>) {
    let _ = plugin.input_buses().set_count(2);
}

fn main() {}
