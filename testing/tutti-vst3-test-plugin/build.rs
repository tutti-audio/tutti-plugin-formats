//! Gives the crate an `OUT_DIR`, which `library_path` walks up to the profile directory.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}
