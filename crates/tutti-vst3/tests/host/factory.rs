//! The module, its factory, the classes it lists, the plugins it creates and the compatibility class.

use std::io::{Cursor, Write};

use tutti_vst3::{
    Cardinality, Category, ClassFlags, ErrorKind, FactoryFlags, InfoSource, Module,
    PluginCompatibility, bundle_architecture, module_binary, module_info_path,
};
use tutti_vst3_test_plugin::factory::COMPAT_JSON;
use tutti_vst3_test_plugin::{
    COMPAT_CLASS, GAIN_CLASS, GAIN_CONTROLLER_CLASS, INSTRUMENT_CLASS, UNKNOWN_CLASS, fault, kind,
};

use crate::fixture::{BUNDLE, Lib, binary_in, call_of, class, host, marker};

#[test]
fn the_factory_says_who_made_it() {
    let lib = Lib::new();
    let module = lib.open();
    let info = module.factory(marker()).info().unwrap();
    assert_eq!(info.vendor, "Tutti Test Vendor");
    assert_eq!(info.url, "https://example.invalid/tutti-test");
    assert_eq!(info.email, "test@example.invalid");
    assert_eq!(info.flags, FactoryFlags::UNICODE);
}

#[test]
fn the_classes_are_listed_in_the_factorys_order_with_everything_it_says_of_each() {
    let lib = Lib::new();
    let module = lib.open();
    let factory = module.factory(marker());
    let classes = factory.class_infos().unwrap();
    assert_eq!(classes.len(), 4);
    let mut resumed = classes.clone();
    resumed.next();
    assert_eq!(resumed.len(), 3, "a clone keeps its own position");
    assert_eq!(classes.len(), 4);
    let classes: Vec<_> = classes.map(Result::unwrap).collect();
    let ids = [
        GAIN_CLASS,
        GAIN_CONTROLLER_CLASS,
        INSTRUMENT_CLASS,
        COMPAT_CLASS,
    ];
    for (info, id) in classes.iter().zip(ids) {
        assert_eq!(info.id, class(id));
        assert_eq!(info.id.to_bytes(), id);
        assert_eq!(
            info.id.to_bytes(),
            lib.class_tuid(ids.iter().position(|&i| i == id).unwrap() as u32)
        );
        assert_eq!(
            info.source,
            InfoSource::ClassInfoUnicode,
            "the test plugin has IPluginFactory3 only"
        );
        assert_eq!(
            info.vendor, "Tutti Test Vendor",
            "a class without a vendor takes the factory's"
        );
        assert_eq!(info.cardinality, Cardinality::Unlimited);
    }
    let names: Vec<_> = classes.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Tutti Test Gain",
            "Tutti Test Gain Controller",
            "Tutti Test Instrument",
            "Tutti Test Compatibility"
        ]
    );
    let categories: Vec<_> = classes.iter().map(|c| c.category.clone()).collect();
    assert_eq!(
        categories,
        [
            Category::AudioEffect,
            Category::ComponentController,
            Category::AudioEffect,
            Category::PluginCompatibility
        ]
    );
    assert_eq!(classes[0].sub_categories_text(), "Fx");
    assert_eq!(classes[2].sub_categories_text(), "Instrument|Synth");
    assert_eq!(
        classes[2].sub_categories().collect::<Vec<_>>(),
        ["Instrument", "Synth"]
    );
    assert_eq!(classes[1].sub_categories().count(), 0);
    assert_eq!(classes[0].version, "1.0.0");
    assert_eq!(classes[0].sdk_version, "VST 3.8.0");
    assert!(classes[0].class_flags.contains(ClassFlags::empty()));
}

#[test]
fn a_class_is_found_by_its_id_and_an_unknown_one_is_none() {
    let lib = Lib::new();
    let module = lib.open();
    let factory = module.factory(marker());
    let found = factory.class_info(&class(INSTRUMENT_CLASS)).unwrap();
    assert_eq!(found.name, "Tutti Test Instrument");
    assert_eq!(
        factory
            .class_info(&class(UNKNOWN_CLASS))
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn creating_an_unknown_class_is_not_found_and_leaves_nothing_behind() {
    let lib = Lib::new();
    let module = lib.open();
    let error = module
        .factory(marker())
        .create_plugin(&host(), &class(UNKNOWN_CLASS))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert_eq!(call_of(&error), "create the plugin");
    assert_eq!(lib.counts().instances_alive, 0);
}

#[test]
fn a_class_that_is_not_a_component_cannot_become_a_plugin() {
    let lib = Lib::new();
    let module = lib.open();
    for id in [GAIN_CONTROLLER_CLASS, COMPAT_CLASS] {
        let error = module
            .factory(marker())
            .create_plugin(&host(), &class(id))
            .unwrap_err();
        assert_eq!(call_of(&error), "create the plugin");
        assert!(
            matches!(
                error.kind(),
                ErrorKind::Unsupported | ErrorKind::NotFound | ErrorKind::Malformed
            ),
            "{:?}",
            error.kind()
        );
        assert_eq!(lib.counts().instances_alive, 0, "nothing is kept");
    }
}

#[test]
fn every_factory_of_a_module_gets_the_host_context_once_and_answers_the_same_classes() {
    let lib = Lib::new();
    let module = lib.open();
    let _ = lib.records();
    let first = module.factory(marker()).class_infos().unwrap().len();
    let second = module.factory(marker()).class_infos().unwrap().len();
    assert_eq!((first, second), (4, 4));
    let contexts = lib.of_kind(kind::SET_HOST_CONTEXT);
    assert_eq!(
        contexts.len(),
        1,
        "the module's factory was given its host context once, by the first Factory"
    );
    assert_eq!(contexts[0].a, 1, "the context was not null");
}

#[test]
fn the_same_path_opened_twice_shares_one_library_and_runs_the_hooks_once() {
    let lib = Lib::new();
    let first = lib.open();
    let second = lib.open();
    assert_eq!(first.path(), second.path());
    let counts = lib.counts();
    assert_eq!((counts.module_entry, counts.module_exit), (1, 0));
    assert_eq!(counts.factory_created, 1, "one GetPluginFactory");
    drop(first);
    assert_eq!(lib.counts().module_exit, 0, "a holder is left");
    drop(second);
    // The exit runs here or at the next main-thread call: opening is that call.
    let third = lib.open();
    let counts = lib.counts();
    assert_eq!(
        (counts.module_entry, counts.module_exit),
        (2, 1),
        "a fresh load after the last holder left"
    );
    drop(third);
}

#[test]
fn a_path_is_a_bundle_or_the_library_itself() {
    let lib = Lib::new();
    let by_bundle = lib.open();
    let by_binary = Module::open(marker(), &lib.binary).unwrap();
    let binary = std::fs::canonicalize(&lib.binary).unwrap();
    assert_eq!(by_bundle.path(), binary, "a bundle is keyed by its binary");
    assert_eq!(by_binary.path(), binary);
    for module in [&by_bundle, &by_binary] {
        assert_eq!(module.factory(marker()).class_infos().unwrap().len(), 4);
    }
    let counts = lib.counts();
    assert_eq!(
        (counts.module_entry, counts.factory_created),
        (1, 1),
        "the bundle's path and its binary's path are one load: the entry hook ran once"
    );
}

// A directory symlink on Windows needs privileges, so this runs on unix only. On macOS the library's name
// comes from `Info.plist`, so the test passes there with or without the fix.
#[cfg(unix)]
#[test]
fn a_bundle_that_is_a_symlink_to_a_versioned_bundle_names_its_library_by_its_own_name() {
    let lib = Lib::new();
    // `TuttiTest.vst3 -> TuttiTest-1.2.vst3`, whose binary is still `TuttiTest`'s.
    let versioned = lib.dir.join(format!("{BUNDLE}-1.2.vst3"));
    std::fs::rename(&lib.bundle, &versioned).unwrap();
    std::os::unix::fs::symlink(&versioned, &lib.bundle).unwrap();
    let module = lib.open();
    assert_eq!(
        module.path(),
        std::fs::canonicalize(binary_in(&versioned, BUNDLE)).unwrap()
    );
    assert_eq!(module.factory(marker()).class_infos().unwrap().len(), 4);
}

#[test]
fn the_exit_hook_runs_when_the_last_holder_drops_on_the_hosts_main_thread() {
    // The host's main thread is the one its marker names, not the OS's main thread.
    let lib = Lib::new();
    let module = lib.open();
    let second = module.clone();
    drop(module);
    assert_eq!(lib.counts().module_exit, 0, "a holder is left");
    drop(second);
    assert_eq!(
        lib.counts().module_exit,
        1,
        "the last drop on the marker's thread runs the exit hook at once"
    );
}

#[test]
fn the_bundle_layout_is_the_one_of_this_os() {
    let lib = Lib::new();
    assert_eq!(
        module_binary(&lib.bundle).unwrap(),
        binary_in(&lib.bundle, BUNDLE)
    );
    assert_eq!(lib.binary, binary_in(&lib.bundle, BUNDLE));
    assert!(lib.binary.is_file());
    assert_eq!(
        module_info_path(&lib.bundle),
        lib.bundle
            .join("Contents")
            .join("Resources")
            .join("moduleinfo.json")
    );
    // A macOS bundle has no architecture directory; the others name one.
    assert_eq!(
        bundle_architecture().is_none(),
        cfg!(target_os = "macos"),
        "{:?}",
        bundle_architecture()
    );
    let error = module_binary(std::path::Path::new("/")).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
}

#[test]
fn the_compatibility_class_writes_its_json() {
    let lib = Lib::new();
    let module = lib.open();
    let factory = module.factory(marker());
    let mut compat = PluginCompatibility::new(marker(), &factory, &class(COMPAT_CLASS)).unwrap();
    let mut out = Cursor::new(Vec::new());
    compat.json(&mut out).unwrap();
    assert_eq!(String::from_utf8(out.into_inner()).unwrap(), COMPAT_JSON);
    // A second call writes it again, from the start of a fresh sink.
    let mut again = Cursor::new(Vec::new());
    compat.json(&mut again).unwrap();
    assert_eq!(again.into_inner(), COMPAT_JSON.as_bytes());
}

/// The class of the module that replaces others, and the one it replaces.
#[cfg(feature = "moduleinfo")]
fn replaced(lib: &Lib) -> Result<Vec<(String, Vec<String>)>, tutti_vst3::Error> {
    let entries = lib.open().compatibility(marker())?;
    let text = |id: &tutti_vst3::ClassId| id.to_string();
    Ok(entries
        .iter()
        .map(|entry| {
            (
                text(&entry.new_id),
                entry.old_ids.iter().map(text).collect(),
            )
        })
        .collect())
}

#[cfg(feature = "moduleinfo")]
#[test]
fn a_modules_compatibility_is_its_files_or_else_its_classs() {
    let lib = Lib::new();
    // `COMPAT_JSON`.
    let of_the_class = (
        class(GAIN_CLASS).to_string(),
        vec!["00000000000000000000000000000001".to_owned()],
    );
    assert_eq!(replaced(&lib).unwrap(), [of_the_class]);

    let file = module_info_path(&lib.bundle);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let info = |compatibility: &str| {
        format!(
            r#"{{
                "Name": "",
                "Version": "1",
                "Factory Info": {{ "Vendor": "", "URL": "", "E-Mail": "", "Flags": {{}} }},
                "Classes": [],
                {compatibility}
            }}"#
        )
    };
    let entry = r#""Compatibility": [{
        "New": "B9F9ADE1CD9C4B6DA57E61E3123535FD",
        "Old": ["AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"],
    }]"#;
    std::fs::write(&file, info(entry)).unwrap();
    assert_eq!(
        replaced(&lib).unwrap(),
        [(
            "B9F9ADE1CD9C4B6DA57E61E3123535FD".to_owned(),
            vec!["A".repeat(32), "B".repeat(32)]
        )]
    );

    // The class is ignored where there is a file, whatever is in it.
    std::fs::write(&file, info("")).unwrap();
    assert_eq!(replaced(&lib).unwrap(), []);
    for broken in [&b"{"[..], b"\"\xE9\""] {
        std::fs::write(&file, broken).unwrap();
        let error = replaced(&lib).unwrap_err();
        assert_eq!(
            (call_of(&error), error.kind()),
            ("read the module info", ErrorKind::Malformed)
        );
    }
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let error = replaced(&lib).unwrap_err();
    assert_eq!(
        (call_of(&error), error.kind()),
        ("read the module info", ErrorKind::Io)
    );
}

#[cfg(feature = "moduleinfo")]
#[test]
fn a_module_without_a_file_or_a_class_replaces_nothing_and_a_broken_class_is_an_error() {
    let lib = Lib::new();
    // The compatibility class is the last of the four.
    lib.set_class_count(3);
    assert_eq!(replaced(&lib).unwrap(), []);
    lib.set_class_count(0);
    lib.break_compat_json();
    let error = replaced(&lib).unwrap_err();
    assert_eq!(
        (call_of(&error), error.kind()),
        ("read the compatibility information", ErrorKind::Malformed)
    );
}

/// The bundle is the one that was opened, also when its binary is a link to a file elsewhere.
#[cfg(unix)]
#[test]
fn a_modules_bundle_is_the_one_it_was_opened_as() {
    let lib = Lib::new();
    let bundle = lib.dir.join("Linked.vst3");
    let binary = binary_in(&bundle, "Linked");
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&lib.binary, &binary).unwrap();
    let module = Module::open(marker(), &binary).unwrap();
    assert_eq!(module.bundle(), Some(&*bundle));
    drop(module);
    let module = lib.open();
    assert_eq!(module.bundle(), Some(&*lib.bundle));
    drop(module);
    let file = lib.dir.join("Single.vst3");
    std::fs::copy(&lib.binary, &file).unwrap();
    let module = Module::open(marker(), &file).unwrap();
    assert_eq!(module.bundle(), None);
}

#[test]
fn the_compatibility_class_is_found_by_its_category_among_the_class_infos() {
    let lib = Lib::new();
    let module = lib.open();
    let factory = module.factory(marker());
    let found: Vec<_> = factory
        .class_infos()
        .unwrap()
        .filter_map(Result::ok)
        .filter(|c| c.category == Category::PluginCompatibility)
        .collect();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, class(COMPAT_CLASS));
    let mut compat = PluginCompatibility::new(marker(), &factory, &found[0].id).unwrap();
    let mut out = Cursor::new(Vec::new());
    compat.json(&mut out).unwrap();
    assert_eq!(String::from_utf8(out.into_inner()).unwrap(), COMPAT_JSON);
}

#[test]
fn the_compatibility_class_is_not_a_plugin_class_and_a_plugin_class_is_not_compatibility() {
    let lib = Lib::new();
    let module = lib.open();
    let factory = module.factory(marker());
    let error = PluginCompatibility::new(marker(), &factory, &class(GAIN_CLASS)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported);
    assert_eq!(call_of(&error), "read the compatibility information");
    let error = PluginCompatibility::new(marker(), &factory, &class(UNKNOWN_CLASS)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert_eq!(call_of(&error), "read the compatibility information");
    assert_eq!(
        lib.counts().instances_alive,
        0,
        "the gain object was released"
    );
}

struct Failing;

impl Write for Failing {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("the disk is full"))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Panicking;

impl Write for Panicking {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        panic!("the sink panicked")
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_sink_that_fails_or_panics_is_named_and_the_error_keeps_its_cause() {
    let lib = Lib::new();
    let module = lib.open();
    let factory = module.factory(marker());
    let mut compat = PluginCompatibility::new(marker(), &factory, &class(COMPAT_CLASS)).unwrap();
    let error = compat.json(&mut Failing).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    assert_eq!(call_of(&error), "read the compatibility information");
    let source = std::error::Error::source(&error).expect("the io error is the source");
    assert!(source.to_string().contains("the disk is full"), "{source}");
    let error = compat.json(&mut Panicking).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Panicked);
    let source = std::error::Error::source(&error).expect("the panic message is the source");
    assert!(source.to_string().contains("the sink panicked"), "{source}");
    // The object is still usable.
    let mut out = Cursor::new(Vec::new());
    compat.json(&mut out).unwrap();
    assert_eq!(out.into_inner(), COMPAT_JSON.as_bytes());
    let _ = Write::flush(&mut Failing);
}

#[test]
fn a_class_the_unicode_tier_cannot_describe_falls_through_to_the_older_tiers_per_index() {
    for (faults, tier) in [
        (fault::INFO3_FAILS_AT_1, InfoSource::ClassInfo2),
        (
            fault::INFO3_FAILS_AT_1 | fault::INFO2_FAILS_AT_1,
            InfoSource::ClassInfo,
        ),
    ] {
        let lib = Lib::new();
        lib.set_fault(faults);
        let module = lib.open();
        let infos: Vec<_> = module
            .factory(marker())
            .class_infos()
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(infos.len(), 4);
        let tiers: Vec<_> = infos.iter().map(|i| i.source).collect();
        assert_eq!(
            tiers,
            [
                InfoSource::ClassInfoUnicode,
                tier,
                InfoSource::ClassInfoUnicode,
                InfoSource::ClassInfoUnicode
            ]
        );
        assert_eq!(infos[1].id, class(GAIN_CONTROLLER_CLASS));
        assert_eq!(
            infos[1].vendor, "Tutti Test Vendor",
            "a class of an older tier takes the factory's vendor"
        );
    }
}

#[test]
fn a_module_opened_while_its_last_clone_drops_off_the_main_thread_is_never_entered_twice_in_a_row()
{
    use std::sync::{Arc, Barrier};
    let lib = Lib::new();
    let mut rounds = 0;
    for _ in 0..200 {
        let first = lib.open();
        let barrier = Arc::new(Barrier::new(2));
        let dropper = {
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                drop(first);
            })
        };
        barrier.wait();
        let second = lib.open();
        dropper.join().unwrap();
        // The next main-thread call finishes what the other thread parked.
        let _ = second.factory(marker());
        let hooks: Vec<u32> = lib
            .records()
            .iter()
            .map(|r| r.kind)
            .filter(|&k| k == kind::MODULE_ENTRY || k == kind::MODULE_EXIT)
            .collect();
        // Entry, then (the first image's exit and a second entry) or nothing: never two entries in a row, and
        // the second module's image is never the one torn down.
        assert!(
            hooks == [kind::MODULE_ENTRY]
                || hooks == [kind::MODULE_ENTRY, kind::MODULE_EXIT, kind::MODULE_ENTRY],
            "iteration {rounds}: {hooks:?}"
        );
        rounds += 1;
        drop(second);
        let _ = lib.records();
    }
    assert_eq!(rounds, 200);
}

#[cfg(unix)]
#[test]
fn two_hard_links_of_one_library_are_one_module_with_one_entry_hook() {
    let lib = Lib::new();
    let alias = lib.binary.with_file_name("alias-of-the-test-plugin.bin");
    std::fs::hard_link(&lib.binary, &alias).unwrap();
    let first = lib.open();
    let second = Module::open(marker(), &alias).unwrap();
    assert_eq!(lib.counts().module_entry, 1, "one image, one entry hook");
    drop(first);
    assert_eq!(lib.counts().module_exit, 0, "the second holder is left");
    drop(second);
    assert_eq!(lib.counts().module_exit, 1);
}

#[test]
fn a_plugin_thread_that_writes_into_the_compatibility_stream_is_refused_and_the_call_fails() {
    let lib = Lib::new();
    lib.set_fault(fault::COMPAT_FROM_THREAD);
    let module = lib.open();
    let factory = module.factory(marker());
    let mut compat = PluginCompatibility::new(marker(), &factory, &class(COMPAT_CLASS)).unwrap();
    let mut out = Cursor::new(Vec::new());
    let error = compat.json(&mut out).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert_eq!(call_of(&error), "read the compatibility information");
    assert!(
        out.into_inner().is_empty(),
        "the app's writer was never called"
    );
    let writes = lib.of_kind(kind::COMPAT_THREAD_WRITE);
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0].a,
        i64::from(tutti_vst3_sys::Steinberg::kResultFalse),
        "the plugin's thread was refused"
    );
}

#[test]
fn the_host_context_of_the_factory_answers_the_host_application_and_no_other_interface() {
    let lib = Lib::new();
    let module = lib.open();
    let _ = lib.records();
    let _ = module.factory(marker());
    // The plugin asked the factory's context (origin 0) for `IHostApplication` (1), `IPlugInterfaceSupport`
    // (2), `IDataExchangeHandler` (3), `IRunLoop` (4) and `IWaylandHost` (5).
    let answers: Vec<_> = lib
        .of_kind(kind::HOST_QUERY)
        .into_iter()
        .filter(|r| r.a == 0)
        .map(|r| (r.b, r.c as i32, r.x == 1.0, r.y == 1.0))
        .collect();
    let ok = tutti_vst3_sys::Steinberg::kResultOk;
    assert_eq!(answers.len(), 5);
    for (index, result, non_null, left_null) in answers {
        if index == 1 {
            assert!(result == ok && non_null, "IHostApplication answers");
        } else {
            assert!(
                result != ok && !non_null && left_null,
                "interface {index} is refused and *obj is left null"
            );
        }
    }
}

/// A collection reserves by an exact iterator's length, and the count is the factory's word.
#[test]
fn a_class_count_above_what_a_host_lists_is_one_error_and_no_walk() {
    let lib = Lib::new();
    let module = lib.open();
    let factory = module.factory(marker());
    for count in [(1 << 20) + 1, i32::MAX] {
        lib.set_class_count(count);
        let classes = factory.class_infos().unwrap();
        assert_eq!(classes.len(), 1, "{count}");
        let items: Vec<_> = classes.collect();
        assert_eq!(items[0].as_ref().unwrap_err().kind(), ErrorKind::Malformed);
    }
}
