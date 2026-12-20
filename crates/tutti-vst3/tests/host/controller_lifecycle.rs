//! The edit controller's own lifecycle: a controller that refuses to initialize, and the single-component
//! probe.

use tutti_vst3::plugin::Plugin;
use tutti_vst3_test_plugin::{GAIN_CLASS, INSTRUMENT_CLASS, fault, kind, role};

use crate::fixture::{Lib, host, marker};

#[test]
fn a_controller_that_refuses_to_initialize_fails_the_create_and_nothing_is_left_initialized() {
    let lib = Lib::new();
    lib.set_fault(fault::CONTROLLER_INITIALIZE_FAILS);
    let module = lib.open();
    let factory = module.factory(marker());
    let result = factory.create_plugin(&crate::fixture::class(GAIN_CLASS), &host(), None);
    let Err(e) = result else {
        panic!("the controller refused to initialize");
    };
    assert_eq!(e.operation(), tutti_vst3::Operation::CreatePlugin);
    let records = lib.records();
    let terminated = |r: u32| {
        records
            .iter()
            .any(|x| x.kind == kind::TERMINATE && x.c & 0xFF == i64::from(r))
    };
    assert!(
        terminated(role::GAIN),
        "the component, which initialized, is terminated"
    );
    assert!(
        !terminated(role::CONTROLLER),
        "the controller never initialized, so it is not terminated"
    );
    let destroyed = records.iter().filter(|r| r.kind == kind::DESTROY).count();
    assert_eq!(destroyed, 2, "both objects are released");
}

#[test]
fn a_plugin_with_a_separate_controller_says_so_and_a_single_component_plugin_does_not() {
    let lib = Lib::new();
    let two: Plugin<_> = crate::fixture::make(&lib, GAIN_CLASS);
    assert!(two.has_separate_controller());
    let lib = Lib::new();
    let one: Plugin<_> = crate::fixture::make(&lib, INSTRUMENT_CLASS);
    assert!(!one.has_separate_controller());
}
