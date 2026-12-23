//! The edit controller's own lifecycle: a controller that refuses to initialize, and the single-component
//! probe.

use tutti_vst3_test_plugin::{GAIN_CLASS, fault, kind, role};

use crate::fixture::{Lib, call_of, host, marker};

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
    assert_eq!(call_of(&e), "create the plugin");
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
