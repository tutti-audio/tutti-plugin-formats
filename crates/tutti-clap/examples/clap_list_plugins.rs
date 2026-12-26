//! Lists the plugins in a CLAP library.
//!
//! Run it with `cargo run --example clap_list_plugins -- path/to/plugin.clap`.
//!
//! It opens the library, prints the CLAP version it implements, and prints each descriptor of its plugin
//! factory with the features it declares. A descriptor the binding cannot read (a string that is not UTF-8,
//! a missing id or name, an incompatible version) is printed as the error it is, and the listing goes on.
//! Opening a library runs its code: list only libraries you trust.

use std::error::Error as _;
use std::process::ExitCode;

use tutti_clap::{Entry, Error};

/// An error with the chain of its causes, as `Display` of [`Error`] omits the source.
fn describe(error: &Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(next) = cause {
        text.push_str(&format!(": {next}"));
        cause = next.source();
    }
    text
}

fn main() -> ExitCode {
    let Some(path) = std::env::args_os().nth(1) else {
        eprintln!("usage: list_plugins <path to a .clap file>");
        return ExitCode::from(2);
    };
    let entry = match Entry::open(&path) {
        Ok(entry) => entry,
        Err(error) => {
            eprintln!("{}: {}", path.to_string_lossy(), describe(&error));
            return ExitCode::FAILURE;
        }
    };
    println!("{} (CLAP {})", entry.path().display(), entry.clap_version());
    let Some(factory) = entry.plugin_factory() else {
        println!("the library has no plugin factory");
        return ExitCode::SUCCESS;
    };
    let descriptors = factory.descriptors();
    println!("{} plugin(s)", descriptors.len());
    for (index, descriptor) in descriptors.enumerate() {
        match descriptor {
            Ok(descriptor) => {
                println!("{index}: {descriptor}");
                if !descriptor.features.is_empty() {
                    println!("   features: {}", descriptor.features.join(", "));
                }
                if let Some(description) = &descriptor.description {
                    println!("   {description}");
                }
            }
            Err(error) => println!("{index}: unreadable: {}", describe(&error)),
        }
    }
    let presets = entry.preset_discovery_factory().is_some();
    println!("preset discovery: {}", if presets { "yes" } else { "no" });
    ExitCode::SUCCESS
}
