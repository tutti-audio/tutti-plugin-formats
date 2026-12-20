//! Compiles the C99 test plug-in with the platform's C compiler, against the ARA headers as vendored
//! by `tutti-ara-sys` (`vendor/ARA_API`, read in place) and that repository's stand-ins for the
//! platform headers the SDK names (`generator/stubs`). The checkout is found through `cargo metadata`.
//!
//! For a target other than the host it compiles nothing (the plug-in only runs where it is built), so that a
//! cross lint of the workspace needs no cross C compiler.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The directory of `tutti-ara-sys`'s manifest, as cargo resolved it for this workspace.
fn sys_manifest_dir(manifest: &Path) -> PathBuf {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--offline"])
        .current_dir(manifest)
        .output()
        .expect("could not run `cargo metadata`");
    assert!(
        output.status.success(),
        "`cargo metadata --offline` failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).expect("`cargo metadata` printed non-UTF-8");
    // The packages' `"name":"tutti-ara-sys"` is followed, in the same object, by its `manifest_path`.
    let mut search = text.as_str();
    while let Some(at) = search.find("\"name\":\"tutti-ara-sys\"") {
        search = &search[at + 1..];
        if let Some(key) = search.find("\"manifest_path\":\"") {
            let rest = &search[key + "\"manifest_path\":\"".len()..];
            let path = &rest[..rest.find('"').expect("unterminated manifest_path")];
            let path = path.replace("\\\\", "\\").replace("\\/", "/");
            let manifest_path = PathBuf::from(path);
            if manifest_path.ends_with("tutti-ara-sys/Cargo.toml") {
                return manifest_path.parent().unwrap().to_path_buf();
            }
        }
    }
    panic!("`cargo metadata` lists no package `tutti-ara-sys`");
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let sys = sys_manifest_dir(&manifest);
    let root = sys.join("../..");
    let sdk = root.join("vendor/ARA_API");
    let stubs = root.join("generator/stubs");
    assert!(
        sdk.join("ARAInterface.h").exists(),
        "the ARA headers are not at {} (the checkout of tutti-ara-sys at {} lacks its vendor/ARA_API)",
        sdk.display(),
        sys.display()
    );
    assert!(
        stubs.exists(),
        "the header stand-ins are not at {} (the checkout of tutti-ara-sys lacks generator/stubs)",
        stubs.display()
    );

    // A build for another target is a lint or a check: the plug-in can only run where it is built, and a cross
    // C compiler is not assumed. Nothing is compiled or linked then, and the tests do not run.
    if std::env::var_os("TARGET") != std::env::var_os("HOST") {
        println!("cargo:rerun-if-changed=build.rs");
        return;
    }

    let mut build = cc::Build::new();
    build
        .include(&sdk)
        .include(&stubs)
        .file("c/ara_test_plugin.c")
        .warnings(false);
    // MSVC's C compiler takes the language level of its own default; every other compiler is asked
    // for the C99 the headers are written in.
    if !build.get_compiler().is_like_msvc() {
        build.std("c99");
    }
    build.compile("ara_test_plugin_c");

    println!("cargo:rerun-if-changed=c/ara_test_plugin.c");
    println!("cargo:rerun-if-changed=build.rs");
}
