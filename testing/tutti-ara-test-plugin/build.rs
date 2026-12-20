//! Compiles the C99 test plug-in with the platform's C compiler, against the ARA headers and the platform
//! header stand-ins that `tutti-ara-sys` ships (`DEP_ARA_INCLUDE`, `DEP_ARA_STUBS`).
//!
//! For a target other than the host it compiles nothing (the plug-in only runs where it is built), so that a
//! cross lint of the workspace needs no cross C compiler.

use std::path::PathBuf;

fn dir(var: &str) -> PathBuf {
    let path = PathBuf::from(
        std::env::var_os(var)
            .unwrap_or_else(|| panic!("{var} is not set: the crate depends on tutti-ara-sys")),
    );
    assert!(
        path.is_dir(),
        "{var} names {}, which is not a directory",
        path.display()
    );
    path
}

fn main() {
    // A build for another target is a lint or a check: the plug-in can only run where it is built, and a cross
    // C compiler is not assumed. Nothing is compiled or linked then, and the tests do not run.
    if std::env::var_os("TARGET") != std::env::var_os("HOST") {
        println!("cargo:rerun-if-changed=build.rs");
        return;
    }

    let sdk = dir("DEP_ARA_INCLUDE");
    let stubs = dir("DEP_ARA_STUBS");
    assert!(
        sdk.join("ARAInterface.h").exists(),
        "the ARA headers are not at {}",
        sdk.display()
    );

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
