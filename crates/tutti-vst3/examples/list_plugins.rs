//! Lists the classes of a VST 3 module: `cargo run --example list_plugins -- path/to/Plugin.vst3`.
//!
//! It opens the module and prints each class its factory describes, with the sub-categories it declares. A
//! class the binding cannot read (a string that is not UTF-8, a factory that declines) is printed as the error
//! it is, and the listing goes on. Opening a module runs its code: list only modules you trust.

use std::error::Error as _;
use std::process::ExitCode;

use tutti_vst3::Error;
use tutti_vst3::module::Module;
use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;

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
        eprintln!("usage: list_plugins <path to a .vst3 bundle or library>");
        return ExitCode::from(2);
    };
    let Some(main) = MainThreadMarker::new() else {
        eprintln!("list_plugins must run on the process's main thread");
        return ExitCode::FAILURE;
    };
    let module = match Module::open(main, &path) {
        Ok(module) => module,
        Err(error) => {
            eprintln!("{}: {}", path.to_string_lossy(), describe(&error));
            return ExitCode::FAILURE;
        }
    };
    let factory = module.factory(main);
    match factory.info() {
        Ok(info) => println!("{} <{}> {}", info.vendor, info.email, info.url),
        Err(error) => println!("the factory's own information: {}", describe(&error)),
    }
    let classes = match factory.class_infos() {
        Ok(classes) => classes,
        Err(error) => {
            eprintln!("{}", describe(&error));
            return ExitCode::FAILURE;
        }
    };
    println!("{} class(es)", classes.len());
    for (index, class) in classes.enumerate() {
        match class {
            Ok(class) => {
                println!(
                    "{index}: {} [{:?}] {} ({})",
                    class.name, class.category, class.id, class.vendor
                );
                let subs: Vec<&str> = class.sub_categories().collect();
                if !subs.is_empty() {
                    println!("   sub-categories: {}", subs.join(", "));
                }
            }
            Err(error) => println!("{index}: unreadable: {}", describe(&error)),
        }
    }
    ExitCode::SUCCESS
}
