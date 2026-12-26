//! Lists the system's Audio Units: `cargo run --example au_list_plugins`.
//!
//! Each line has a unit's three codes, its version, its name and who made it. No plugin is loaded.
//!
//! A program that was started over SSH sees only Apple's own units; one that was started in a
//! desktop session sees the installed ones too.

fn main() {
    #[cfg(target_os = "macos")]
    list();
}

#[cfg(target_os = "macos")]
fn list() {
    use tutti_au::{Component, ComponentFlags};

    for component in Component::all() {
        let name = component.name().unwrap_or_else(|| "(no name)".to_owned());
        let is_v3 = component.flags().contains(ComponentFlags::IS_V3_AUDIO_UNIT);
        let version = if is_v3 { 3 } else { 2 };
        let maker = component.manufacturer_name().unwrap_or_default();
        println!("{}  v{version}  {name}  {maker}", component.id());
    }
}
