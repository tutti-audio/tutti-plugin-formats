//! What the compiler checks of a plugin's state and of the threads. Each program under `tests/ui` fails to compile with
//! E0599, pinned by its `.stderr`: a bus count or an activation that an active plugin does not have.
#![cfg(target_os = "macos")]

use tutti_au::{
    Active, Buses, Host, Inactive, Instantiation, Parameter, Plugin, Processor, View, ViewRequest,
};

#[test]
fn an_active_plugin_has_no_calls_of_an_inactive_one() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/*.rs");
}

/// Compiles only for a type that is not `Send`: with both impls the answer is ambiguous.
trait NotSend<Proof> {
    const CHECKED: () = ();
}
impl<T: ?Sized> NotSend<()> for T {}
impl<T: ?Sized + Send> NotSend<u8> for T {}

const _: () = {
    let () = <Host as NotSend<_>>::CHECKED;
    let () = <Instantiation as NotSend<_>>::CHECKED;
    let () = <Plugin<Inactive> as NotSend<_>>::CHECKED;
    let () = <Plugin<Active> as NotSend<_>>::CHECKED;
    let () = <Buses<'_, Inactive> as NotSend<_>>::CHECKED;
    let () = <Parameter as NotSend<_>>::CHECKED;
    let () = <ViewRequest as NotSend<_>>::CHECKED;
    let () = <View as NotSend<_>>::CHECKED;
};

const fn is_send<T: Send>() {}
const _: () = is_send::<Processor>();
