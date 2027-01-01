//! Context menus: the menu a plugin asks the host for, filled by both sides and popped up by the app.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use tutti_param::ParamId;
use tutti_vst3::{
    ContextMenuItem, ErrorKind, Host, HostContextMenu, HostMenu, Inactive, InstanceId, ItemFlags,
    Plugin, Popup,
};
use tutti_vst3_test_plugin::{GAIN_CLASS, kind, view_call, view_ext, view_fault};

use crate::fixture::{Lib, class, host, make_with, marker};
use tutti_vst3_sys::Steinberg::{
    kInvalidArgument as INVALID_ARGUMENT, kOutOfMemory as OUT_OF_MEMORY, kResultFalse as FALSE,
    kResultOk as OK,
};

#[derive(Default)]
struct Log {
    requests: Vec<(InstanceId, Option<ParamId>)>,
    run: Vec<i32>,
    popups: Vec<(Vec<ContextMenuItem>, i32, i32)>,
    dropped: usize,
    /// What `popup` answers; `None` is a dismissal.
    answer: Option<Popup>,
    /// What `run_host_item` does: answers false, or panics.
    host_fails: bool,
    host_panics: bool,
}

struct Menus {
    log: Rc<RefCell<Log>>,
    items: Vec<ContextMenuItem>,
    refuse: bool,
}

struct Builder {
    log: Rc<RefCell<Log>>,
    items: Vec<ContextMenuItem>,
}

impl HostContextMenu for Menus {
    fn create_menu(
        &mut self,
        plugin: InstanceId,
        param: Option<ParamId>,
    ) -> Option<Box<dyn HostMenu>> {
        self.log.borrow_mut().requests.push((plugin, param));
        (!self.refuse).then(|| {
            Box::new(Builder {
                log: Rc::clone(&self.log),
                items: self.items.clone(),
            }) as Box<dyn HostMenu>
        })
    }
}

impl HostMenu for Builder {
    fn host_items(&mut self) -> Vec<ContextMenuItem> {
        self.items.clone()
    }

    fn run_host_item(&mut self, tag: i32) -> bool {
        let (fails, panics) = {
            let mut log = self.log.borrow_mut();
            log.run.push(tag);
            (log.host_fails, log.host_panics)
        };
        assert!(!panics, "the app's item panicked");
        !fails
    }

    fn popup(&mut self, items: &[ContextMenuItem], x: i32, y: i32) -> Popup {
        let mut log = self.log.borrow_mut();
        log.popups.push((items.to_vec(), x, y));
        log.answer.unwrap_or(Popup::Dismissed)
    }
}

impl Drop for Builder {
    fn drop(&mut self) {
        self.log.borrow_mut().dropped += 1;
    }
}

fn setup(answer: Option<Popup>) -> (Host, Rc<RefCell<Log>>) {
    let log = Rc::new(RefCell::new(Log {
        answer,
        ..Log::default()
    }));
    let menus = Menus {
        log: Rc::clone(&log),
        items: vec![
            ContextMenuItem::new("Reset", 100),
            ContextMenuItem::new("Learn", 101).with_flags(ItemFlags::DISABLED),
        ],
        refuse: false,
    };
    (host().with_context_menu(menus), log)
}

fn lib() -> Lib {
    let lib = Lib::new();
    lib.set_view_exts(view_ext::VIEW);
    lib
}

fn create(lib: &Lib, param: i64) -> i64 {
    let (answer, record) = lib.view_call(view_call::MENU_CREATE, param, 0, 0);
    assert_eq!(answer, OK);
    record.c
}

#[test]
fn a_menu_is_made_for_a_parameter_or_the_whole_view_and_holds_the_hosts_items() {
    let lib = lib();
    let (host, log) = setup(None);
    let plugin = make_with(&lib, GAIN_CLASS, &host);
    let id = plugin.id();
    assert_eq!(create(&lib, 7), 1);
    assert_eq!(create(&lib, -1), 1);
    assert_eq!(
        log.borrow().requests,
        [(id, Some(ParamId::new(7))), (id, None)]
    );
    assert_eq!(lib.view_call(view_call::MENU_ITEM_COUNT, 0, 0, 0).1.c, 2);
    let _ = lib.records();
    while lib.take_text().is_some() {}
    let (answer, record) = lib.view_call(view_call::MENU_GET_ITEM, 1, 0, 0);
    assert_eq!(answer, OK);
    assert_eq!(
        (record.c, record.x as i64, record.y as i64),
        (101, 1, i64::from(ItemFlags::DISABLED.bits()))
    );
    assert_eq!(
        String::from_utf16(&lib.take_text().unwrap()).unwrap(),
        "Learn"
    );
    assert_eq!(
        lib.view_call(view_call::MENU_GET_ITEM, 2, 0, 0).0,
        INVALID_ARGUMENT
    );
    assert_eq!(
        lib.view_call(view_call::MENU_GET_ITEM, -1, 0, 0).0,
        INVALID_ARGUMENT
    );
}

#[test]
fn a_host_item_the_plugin_executes_runs_the_builders_item() {
    let lib = lib();
    let (host, log) = setup(None);
    let _plugin = make_with(&lib, GAIN_CLASS, &host);
    assert_eq!(create(&lib, 7), 1);
    assert_eq!(
        lib.view_call(view_call::MENU_EXECUTE_HOST_ITEM, 0, 0, 0).0,
        OK
    );
    assert_eq!(log.borrow().run, [100]);
}

#[test]
fn the_plugin_adds_and_removes_items_and_bad_ones_are_refused() {
    let lib = lib();
    let (host, _log) = setup(None);
    let _plugin = make_with(&lib, GAIN_CLASS, &host);
    assert_eq!(create(&lib, 7), 1);
    assert_eq!(
        lib.view_call(
            view_call::MENU_ADD_ITEM,
            5,
            i64::from(ItemFlags::CHECKED.bits()),
            0
        )
        .0,
        OK
    );
    assert_eq!(lib.view_call(view_call::MENU_ITEM_COUNT, 0, 0, 0).1.c, 3);
    while lib.take_text().is_some() {}
    let (answer, record) = lib.view_call(view_call::MENU_GET_ITEM, 2, 0, 0);
    assert_eq!(
        (answer, record.c, record.x as i64),
        (OK, 5, 1),
        "a target for the plugin's own item"
    );
    assert_eq!(
        String::from_utf16(&lib.take_text().unwrap()).unwrap(),
        "Plugin 5"
    );
    assert_eq!(
        lib.view_call(view_call::MENU_ADD_ITEM_BAD_NAME, 6, 0, 0).0,
        INVALID_ARGUMENT
    );
    assert_eq!(
        lib.view_call(view_call::MENU_ADD_ITEM_NULL_TARGET, 6, 0, 0)
            .0,
        INVALID_ARGUMENT
    );
    assert_eq!(lib.view_call(view_call::MENU_ITEM_COUNT, 0, 0, 0).1.c, 3);
    assert_eq!(lib.view_call(view_call::MENU_REMOVE_ITEM, 5, 0, 0).0, OK);
    assert_eq!(
        lib.view_call(view_call::MENU_REMOVE_ITEM, 5, 0, 0).0,
        FALSE,
        "already removed"
    );
    assert_eq!(lib.view_call(view_call::MENU_ITEM_COUNT, 0, 0, 0).1.c, 2);
}

#[test]
fn popup_shows_the_hosts_items_then_the_plugins_and_runs_what_was_chosen() {
    for (choose, host_run, plugin_ran) in [
        (Some(Popup::Chosen(0)), vec![100], vec![]),
        (Some(Popup::Chosen(1)), vec![], vec![]), // "Learn" is disabled: a dismissal
        (Some(Popup::Chosen(2)), vec![], vec![5]),
        (Some(Popup::Chosen(99)), vec![], vec![]), // outside the list: a dismissal
        (None, vec![], vec![]),
    ] {
        let lib = lib();
        let (host, log) = setup(choose);
        let plugin = make_with(&lib, GAIN_CLASS, &host);
        assert_eq!(create(&lib, 7), 1);
        assert_eq!(lib.view_call(view_call::MENU_ADD_ITEM, 5, 0, 0).0, OK);
        let _ = lib.records();
        assert_eq!(lib.view_call(view_call::MENU_POPUP, 30, 40, 0).0, OK);
        {
            let log = log.borrow();
            let (items, x, y) = &log.popups[0];
            assert_eq!((*x, *y), (30, 40));
            assert_eq!(
                items
                    .iter()
                    .map(|i| (i.name.as_str(), i.tag))
                    .collect::<Vec<_>>(),
                [("Reset", 100), ("Learn", 101), ("Plugin 5", 5)]
            );
            assert_eq!(log.run, host_run);
        }
        let executed: Vec<i64> = lib
            .of_kind(kind::VIEW_MENU_TARGET)
            .iter()
            .map(|r| r.a)
            .collect();
        assert_eq!(executed, plugin_ran);
        assert_eq!(plugin.counts().busy_calls, 0);
    }
}

#[test]
fn a_host_that_declines_or_is_absent_answers_no_menu() {
    let lib = lib();
    let log = Rc::new(RefCell::new(Log::default()));
    let menus = Menus {
        log: Rc::clone(&log),
        items: Vec::new(),
        refuse: true,
    };
    let _plugin = make_with(&lib, GAIN_CLASS, &host().with_context_menu(menus));
    assert_eq!(create(&lib, 7), 0);
    assert_eq!(log.borrow().requests.len(), 1);

    let lib = Lib::new();
    let _plugin = make_with(&lib, GAIN_CLASS, &host());
    assert_eq!(create(&lib, 7), 0, "no HostContextMenu");
}

#[test]
fn a_request_names_the_current_view_or_none() {
    let lib = lib();
    let (host, log) = setup(None);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    {
        let mut gui = plugin.gui().unwrap();
        gui.create_editor().unwrap();
    }
    assert_eq!(create(&lib, 7), 1, "the view the binding made");
    plugin.gui().unwrap().destroy();
    assert_eq!(
        create(&lib, 7),
        0,
        "a view that is gone is not one the host can serve"
    );
    assert_eq!(log.borrow().requests.len(), 1);
}

#[test]
fn a_request_off_the_main_thread_is_refused_and_counted() {
    let lib = lib();
    let (host, log) = setup(None);
    let plugin = make_with(&lib, GAIN_CLASS, &host);
    let c = std::thread::scope(|scope| {
        scope
            .spawn(|| lib.view_call(view_call::MENU_CREATE, 7, 0, 0).1.c)
            .join()
            .expect("the thread did not panic")
    });
    assert_eq!(c, 0);
    assert!(plugin.counts().wrong_thread_calls >= 1);
    assert!(log.borrow().requests.is_empty());
}

#[test]
fn many_menus_in_a_row_are_served_and_the_registry_is_bounded() {
    let lib = lib();
    let (host, log) = setup(None);
    let plugin = make_with(&lib, GAIN_CLASS, &host);
    for _ in 0..40 {
        assert_eq!(
            create(&lib, 7),
            1,
            "the plugin releases each menu it replaces"
        );
    }
    assert_eq!(log.borrow().requests.len(), 40);
    assert!(
        log.borrow().dropped >= 30,
        "a released menu's builder is dropped when the next is made"
    );
    assert!(plugin.counts().parked_objects <= 2);
    assert_eq!(plugin.counts().menus_lost.lost, 0);
}

#[test]
fn a_menu_is_capped_in_items_and_the_loss_is_counted() {
    let lib = lib();
    let (host, _log) = setup(None);
    let plugin = make_with(&lib, GAIN_CLASS, &host);
    assert_eq!(create(&lib, 7), 1);
    for tag in 0..62 {
        assert_eq!(
            lib.view_call(view_call::MENU_ADD_ITEM, tag, 0, 0).0,
            OK,
            "item {tag}"
        );
    }
    assert_eq!(
        lib.view_call(view_call::MENU_ADD_ITEM, 99, 0, 0).0,
        OUT_OF_MEMORY
    );
    assert_eq!(plugin.counts().menus_lost.lost, 1);
    assert_eq!(
        plugin.counts().host_events_lost.lost,
        0,
        "not the command queue's"
    );
}

#[test]
fn a_menu_the_plugin_keeps_is_inert_after_the_plugin_is_dropped() {
    let lib = lib();
    let (host, log) = setup(None);
    // The module outlives the plugin, as a loaded library does: it holds what a plugin's lent objects are
    // parked in.
    let module = lib.open();
    let plugin = module
        .factory(marker())
        .create_plugin(&host, &class(GAIN_CLASS))
        .expect("create the plugin");
    assert_eq!(create(&lib, 7), 1);
    assert_eq!(lib.view_call(view_call::MENU_ADD_ITEM, 5, 0, 0).0, OK);
    drop(plugin);
    assert_eq!(
        log.borrow().dropped,
        1,
        "the builder is dropped with the plugin, on the main thread"
    );
    assert_eq!(lib.view_call(view_call::MENU_ITEM_COUNT, 0, 0, 0).1.c, 0);
    assert_eq!(lib.view_call(view_call::MENU_POPUP, 1, 2, 0).0, FALSE);
    assert_eq!(lib.view_call(view_call::MENU_ADD_ITEM, 6, 0, 0).0, FALSE);
    assert_eq!(lib.view_call(view_call::MENU_RELEASE, 0, 0, 0).0, OK);
    assert!(log.borrow().popups.is_empty());
    drop(module);
}

#[test]
fn a_separator_or_a_group_item_may_have_no_target_and_a_selectable_one_may_not() {
    let lib = lib();
    let (host, _log) = setup(None);
    let _plugin = make_with(&lib, GAIN_CLASS, &host);
    assert_eq!(create(&lib, 7), 1);
    let add = |tag: i64, flags: ItemFlags| {
        lib.view_call(
            view_call::MENU_ADD_ITEM_NULL_TARGET,
            tag,
            i64::from(flags.bits()),
            0,
        )
        .0
    };
    assert_eq!(add(10, ItemFlags::empty()), INVALID_ARGUMENT);
    assert_eq!(add(10, ItemFlags::CHECKED), INVALID_ARGUMENT);
    assert_eq!(add(11, ItemFlags::SEPARATOR), OK);
    assert_eq!(add(12, ItemFlags::GROUP_START), OK);
    assert_eq!(add(13, ItemFlags::GROUP_END), OK);
    assert_eq!(lib.view_call(view_call::MENU_ITEM_COUNT, 0, 0, 0).1.c, 5);
    for (index, tag, flags) in [
        (2, 11, ItemFlags::SEPARATOR),
        (3, 12, ItemFlags::GROUP_START),
        (4, 13, ItemFlags::GROUP_END),
    ] {
        let (answer, record) = lib.view_call(view_call::MENU_GET_ITEM, index, 0, 0);
        assert_eq!(answer, OK);
        assert_eq!(
            (record.c, record.x as i64, record.y as i64),
            (tag, 0, i64::from(flags.bits())),
            "flags as given, and no target"
        );
    }
}

#[test]
fn a_host_item_that_is_disabled_is_not_run_by_the_plugin_either() {
    let lib = lib();
    let (host, log) = setup(None);
    let _plugin = make_with(&lib, GAIN_CLASS, &host);
    assert_eq!(create(&lib, 7), 1);
    assert_ne!(
        lib.view_call(view_call::MENU_EXECUTE_HOST_ITEM, 1, 0, 0).0,
        OK
    );
    assert!(log.borrow().run.is_empty());
}

#[test]
fn popup_that_cannot_be_shown_answers_false_and_a_dismissal_answers_ok() {
    let lib = lib();
    let (host, log) = setup(None);
    let plugin = make_with(&lib, GAIN_CLASS, &host);
    assert_eq!(create(&lib, 7), 1);
    assert_eq!(
        lib.view_call(view_call::MENU_POPUP, 1, 2, 0).0,
        OK,
        "dismissed"
    );
    assert_eq!(log.borrow().popups.len(), 1);
    assert_eq!(
        lib.view_call_elsewhere(view_call::MENU_POPUP, 1, 2, 0),
        FALSE
    );
    assert_eq!(plugin.counts().wrong_thread_calls, 1);
    assert_eq!(
        log.borrow().popups.len(),
        1,
        "never shown off the main thread"
    );
}

#[test]
fn a_menu_asked_for_inside_popup_is_refused_and_counted() {
    struct Nested {
        lib: Rc<Lib>,
        answers: Rc<RefCell<Vec<i32>>>,
    }
    impl HostMenu for Nested {
        fn run_host_item(&mut self, _: i32) -> bool {
            true
        }
        fn popup(&mut self, _: &[ContextMenuItem], _: i32, _: i32) -> Popup {
            let answer = self.lib.view_call(view_call::MENU_POPUP, 0, 0, 0).0;
            self.answers.borrow_mut().push(answer);
            Popup::Dismissed
        }
    }
    struct Make {
        lib: Rc<Lib>,
        answers: Rc<RefCell<Vec<i32>>>,
    }
    impl HostContextMenu for Make {
        fn create_menu(&mut self, _: InstanceId, _: Option<ParamId>) -> Option<Box<dyn HostMenu>> {
            Some(Box::new(Nested {
                lib: Rc::clone(&self.lib),
                answers: Rc::clone(&self.answers),
            }))
        }
    }
    let lib = Rc::new(lib());
    let answers = Rc::new(RefCell::new(Vec::new()));
    let host = host().with_context_menu(Make {
        lib: Rc::clone(&lib),
        answers: Rc::clone(&answers),
    });
    let plugin = make_with(&lib, GAIN_CLASS, &host);
    assert_eq!(create(&lib, 7), 1);
    assert_eq!(lib.view_call(view_call::MENU_POPUP, 0, 0, 0).0, OK);
    assert_eq!(*answers.borrow(), [FALSE]);
    assert_eq!(plugin.counts().busy_calls, 1);
}

#[test]
fn host_items_past_the_cap_are_cut_and_counted() {
    let lib = lib();
    let log = Rc::new(RefCell::new(Log::default()));
    let menus = Menus {
        log: Rc::clone(&log),
        items: (0..100).map(|t| ContextMenuItem::new("Item", t)).collect(),
        refuse: false,
    };
    let plugin = make_with(&lib, GAIN_CLASS, &host().with_context_menu(menus));
    assert_eq!(create(&lib, 7), 1);
    assert_eq!(lib.view_call(view_call::MENU_ITEM_COUNT, 0, 0, 0).1.c, 64);
    assert_eq!(plugin.counts().menus_lost.lost, 36);
}

#[test]
fn a_request_with_a_bad_parameter_id_is_refused_and_one_with_no_view_is_for_the_instance() {
    let lib = lib();
    let (host, log) = setup(None);
    let _plugin = make_with(&lib, GAIN_CLASS, &host);
    assert_eq!(create(&lib, 0x8000_000B), 0, "above 0x7FFFFFFF");
    assert!(log.borrow().requests.is_empty());
    // No view was made: the plugin passes a null one, and the request is served for the instance.
    assert_eq!(create(&lib, 7), 1);
    assert_eq!(log.borrow().requests.len(), 1);
}

/// An app that breaks the contract (it drops the plugin from inside `popup`) still releases the menu's
/// payload on the main thread, as the call returns.
#[test]
fn a_plugin_dropped_inside_popup_releases_the_menu_as_the_call_returns() {
    type Slot = Rc<RefCell<Option<Plugin<Inactive>>>>;
    struct Dropper {
        slot: Slot,
        log: Rc<RefCell<Log>>,
        answer: Popup,
    }
    impl HostMenu for Dropper {
        fn run_host_item(&mut self, _: i32) -> bool {
            true
        }
        fn popup(&mut self, _: &[ContextMenuItem], _: i32, _: i32) -> Popup {
            drop(self.slot.borrow_mut().take());
            assert_eq!(
                self.log.borrow().dropped,
                0,
                "this builder is still running"
            );
            self.answer
        }
    }
    impl Drop for Dropper {
        fn drop(&mut self) {
            self.log.borrow_mut().dropped += 1;
        }
    }
    struct Make {
        slot: Slot,
        log: Rc<RefCell<Log>>,
        answer: Popup,
    }
    impl HostContextMenu for Make {
        fn create_menu(&mut self, _: InstanceId, _: Option<ParamId>) -> Option<Box<dyn HostMenu>> {
            Some(Box::new(Dropper {
                slot: Rc::clone(&self.slot),
                log: Rc::clone(&self.log),
                answer: self.answer,
            }))
        }
    }
    // A menu to be chosen from later cannot be kept for a plugin that has ended: it was not shown.
    for (answer, expected) in [(Popup::Dismissed, OK), (Popup::Later, FALSE)] {
        let lib = lib();
        let log = Rc::new(RefCell::new(Log::default()));
        let slot: Slot = Rc::new(RefCell::new(None));
        let host = host().with_context_menu(Make {
            slot: Rc::clone(&slot),
            log: Rc::clone(&log),
            answer,
        });
        let module = lib.open();
        let plugin = module
            .factory(marker())
            .create_plugin(&host, &class(GAIN_CLASS))
            .expect("create the plugin");
        *slot.borrow_mut() = Some(plugin);
        assert_eq!(create(&lib, 7), 1);
        assert_eq!(lib.view_call(view_call::MENU_POPUP, 0, 0, 0).0, expected);
        assert!(slot.borrow().is_none());
        assert_eq!(log.borrow().dropped, 1, "released on the main thread");
        drop(module);
    }
}

/// A plugin that `addRef`s and releases each menu in balance leaves it at the owner's count: the menu is
/// armed again for the next request, so the lot holds a small fixed number however many are made.
#[test]
fn a_thousand_menus_the_plugin_releases_park_a_fixed_number() {
    let lib = lib();
    let (host, log) = setup(None);
    let plugin = make_with(&lib, GAIN_CLASS, &host);
    for _ in 0..1000 {
        assert_eq!(create(&lib, 7), 1);
        assert_eq!(lib.view_call(view_call::MENU_RELEASE, 0, 0, 0).0, OK);
    }
    assert_eq!(log.borrow().requests.len(), 1000);
    assert!(
        plugin.counts().parked_objects <= 1,
        "one menu, armed again each time"
    );
    assert_eq!(plugin.counts().menus_lost.lost, 0);
}

/// A menu the plugin still holds is never reused: it stays registered (so the registry's cap is what bounds
/// them) and is parked, inert, when the plugin ends. A menu it holds is never freed, and so the app's
/// `notify` function, which the menu holds, is never dropped.
#[test]
fn menus_the_plugin_keeps_are_bounded_inert_and_never_freed() {
    let lib = lib();
    let guard = Arc::new(());
    let watch = Arc::downgrade(&guard);
    let log = Rc::new(RefCell::new(Log::default()));
    let host = host()
        .with_context_menu(Menus {
            log: Rc::clone(&log),
            items: Vec::new(),
            refuse: false,
        })
        .with_notify({
            let held = Arc::clone(&guard);
            move |_| {
                let _ = &held;
            }
        });
    drop(guard);
    let module = lib.open();
    let factory = module.factory(marker());
    let plugin = factory
        .create_plugin(&host, &class(GAIN_CLASS))
        .expect("create the plugin");
    drop(host);
    let created = plugin.counts().parked_objects;
    let kept = |lib: &Lib| lib.view_call(view_call::MENU_CREATE_KEEP, 7, 0, 0).1.c;
    let served: i64 = (0..20).map(|_| kept(&lib)).sum();
    assert_eq!(
        served, 8,
        "the registry's cap bounds what a plugin may hold"
    );
    assert_eq!(plugin.counts().menus_lost.lost, 12);
    assert_eq!(
        plugin.counts().parked_objects,
        created,
        "held menus stay registered"
    );
    drop(plugin);
    assert_eq!(
        log.borrow().dropped,
        20,
        "the refused requests' builders at once, the others' with the plugin"
    );
    assert!(watch.upgrade().is_some(), "the menus are parked, alive");
    // Each kept menu refuses between calls: the plugin may still call it.
    assert_eq!(lib.view_call(view_call::MENU_ITEM_COUNT, 0, 0, 0).1.c, 0);
    drop(factory);
    drop(module);
    assert!(watch.upgrade().is_some(), "held, so never freed");
    // Nor once the module is gone: the menu still answers a plugin whose library stayed loaded.
    assert_eq!(lib.view_call(view_call::MENU_ITEM_COUNT, 0, 0, 0).1.c, 0);
}

/// A menu the plugin gave back is parked when the plugin ends, and freed with the module.
#[test]
fn a_menu_the_plugin_gave_back_is_freed_with_the_module() {
    let lib = lib();
    let guard = Arc::new(());
    let watch = Arc::downgrade(&guard);
    let log = Rc::new(RefCell::new(Log::default()));
    let host = host()
        .with_context_menu(Menus {
            log: Rc::clone(&log),
            items: Vec::new(),
            refuse: false,
        })
        .with_notify({
            let held = Arc::clone(&guard);
            move |_| {
                let _ = &held;
            }
        });
    drop(guard);
    let module = lib.open();
    let factory = module.factory(marker());
    let plugin = factory
        .create_plugin(&host, &class(GAIN_CLASS))
        .expect("create the plugin");
    drop(host);
    assert_eq!(lib.view_call(view_call::MENU_CREATE, 7, 0, 0).1.c, 1);
    assert_eq!(lib.view_call(view_call::MENU_RELEASE, 0, 0, 0).0, OK);
    drop(plugin);
    assert!(watch.upgrade().is_some(), "the menu is parked, alive");
    drop(factory);
    drop(module);
    assert!(watch.upgrade().is_none(), "freed with the module");
}

/// The menus end right after the view, before the plugin is terminated: what the plugin reads of its own
/// menu in `terminate` is already inert.
#[test]
fn menus_end_before_the_plugin_is_terminated() {
    let lib = lib();
    lib.set_view_fault(view_fault::MENU_COUNT_ON_TERMINATE);
    let (host, log) = setup(None);
    let module = lib.open();
    let plugin = module
        .factory(marker())
        .create_plugin(&host, &class(GAIN_CLASS))
        .expect("create the plugin");
    assert_eq!(create(&lib, 7), 1);
    assert_eq!(lib.view_call(view_call::MENU_ADD_ITEM, 5, 0, 0).0, OK);
    assert_eq!(lib.view_call(view_call::MENU_ITEM_COUNT, 0, 0, 0).1.c, 3);
    let _ = lib.records();
    drop(plugin);
    let reads: Vec<i64> = lib
        .records()
        .iter()
        .filter(|r| r.kind == kind::VIEW_CALL && r.a == 1000)
        .map(|r| r.b)
        .collect();
    assert!(!reads.is_empty());
    assert!(reads.iter().all(|&n| n == 0), "{reads:?}");
    assert_eq!(log.borrow().dropped, 1);
    assert_eq!(lib.view_call(view_call::MENU_RELEASE, 0, 0, 0).0, OK);
    drop(module);
}

/// The plugin's part of the SDK's example: a menu for a parameter, one item of its own, `popup`, `release`.
fn pop_up_and_release(lib: &Lib, tag: i64) {
    assert_eq!(create(lib, 7), 1);
    assert_eq!(lib.view_call(view_call::MENU_ADD_ITEM, tag, 0, 0).0, OK);
    assert_eq!(lib.view_call(view_call::MENU_POPUP, 30, 40, 0).0, OK);
    assert_eq!(lib.view_call(view_call::MENU_RELEASE, 0, 0, 0).0, OK);
}

/// The tags the plugin's target was run with since the last read.
fn executed(lib: &Lib) -> Vec<i64> {
    lib.of_kind(kind::VIEW_MENU_TARGET)
        .iter()
        .map(|r| r.a)
        .collect()
}

/// The objects the test plugin has alive; with no view, run loop handler or second menu, that is its menu target.
fn targets(lib: &Lib) -> u32 {
    lib.counts().view_objects_alive
}

fn later() -> (Host, Rc<RefCell<Log>>) {
    setup(Some(Popup::Later))
}

fn kind_of(result: Result<(), tutti_vst3::Error>) -> Option<ErrorKind> {
    result.err().map(|e| e.kind())
}

#[test]
fn a_menu_answered_later_runs_its_item_after_popup_has_returned_and_the_plugin_released_it() {
    let lib = lib();
    let (host, log) = later();
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    pop_up_and_release(&lib, 5);
    assert_eq!(executed(&lib), [0i64; 0], "nothing is chosen yet");
    assert_eq!(log.borrow().dropped, 0, "the menu is kept");
    // Menus the plugin releases are swept at the next request: the waiting one is not among them.
    for _ in 0..2 {
        assert_eq!(create(&lib, 7), 1);
        assert_eq!(lib.view_call(view_call::MENU_RELEASE, 0, 0, 0).0, OK);
    }
    let dropped = log.borrow().dropped;
    assert_eq!(targets(&lib), 1);
    plugin.run_menu_item(2).unwrap();
    assert_eq!(executed(&lib), [5]);
    assert!(log.borrow().run.is_empty());
    assert_eq!(log.borrow().dropped, dropped + 1, "the menu has ended");
    assert_eq!(targets(&lib), 0, "and its targets are released");
    assert_eq!(kind_of(plugin.run_menu_item(2)), Some(ErrorKind::Gone));
    assert_eq!(executed(&lib), [0i64; 0]);
}

#[test]
fn a_host_item_chosen_later_runs_the_builders_item() {
    let lib = lib();
    let (host, log) = later();
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    pop_up_and_release(&lib, 5);
    assert!(log.borrow().run.is_empty());
    plugin.run_menu_item(0).unwrap();
    assert_eq!(log.borrow().run, [100]);
    assert_eq!(executed(&lib), [0i64; 0]);
    assert_eq!(log.borrow().dropped, 1);
}

#[test]
fn the_index_is_into_the_list_popup_was_given() {
    let lib = lib();
    let (host, _log) = later();
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    assert_eq!(create(&lib, 7), 1);
    assert_eq!(lib.view_call(view_call::MENU_ADD_ITEM, 5, 0, 0).0, OK);
    assert_eq!(lib.view_call(view_call::MENU_POPUP, 0, 0, 0).0, OK);
    assert_eq!(lib.view_call(view_call::MENU_REMOVE_ITEM, 5, 0, 0).0, OK);
    assert_eq!(lib.view_call(view_call::MENU_ADD_ITEM, 6, 0, 0).0, OK);
    assert_eq!(lib.view_call(view_call::MENU_ADD_ITEM, 8, 0, 0).0, OK);
    assert_eq!(kind_of(plugin.run_menu_item(3)), Some(ErrorKind::NotFound));
    plugin.run_menu_item(2).unwrap();
    assert_eq!(executed(&lib), [5]);
    assert_eq!(
        lib.view_call(view_call::MENU_ITEM_COUNT, 0, 0, 0).1.c,
        0,
        "a menu the plugin still holds is inert once its choice is made"
    );
}

#[test]
fn a_dismissed_menu_runs_nothing_and_releases_its_targets() {
    let lib = lib();
    let (host, log) = later();
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    plugin.dismiss_menu();
    pop_up_and_release(&lib, 5);
    assert_eq!((log.borrow().dropped, targets(&lib)), (0, 1));
    plugin.dismiss_menu();
    assert_eq!((log.borrow().dropped, targets(&lib)), (1, 0));
    assert_eq!(kind_of(plugin.run_menu_item(2)), Some(ErrorKind::Gone));
    assert_eq!(executed(&lib), [0i64; 0]);
    assert!(log.borrow().run.is_empty());
}

#[test]
fn a_newer_waiting_menu_replaces_the_older_and_releases_its_targets() {
    let lib = lib();
    let (host, log) = later();
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    pop_up_and_release(&lib, 5);
    // The plugin's `RELEASE` let its target go: the next menu gets a new one.
    pop_up_and_release(&lib, 6);
    assert_eq!(log.borrow().dropped, 1, "the older menu has ended");
    assert_eq!(targets(&lib), 1, "only the newer one's target is left");
    plugin.run_menu_item(2).unwrap();
    assert_eq!(executed(&lib), [6]);
}

#[test]
fn a_menu_answered_at_once_leaves_the_waiting_one_and_a_second_popup_of_it_does_not() {
    let lib = lib();
    let (host, log) = later();
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    pop_up_and_release(&lib, 5);
    log.borrow_mut().answer = Some(Popup::Dismissed);
    pop_up_and_release(&lib, 6);
    plugin.run_menu_item(2).unwrap();
    assert_eq!(executed(&lib), [5]);

    log.borrow_mut().answer = Some(Popup::Later);
    assert_eq!(create(&lib, 7), 1);
    assert_eq!(lib.view_call(view_call::MENU_POPUP, 0, 0, 0).0, OK);
    log.borrow_mut().answer = Some(Popup::Dismissed);
    assert_eq!(lib.view_call(view_call::MENU_POPUP, 0, 0, 0).0, OK);
    assert_eq!(kind_of(plugin.run_menu_item(0)), Some(ErrorKind::Gone));
}

#[test]
fn destroying_the_view_ends_the_waiting_menu_and_releases_its_targets() {
    let lib = lib();
    let (host, log) = later();
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    plugin.gui().unwrap().create_editor().unwrap();
    let view = targets(&lib);
    pop_up_and_release(&lib, 5);
    assert_eq!(targets(&lib), view + 1);
    plugin.gui().unwrap().destroy();
    assert_eq!(log.borrow().dropped, 1);
    assert_eq!(targets(&lib), 0, "the view and the target");
    assert_eq!(kind_of(plugin.run_menu_item(2)), Some(ErrorKind::Gone));
    assert_eq!(executed(&lib), [0i64; 0]);
}

#[test]
fn dropping_the_plugin_releases_the_waiting_menus_targets() {
    let lib = lib();
    let (host, log) = later();
    let module = lib.open();
    let plugin = module
        .factory(marker())
        .create_plugin(&host, &class(GAIN_CLASS))
        .expect("create the plugin");
    pop_up_and_release(&lib, 5);
    assert_eq!((log.borrow().dropped, targets(&lib)), (0, 1));
    drop(plugin);
    assert_eq!((log.borrow().dropped, targets(&lib)), (1, 0));
    drop(module);
}

#[test]
fn what_cannot_be_run_is_an_error_and_the_menu_still_waits() {
    let lib = lib();
    let (host, log) = later();
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    assert_eq!(kind_of(plugin.run_menu_item(0)), Some(ErrorKind::Gone));
    assert_eq!(create(&lib, 7), 1);
    // Indexes 2, 3 and 4, after the host's two items.
    for (tag, flags) in [
        (11, ItemFlags::SEPARATOR),
        (12, ItemFlags::GROUP_START),
        (13, ItemFlags::GROUP_END),
    ] {
        let flags = i64::from(flags.bits());
        let added = lib.view_call(view_call::MENU_ADD_ITEM, tag, flags, 0);
        assert_eq!(added.0, OK);
    }
    assert_eq!(lib.view_call(view_call::MENU_POPUP, 0, 0, 0).0, OK);
    assert_eq!(kind_of(plugin.run_menu_item(5)), Some(ErrorKind::NotFound));
    for index in 1..5 {
        let error = plugin.run_menu_item(index).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "item {index}");
        assert!(error.reason().starts_with("run a context menu item: "));
    }
    assert!(log.borrow().run.is_empty());
    assert_eq!(executed(&lib), [0i64; 0]);
    plugin.run_menu_item(0).unwrap();
    assert_eq!(log.borrow().run, [100]);
}

#[test]
fn a_target_that_answers_a_failure_is_an_error_and_the_menu_has_ended() {
    let lib = lib();
    lib.set_view_fault(view_fault::MENU_TARGET_FAILS);
    let (host, _log) = later();
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    pop_up_and_release(&lib, 5);
    let error = plugin.run_menu_item(2).unwrap_err();
    assert_eq!(
        (error.kind(), error.tresult()),
        (ErrorKind::Refused, Some(FALSE))
    );
    assert_eq!(executed(&lib), [5]);
    assert_eq!(kind_of(plugin.run_menu_item(2)), Some(ErrorKind::Gone));
}

#[test]
fn a_host_item_that_does_not_run_or_panics_is_refused() {
    let lib = lib();
    let (host, log) = later();
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    log.borrow_mut().host_fails = true;
    pop_up_and_release(&lib, 5);
    assert_eq!(kind_of(plugin.run_menu_item(0)), Some(ErrorKind::Refused));
    assert_eq!(plugin.counts().panics, 0);
    log.borrow_mut().host_panics = true;
    pop_up_and_release(&lib, 5);
    assert_eq!(kind_of(plugin.run_menu_item(0)), Some(ErrorKind::Refused));
    assert_eq!(plugin.counts().panics, 1);
    assert_eq!(log.borrow().run, [100, 100]);
    assert_eq!(log.borrow().dropped, 2, "both menus have ended");
}

#[test]
fn a_target_that_is_running_may_ask_for_a_menu_which_then_waits() {
    let lib = lib();
    lib.set_view_fault(view_fault::MENU_TARGET_OPENS_MENU);
    let (host, log) = later();
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    pop_up_and_release(&lib, 5);
    plugin.run_menu_item(2).unwrap();
    assert_eq!(executed(&lib), [5]);
    assert_eq!(log.borrow().popups.len(), 2, "the second menu was shown");
    assert_eq!(log.borrow().dropped, 1, "the first ended, the second waits");
    assert_eq!(plugin.counts().busy_calls, 0);
    plugin.run_menu_item(2).unwrap();
    assert_eq!(executed(&lib), [6]);
}
