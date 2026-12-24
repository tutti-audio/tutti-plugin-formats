//! A CLAP plug-in, a VST 3 plug-in and, on macOS, an Audio Unit in one library, all shells around the C99 ARA test plug-in
//! (`tutti-ara-test-plugin`): they give a host the plug-in's `ARAFactory` and bind an instance with the
//! plug-in's `ara_test_bind`, so `tutti-ara`'s glue binds a real plug-in in each format.
//!
//! The library carries its own copy of the C plug-in's globals. A test reaches them in the very image the host
//! loaded by opening the library a second time (one path is one image) and calling the `ara_shell_*` doors of
//! `doors`.

#[cfg(target_os = "macos")]
mod au_shell;
mod clap_shell;
mod doors;
mod vst3_shell;
