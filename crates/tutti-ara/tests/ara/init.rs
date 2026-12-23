//! The factory, `initializeARA` and the assert cell.

use tutti_ara::{AssertMode, Companion, ErrorKind, Factory, Generation};

use crate::rig::*;

#[test]
fn initialize_and_uninitialize_each_run_once_however_many_hold_the_initialization() {
    let plug = plug();
    let first = plug.initialize();
    let second = first.clone();
    // SAFETY: the plug-in's counters are read under `plug`'s lock.
    assert_eq!(unsafe { ara_test_init_count() }, 1);
    drop(first);
    assert_eq!(unsafe { ara_test_uninit_count() }, 0, "a holder is left");
    drop(second);
    assert_eq!(unsafe { ara_test_uninit_count() }, 1);
    assert_eq!(unsafe { ara_test_init_count() }, 1);
}

#[test]
fn a_second_initialize_of_a_live_factory_shares_the_first() {
    let plug = plug();
    let factory = plug.factory(Companion::Vst3);
    let first = factory
        .initialize(plug.main, Generation::V2_3Final, AssertMode::Count)
        .unwrap();
    let second = factory
        .initialize(plug.main, Generation::V2_3Final, AssertMode::Count)
        .unwrap();
    assert_eq!(unsafe { ara_test_init_count() }, 1);
    drop((first, second));
    assert_eq!(unsafe { ara_test_uninit_count() }, 1);
}

#[test]
fn the_newest_common_generation_at_most_max_is_picked() {
    let plug = plug();
    let factory = plug.factory(Companion::Clap);
    assert_eq!(
        factory.info().generations(),
        [Generation::V2_0Final, Generation::V2_3Final]
    );
    let old = factory
        .initialize(plug.main, Generation::V2_0Final, AssertMode::Off)
        .unwrap();
    assert_eq!(old.generation(), Generation::V2_0Final);
    assert_eq!(
        unsafe { ara_test_seen_generation() },
        Generation::V2_0Final.to_raw()
    );
    // A live initialization at another generation is not shared.
    let error = factory
        .initialize(plug.main, Generation::V2_3Final, AssertMode::Off)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput, "{error}");
    drop(old);
    let new = factory
        .initialize(plug.main, Generation::V2_3Final, AssertMode::Off)
        .unwrap();
    assert_eq!(new.generation(), Generation::V2_3Final);
}

#[test]
fn a_plug_in_that_speaks_no_common_generation_is_incompatible() {
    let plug = plug();
    // SAFETY: the plug-in's configuration is set under `plug`'s lock.
    unsafe {
        ara_test_set_generation_range(
            Generation::V2_3Final.to_raw() + 1,
            Generation::V2_3Final.to_raw() + 2,
        )
    };
    let factory = plug.factory(Companion::Vst3);
    let error = factory
        .initialize(plug.main, Generation::V2_3Final, AssertMode::Count)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Incompatible, "{error}");
    assert_eq!(
        unsafe { ara_test_init_count() },
        0,
        "the plug-in is never initialized"
    );
}

#[test]
fn a_factory_struct_cut_inside_the_mandatory_fields_is_malformed() {
    let _plug = plug();
    let min = tutti_ara_sys::kARAFactoryMinSize;
    unsafe { ara_test_set_factory_struct_size(min - 4) };
    // SAFETY: the plug-in's factory is a static of the C library.
    let result = unsafe { Factory::from_raw(ara_test_factory(), Box::new(()), Companion::Vst3) };
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Malformed);
    // A factory that ends exactly at the minimum size reads, and the later fields read as absent.
    unsafe { ara_test_set_factory_struct_size(min) };
    let factory = unsafe { Factory::from_raw(ara_test_factory(), Box::new(()), Companion::Vst3) };
    assert!(factory.is_ok(), "{factory:?}");
}

#[test]
fn the_configuration_the_plug_in_sees_has_the_size_of_the_fields_the_binding_writes() {
    let plug = plug();
    let _init = plug.initialize();
    // `structSize` (8), `desiredApiGeneration` (4) and the assert cell's address (8) under the header's packing:
    // 1-byte on x86, which is 20 bytes, and 8-byte on ARM, which pads the generation to 8 and is 24.
    let expected = if cfg!(target_arch = "x86_64") { 20 } else { 24 };
    assert_eq!(unsafe { ara_test_seen_config_size() }, expected);
}

#[test]
fn a_last_initialization_dropped_off_its_thread_leaks_and_the_factory_is_not_initialized_again() {
    let plug = plug();
    let init = plug.initialize();
    assert_eq!(unsafe { ara_test_init_count() }, 1);
    std::thread::spawn(move || drop(init)).join().unwrap();
    // The leaked initialization is never uninitialized ...
    assert_eq!(unsafe { ara_test_uninit_count() }, 0);
    // ... so the header's "single call to initializeARAWithConfiguration() and another single call to
    // uninitializeARA()" forbids a second initialize: it is refused and the plug-in is not called.
    let error = plug
        .factory(Companion::Vst3)
        .initialize(plug.main, Generation::V2_3Final, AssertMode::Count)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Busy, "{error}");
    assert_eq!(unsafe { ara_test_init_count() }, 1);
}

#[test]
fn the_assert_cell_holds_the_handler_that_counts_and_is_reset_after_uninitialize() {
    let plug = plug();
    let init = plug.initialize();
    let cell = unsafe { ara_test_seen_assert_cell() };
    assert_ne!(cell, 0, "the plug-in was given the address of the cell");
    assert_ne!(
        unsafe { ara_test_read_assert_cell() },
        0,
        "the cell holds the handler"
    );
    assert_eq!(init.assertions().invalid_argument, 0);
    assert!(!init.failed_assertion());

    unsafe {
        ara_test_raise_assert(
            tutti_ara_sys::kARAAssertInvalidArgument,
            c"first diagnosis".as_ptr(),
        )
    };
    unsafe {
        ara_test_raise_assert(
            tutti_ara_sys::kARAAssertInvalidState,
            c"second diagnosis".as_ptr(),
        )
    };
    unsafe { ara_test_raise_assert(tutti_ara_sys::kARAAssertInvalidArgument, c"third".as_ptr()) };

    let counts = init.assertions();
    assert_eq!(
        (
            counts.invalid_argument,
            counts.invalid_state,
            counts.unspecified
        ),
        (2, 1, 0)
    );
    assert!(init.failed_assertion());
    let first = init.first_assertion().unwrap();
    assert_eq!(first.category, tutti_ara_sys::kARAAssertInvalidArgument);
    assert_eq!(
        first.diagnosis, "first diagnosis",
        "the first diagnosis is kept, not the last"
    );
    // A plug-in that wrote the cell (a release build clears it) leaves the cell as it found it on uninitialize.
    let handler = unsafe { ara_test_read_assert_cell() };
    unsafe { ara_test_write_assert_cell(0) };
    drop(init);
    assert_eq!(
        unsafe { ara_test_read_assert_cell() },
        handler,
        "the cell is reset when the last holder goes"
    );
}

#[test]
fn assert_mode_off_leaves_the_cell_null() {
    let plug = plug();
    let init = plug
        .factory(Companion::Vst3)
        .initialize(plug.main, Generation::V2_3Final, AssertMode::Off)
        .unwrap();
    assert_eq!(unsafe { ara_test_read_assert_cell() }, 0);
    unsafe { ara_test_raise_assert(tutti_ara_sys::kARAAssertInvalidState, c"ignored".as_ptr()) };
    assert_eq!(init.assertions().invalid_state, 0);
    assert!(!init.failed_assertion());
}

#[test]
fn closing_on_the_main_thread_uninitializes_and_a_holder_left_refuses() {
    let plug = plug();
    let init = plug.initialize();
    let other = init.clone();
    let failed = init.close(plug.main).unwrap_err();
    assert_eq!(failed.error().kind(), ErrorKind::Busy);
    let back = failed.into_inner();
    assert_eq!(unsafe { ara_test_uninit_count() }, 0);
    drop(other);
    back.close(plug.main).unwrap();
    assert_eq!(unsafe { ara_test_uninit_count() }, 1);
}

#[test]
fn the_assert_handler_neither_allocates_nor_frees_inside_a_realtime_scope() {
    use std::sync::atomic::Ordering;

    let plug = plug();
    let init = plug.initialize();
    let before = crate::alloc::IN_SCOPE.load(Ordering::Relaxed);
    let scope = tutti_rt_scope::RealtimeScope::enter();
    // The first assert fills the fixed buffer, the later ones only count.
    unsafe {
        ara_test_raise_assert(
            tutti_ara_sys::kARAAssertInvalidState,
            c"from a render thread".as_ptr(),
        );
        ara_test_raise_assert(tutti_ara_sys::kARAAssertInvalidArgument, c"again".as_ptr());
    }
    drop(scope);
    assert_eq!(
        crate::alloc::IN_SCOPE.load(Ordering::Relaxed),
        before,
        "the handler allocated or freed inside the scope"
    );
    assert_eq!(init.assertions().invalid_state, 1);
    assert_eq!(
        init.first_assertion().unwrap().diagnosis,
        "from a render thread"
    );
}

#[test]
fn a_diagnosis_longer_than_the_buffer_is_cut() {
    let plug = plug();
    let init = plug.initialize();
    let long = c(&"x".repeat(1000));
    unsafe { ara_test_raise_assert(tutti_ara_sys::kARAAssertUnspecified, long.as_ptr()) };
    assert_eq!(init.first_assertion().unwrap().diagnosis.len(), 256);
}

#[test]
fn a_factory_without_display_strings_is_read_with_them_empty() {
    use std::ptr::null;

    let _plug = plug();
    // SAFETY: the plug-in's factory is a static of the C library; the copy is read whole.
    let mut table = unsafe { std::ptr::read_unaligned(ara_test_factory()) };
    table.informationURL = null();
    table.version = null();
    table.manufacturerName = null();
    // SAFETY: the copy is a whole `ARAFactory`, and its strings are the plug-in's statics or null.
    let factory =
        unsafe { Factory::from_raw(&raw const table, Box::new(()), Companion::Vst3) }.unwrap();
    assert_eq!(factory.info().information_url(), "");
    assert_eq!(factory.info().version(), "");
    assert_eq!(factory.info().manufacturer_name(), "");
    assert!(!factory.info().plug_in_name().is_empty());
    // The strings the header does require are still required.
    table.plugInName = null();
    let error =
        unsafe { Factory::from_raw(&raw const table, Box::new(()), Companion::Vst3) }.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
}
