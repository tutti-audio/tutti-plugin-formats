//! `Entry`: `init` once per library, `deinit` when the last holder is gone, and every way an open fails.

use tutti_clap::{Entry, ErrorKind};
use tutti_clap_test_plugin::kind;

use crate::fixture::{INSTRUMENT, Lib, make};

#[test]
fn open_runs_init_once_for_every_clone_and_deinit_after_the_last() {
    let lib = Lib::plain();
    let first = lib.entry();
    let second = Entry::open(&lib.path).unwrap();
    let third = first.clone();
    assert_eq!(lib.counts(), (1, 0), "init ran once for three holders");
    drop(first);
    drop(second);
    assert_eq!(lib.counts(), (1, 0), "a holder remains");
    drop(third);
    assert_eq!(lib.counts(), (1, 1), "deinit ran with the last holder");
    let reopened = lib.entry();
    assert_eq!(lib.counts(), (2, 1), "a reopen is a new init");
    drop(reopened);
    assert_eq!(lib.counts(), (2, 2));
}

#[test]
fn a_plugin_keeps_the_entry_initialized_until_it_is_destroyed() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let plugin = make(&entry, INSTRUMENT);
    drop(entry);
    assert_eq!(lib.counts(), (1, 0), "the plugin still holds the library");
    drop(plugin);
    assert_eq!(lib.counts(), (1, 1));
    let kinds: Vec<u32> = lib.records().iter().map(|r| r.kind).collect();
    let destroy = kinds.iter().position(|k| *k == kind::DESTROY).unwrap();
    let deinit = kinds.iter().position(|k| *k == kind::ENTRY_DEINIT).unwrap();
    assert!(destroy < deinit, "destroy comes before deinit: {kinds:?}");
}

#[test]
fn an_init_that_returns_false_is_refused_and_nothing_else_is_called() {
    let lib = Lib::named("refuse-init");
    let error = Entry::open(&lib.path).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    let kinds: Vec<u32> = lib.records().iter().map(|r| r.kind).collect();
    assert_eq!(kinds, [kind::ENTRY_INIT], "only init ran");
    assert_eq!(
        lib.counts().1,
        0,
        "deinit is not called after a refused init"
    );
}

#[test]
fn an_incompatible_clap_version_is_refused_before_init() {
    // CLAP_VERSION 1.2.10 as three little-endian u32s; major 0 is not compatible (version.h).
    let pattern = [1u8, 0, 0, 0, 2, 0, 0, 0, 10, 0, 0, 0];
    let (_lib, path) = Lib::patched("old", |bytes| {
        let mut patched = 0;
        for at in 0..bytes.len().saturating_sub(pattern.len()) {
            if bytes[at..at + pattern.len()] == pattern {
                bytes[at] = 0;
                patched += 1;
            }
        }
        assert!(
            patched > 0,
            "the version bytes were not found in the library"
        );
    });
    let error = Entry::open(&path).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Incompatible);
    assert_eq!(
        error.clap_version(),
        Some(tutti_clap::Version {
            major: 0,
            minor: 2,
            revision: 10
        })
    );
}

#[test]
fn a_missing_library_is_an_io_error() {
    let error = Entry::open("/no/such/dir/missing.clap").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    assert_eq!(
        error.to_string(),
        "open the library: the library path cannot be resolved (/no/such/dir/missing.clap)"
    );
}

#[test]
fn a_file_that_is_not_a_library_is_an_io_error() {
    let lib = Lib::plain();
    let text = lib.path.with_file_name("not-a-library.so");
    std::fs::write(&text, b"not an ELF, Mach-O or PE file").unwrap();
    let error = Entry::open(&text).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    assert!(
        error
            .to_string()
            .ends_with(&format!("({})", text.display())),
        "{error}"
    );
}

#[test]
fn the_entry_reports_the_clap_version_it_was_built_for() {
    let lib = Lib::plain();
    let entry = lib.entry();
    assert!(entry.clap_version().is_compatible());
    assert_eq!(entry.clap_version(), tutti_clap::Version::CURRENT);
}

#[test]
fn the_plugin_factory_is_offered_and_an_unknown_factory_is_not() {
    let lib = Lib::plain();
    let entry = lib.entry();
    assert!(entry.plugin_factory().is_some());
    assert!(entry.raw_factory(c"clap.no-such-factory/1").is_none());
    assert!(entry.raw_factory(c"clap.plugin-factory").is_some());
}

#[test]
fn the_entry_knows_the_canonical_path_it_was_opened_from() {
    let lib = Lib::plain();
    let entry = lib.entry();
    assert_eq!(entry.path(), std::fs::canonicalize(&lib.path).unwrap());
    assert_eq!(
        tutti_clap::Version::new(1, 2, 10),
        tutti_clap::Version::CURRENT
    );
}

#[test]
fn an_open_racing_the_drop_of_the_last_holder_shares_the_entry_or_reopens_it_never_deinitializes_it_under_the_opener()
 {
    // Each round: one thread holds the only entry and drops it while another opens the path.
    const ROUNDS: usize = 200;
    let lib = Lib::plain();
    for round in 0..ROUNDS {
        let (inits, deinits) = lib.counts();
        assert_eq!(
            inits, deinits,
            "round {round}: nothing is held between rounds"
        );
        let holder = lib.entry();
        let barrier = std::sync::Barrier::new(2);
        let held_by_opener = std::thread::scope(|scope| {
            let dropper = scope.spawn(|| {
                barrier.wait();
                drop(holder);
            });
            let opener = scope.spawn(|| {
                barrier.wait();
                let entry = Entry::open(&lib.path).unwrap();
                // While the opener holds an entry, the library is initialized and not deinitialized.
                let (i, d) = lib.counts();
                assert_eq!(i - d, 1, "round {round}: init without a matching deinit");
                assert!(entry.plugin_factory().is_some(), "the factory is usable");
                entry
            });
            dropper.join().unwrap();
            opener.join().unwrap()
        });
        let (inits, deinits) = lib.counts();
        assert_eq!(
            inits - deinits,
            1,
            "round {round}: the opener's entry stays initialized after the other's drop"
        );
        drop(held_by_opener);
        let (inits, deinits) = lib.counts();
        assert_eq!(
            inits, deinits,
            "round {round}: deinit exactly once per init"
        );
    }
}

#[test]
fn init_receives_the_absolute_path_as_given_never_a_verbatim_one() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let given = lib.init_path();
    let given = std::str::from_utf8(&given).unwrap();
    assert_eq!(
        std::path::Path::new(given),
        std::path::absolute(&lib.path).unwrap()
    );
    assert!(!given.starts_with(r"\\?\"), "a verbatim path: {given}");
    #[cfg(windows)]
    assert!(given.as_bytes()[1] == b':', "a drive path: {given}");
    #[cfg(not(windows))]
    assert!(given.starts_with('/'), "an absolute path: {given}");
    drop(entry);
}

#[cfg(unix)]
#[test]
fn init_receives_a_symlinked_path_as_given_and_the_entry_is_keyed_by_the_target() {
    // A directory symlink on Windows needs privileges, so this runs on unix only.
    let lib = Lib::plain();
    let dir = lib.path.parent().unwrap();
    let link_dir = dir.join("link");
    std::os::unix::fs::symlink(dir, &link_dir).unwrap();
    let through = link_dir.join(lib.path.file_name().unwrap());
    let entry = Entry::open(&through).unwrap();
    assert_eq!(lib.init_path(), through.to_str().unwrap().as_bytes());
    assert_eq!(entry.path(), std::fs::canonicalize(&lib.path).unwrap());
}
