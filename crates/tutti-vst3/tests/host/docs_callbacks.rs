//! Claims the module guides of the editor, the context menu and the run loop make that no other suite pins: a
//! panic in the app's trait is caught and counted, and a run loop's registrations are listed one each.

use tutti_units::ParamId;
use tutti_vst3::ext::context_menu::{HostContextMenu, HostMenu};
use tutti_vst3::ext::gui::{HostGui, ViewRect};
use tutti_vst3::plugin::InstanceId;
use tutti_vst3_sys::Steinberg::{kResultFalse as FALSE, kResultOk as OK};
use tutti_vst3_test_plugin::{GAIN_CLASS, view_call, view_ext};

use crate::fixture::{Lib, host, make_with};

struct PanickingGui;

impl HostGui for PanickingGui {
    fn resize_view(&mut self, _plugin: InstanceId, _size: ViewRect) -> bool {
        panic!("the app's resize panicked");
    }
}

struct PanickingMenus;

impl HostContextMenu for PanickingMenus {
    fn create_menu(
        &mut self,
        _plugin: InstanceId,
        _param: Option<ParamId>,
    ) -> Option<Box<dyn HostMenu>> {
        panic!("the app's menu panicked");
    }
}

fn lib() -> Lib {
    let lib = Lib::new();
    lib.set_view_exts(view_ext::VIEW);
    lib
}

#[test]
fn a_panic_in_the_apps_resize_is_caught_answered_false_and_counted() {
    let lib = lib();
    let host = host().with_gui(PanickingGui);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    {
        let mut gui = plugin.gui().unwrap();
        gui.create_editor().unwrap();
    }
    assert_eq!(plugin.counts().panics, 0);
    assert_eq!(lib.view_call(view_call::RESIZE_VIEW, 320, 240, 0).0, FALSE);
    assert_eq!(plugin.counts().panics, 1);
}

#[test]
fn a_panic_in_the_apps_menu_request_is_caught_answered_null_and_counted() {
    let lib = lib();
    let host = host().with_context_menu(PanickingMenus);
    let plugin = make_with(&lib, GAIN_CLASS, &host);
    assert_eq!(plugin.counts().panics, 0);
    let (answer, record) = lib.view_call(view_call::MENU_CREATE, 7, 0, 0);
    assert_eq!((answer, record.c), (OK, 0), "no menu was made");
    assert_eq!(plugin.counts().panics, 1);
}

#[cfg(target_os = "linux")]
mod run_loop {
    use tutti_vst3::host::HostExtensions;

    use super::*;

    const CONTEXT: i64 = 1;

    #[test]
    fn timers_and_descriptors_are_listed_one_for_each_registration_with_ids_never_reused() {
        let lib = lib();
        let mut plugin = make_with(
            &lib,
            GAIN_CLASS,
            &host().with_extensions(HostExtensions::RUN_LOOP),
        );
        let register = |slot: i64| {
            assert_eq!(
                lib.view_call(view_call::RL_REGISTER_TIMER, 50, CONTEXT, slot)
                    .0,
                OK
            );
            assert_eq!(
                lib.view_call(view_call::RL_REGISTER_FD, 0, CONTEXT, slot).0,
                OK
            );
        };
        register(0);
        register(1);
        let ids: Vec<u64> = plugin.run_loop().timers().iter().map(|t| t.id).collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
        assert_eq!(plugin.run_loop().fds().len(), 2);
        let fds: Vec<_> = plugin.run_loop().fds().iter().collect();
        assert_ne!(fds[0], fds[1], "a descriptor for each registration");

        assert_eq!(
            lib.view_call(view_call::RL_UNREGISTER_TIMER, 0, CONTEXT, 0)
                .0,
            OK
        );
        assert_eq!(
            lib.view_call(view_call::RL_REGISTER_TIMER, 50, CONTEXT, 0)
                .0,
            OK
        );
        let later: Vec<u64> = plugin.run_loop().timers().iter().map(|t| t.id).collect();
        assert_eq!(later.len(), 2);
        assert_eq!(later[0], ids[1], "registration order: the older one first");
        assert!(!ids.contains(&later[1]), "an id is never reused");
    }
}
