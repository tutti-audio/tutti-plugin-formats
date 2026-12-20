//! `clap.context-menu`: the plugin's menu through the app's builder, and the host's menu through the plugin's
//! builder, with every item kind in both directions.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use tutti_clap::ErrorKind;
use tutti_clap::ext::context_menu::{
    ContextMenuBuilder, ContextMenuItem, ContextMenuItemKind, ContextMenuTarget, HostContextMenu,
};
use tutti_clap::id::Id;
use tutti_clap::plugin::InstanceId;
use tutti_clap_test_plugin::{Record, ext, fault, kind, op};
use tutti_units::ParamId;

use crate::fixture::{INSTRUMENT, Lib, host, make_with};
use crate::host_side::pack;

fn id(raw: u32) -> Id {
    Id::new(raw).unwrap()
}

// ---- the plugin's menu, into the app's builder ------------------------------------------------------

/// Keeps what it was given, refuses a separator, and supports every kind but an end of submenu.
#[derive(Default)]
struct Collect {
    items: Vec<String>,
    panic_on_entry: bool,
}

impl ContextMenuBuilder for Collect {
    fn add_item(&mut self, item: ContextMenuItem<'_>) -> bool {
        assert!(
            !(self.panic_on_entry && matches!(item, ContextMenuItem::Entry { .. })),
            "the app's builder panics"
        );
        self.items.push(format!("{item:?}"));
        !matches!(item, ContextMenuItem::Separator)
    }

    fn supports(&self, kind: ContextMenuItemKind) -> bool {
        kind != ContextMenuItemKind::EndSubmenu
    }
}

fn expected_items() -> Vec<String> {
    [
        ContextMenuItem::Title {
            title: "Menu",
            is_enabled: true,
        },
        ContextMenuItem::Entry {
            label: "Open",
            is_enabled: true,
            action_id: id(1),
        },
        ContextMenuItem::CheckEntry {
            label: "Loop",
            is_enabled: true,
            is_checked: true,
            action_id: id(2),
        },
        ContextMenuItem::Separator,
        ContextMenuItem::BeginSubmenu {
            label: "More",
            is_enabled: true,
        },
        ContextMenuItem::Entry {
            label: "Disabled",
            is_enabled: false,
            action_id: id(3),
        },
        ContextMenuItem::EndSubmenu,
    ]
    .iter()
    .map(|item| format!("{item:?}"))
    .collect()
}

fn populated(lib: &Lib) -> Record {
    let records = lib.of_kind(kind::MENU_POPULATED);
    assert_eq!(records.len(), 1);
    records[0]
}

#[test]
fn the_plugin_adds_every_item_kind_to_the_apps_builder_and_sees_its_answers() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    let mut builder = Collect::default();
    plugin
        .context_menu()
        .unwrap()
        .populate(None, &mut builder)
        .unwrap();
    assert_eq!(builder.items, expected_items());
    let done = populated(&lib);
    assert_eq!(done.i[0], -1, "a null target");
    assert_eq!(
        done.i[2], 0b111_0111,
        "the separator, the fourth item, was refused: the plugin saw false for it alone"
    );
    assert_eq!(
        done.i[3], 0b10_1111,
        "`supports` answers for each kind: all but the end of a submenu, kind 4"
    );
}

#[test]
fn an_item_added_from_another_thread_is_refused_and_never_reaches_the_builder() {
    let lib = Lib::plain();
    lib.set_fault(fault::MENU_ADD_FROM_THREAD);
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    let mut builder = Collect::default();
    plugin
        .context_menu()
        .unwrap()
        .populate(None, &mut builder)
        .unwrap();
    assert_eq!(
        populated(&lib).i[4],
        0,
        "the thread's add_item answered false"
    );
    assert_eq!(
        builder.items,
        expected_items(),
        "the app's builder saw only the call on its thread"
    );
}

#[test]
fn the_target_reaches_the_plugin_as_global_param_or_null() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    let mut menu = plugin.context_menu().unwrap();
    for (target, expected) in [
        (None, (-1, 0)),
        (Some(ContextMenuTarget::Global), (0, 0)),
        (Some(ContextMenuTarget::Param(ParamId::new(7))), (1, 7)),
    ] {
        menu.populate(target, &mut Collect::default()).unwrap();
        let done = populated(&lib);
        assert_eq!((done.i[0], done.i[1]), expected);
        menu.perform(target, id(5)).unwrap();
        let performed = lib.of_kind(kind::MENU_PERFORMED);
        assert_eq!(
            (performed[0].i[0], performed[0].i[1], performed[0].i[2]),
            (expected.0, expected.1, 5)
        );
    }
}

#[test]
fn a_refused_action_is_an_error() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    let mut menu = plugin.context_menu().unwrap();
    assert_eq!(
        menu.perform(None, id(99)).unwrap_err().kind(),
        ErrorKind::Refused
    );
}

#[test]
fn a_label_that_is_not_utf8_is_refused_to_the_plugin_and_never_reaches_the_builder() {
    let lib = Lib::plain();
    lib.set_fault(fault::MENU_BAD_LABEL);
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    let mut builder = Collect::default();
    plugin
        .context_menu()
        .unwrap()
        .populate(None, &mut builder)
        .unwrap();
    assert_eq!(builder.items.len(), 6);
    assert!(!builder.items.iter().any(|item| item.contains("Open")));
    assert_eq!(
        populated(&lib).i[2],
        0b111_0101,
        "the entry (item 1) and the separator (item 3) were refused"
    );
}

#[test]
fn a_panic_in_the_apps_builder_is_caught_counted_and_refused_to_the_plugin() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    let mut builder = Collect {
        panic_on_entry: true,
        ..Collect::default()
    };
    std::panic::set_hook(Box::new(|_| {}));
    plugin
        .context_menu()
        .unwrap()
        .populate(None, &mut builder)
        .unwrap();
    let _ = std::panic::take_hook();
    assert_eq!(plugin.counts().panics, 2, "the two entries");
    assert_eq!(
        populated(&lib).i[2],
        0b101_0101,
        "the title, the check entry, the submenu and its end were taken; the entries and the separator were not"
    );
}

#[test]
fn the_compat_id_and_a_missing_extension_are_found_or_not() {
    let lib = Lib::plain();
    lib.set_exts(ext::ALL, ext::CONTEXT_MENU);
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    assert!(plugin.context_menu().is_some(), "the draft id works");
    lib.set_exts(ext::ALL & !ext::CONTEXT_MENU, 0);
    assert!(plugin.context_menu().is_none());
}

// ---- the host's menu, into the plugin's builder ---------------------------------------------------------

#[derive(Default)]
struct Seen {
    populate: Vec<(InstanceId, Option<ContextMenuTarget>)>,
    perform: Vec<(Option<ContextMenuTarget>, u32)>,
    popup: Vec<(Option<ContextMenuTarget>, i32, i32, i32)>,
    /// What the plugin's builder said it supports, bit n for kind n, and what it answered to each item.
    supports: u32,
    accepted: Vec<bool>,
}

struct Menu {
    seen: Arc<Mutex<Seen>>,
    /// The plugin's `host_call`, to call from inside `populate`, and what it answered.
    reenter: Option<(extern "C" fn(u32, u32, i64) -> i64, Arc<AtomicI64>)>,
}

impl HostContextMenu for Menu {
    fn populate(
        &mut self,
        plugin: InstanceId,
        target: Option<ContextMenuTarget>,
        builder: &mut dyn ContextMenuBuilder,
    ) -> bool {
        let mut seen = self.seen.lock().unwrap();
        seen.populate.push((plugin, target));
        let kinds = [
            ContextMenuItemKind::Entry,
            ContextMenuItemKind::CheckEntry,
            ContextMenuItemKind::Separator,
            ContextMenuItemKind::BeginSubmenu,
            ContextMenuItemKind::EndSubmenu,
            ContextMenuItemKind::Title,
        ];
        for kind in kinds {
            if builder.supports(kind) {
                seen.supports |= 1 << u32::from(kind);
            }
        }
        let items = [
            ContextMenuItem::Title {
                title: "Host",
                is_enabled: true,
            },
            ContextMenuItem::Entry {
                label: "Learn",
                is_enabled: true,
                action_id: id(10),
            },
            ContextMenuItem::CheckEntry {
                label: "Bypass",
                is_enabled: false,
                is_checked: true,
                action_id: id(11),
            },
            ContextMenuItem::Separator,
            ContextMenuItem::BeginSubmenu {
                label: "Sub",
                is_enabled: true,
            },
            ContextMenuItem::EndSubmenu,
            // A label with a NUL cannot be a C string.
            ContextMenuItem::Entry {
                label: "a\0b",
                is_enabled: true,
                action_id: id(12),
            },
        ];
        for item in items {
            let accepted = builder.add_item(item);
            seen.accepted.push(accepted);
        }
        drop(seen);
        if let Some((call, answer)) = &self.reenter {
            answer.store(call(1, op::MENU_CAN_POPUP, 0), Ordering::SeqCst);
        }
        true
    }

    fn perform(
        &mut self,
        _plugin: InstanceId,
        target: Option<ContextMenuTarget>,
        action_id: Id,
    ) -> bool {
        self.seen
            .lock()
            .unwrap()
            .perform
            .push((target, action_id.get()));
        action_id.get() != 5
    }

    fn can_popup(&self, _plugin: InstanceId) -> bool {
        true
    }

    fn popup(
        &mut self,
        _plugin: InstanceId,
        target: Option<ContextMenuTarget>,
        screen: i32,
        x: i32,
        y: i32,
    ) -> bool {
        self.seen.lock().unwrap().popup.push((target, screen, x, y));
        true
    }
}

fn menu_plugin(
    lib: &Lib,
) -> (
    tutti_clap::plugin::Plugin<tutti_clap::plugin::Inactive>,
    Arc<Mutex<Seen>>,
) {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let menu = Menu {
        seen: Arc::clone(&seen),
        reenter: None,
    };
    (
        make_with(lib, &host().offer_context_menu(menu), INSTRUMENT, None),
        seen,
    )
}

#[test]
fn the_hosts_items_reach_the_plugins_builder_with_every_kind_and_the_plugins_answers() {
    let lib = Lib::plain();
    let (plugin, seen) = menu_plugin(&lib);
    assert_eq!(lib.host_call(1, op::MENU_POPULATE, 2), 1);
    let items = lib.of_kind(kind::MENU_ITEM);
    let shape: Vec<(i64, i64, i64, i64, i64)> = items
        .iter()
        .map(|r| (r.i[0], r.i[1], r.i[2], r.i[3], r.i[4]))
        .collect();
    assert_eq!(
        shape,
        [
            (5, pack(b"Host"), 1, 0, 0),
            (0, pack(b"Learn"), 1, 0, 10),
            (1, pack(b"Bypass"), 0, 1, 11),
            (2, 0, 0, 0, 0),
            (3, pack(b"Sub"), 1, 0, 0),
            (4, 0, 0, 0, 0),
        ],
        "each kind, with its data; the bare kinds carry none"
    );
    assert_eq!(items[3].i[5], 0, "a separator has no data");
    assert_eq!(items[5].i[5], 0, "an end of submenu has no data");
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.populate,
        [(plugin.id(), Some(ContextMenuTarget::Param(ParamId::new(7))))]
    );
    assert_eq!(
        seen.supports, 0b01_1111,
        "the plugin's builder supports every kind but the title (kind 5)"
    );
    assert_eq!(
        seen.accepted,
        [true, true, true, true, true, true, false],
        "an item the binding cannot build is refused to the app"
    );
}

#[test]
fn perform_popup_and_can_popup_reach_the_trait_with_their_targets() {
    let lib = Lib::plain();
    let (_plugin, seen) = menu_plugin(&lib);
    assert_eq!(lib.host_call(1, op::MENU_PERFORM, 3 << 8), 1);
    assert_eq!(
        lib.host_call(1, op::MENU_PERFORM, (5 << 8) | 1),
        0,
        "the trait's answer"
    );
    assert_eq!(lib.host_call(1, op::MENU_CAN_POPUP, 0), 1);
    assert_eq!(lib.host_call(1, op::MENU_POPUP, 2), 1);
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.perform,
        [(None, 3), (Some(ContextMenuTarget::Global), 5)]
    );
    assert_eq!(
        seen.popup,
        [(Some(ContextMenuTarget::Param(ParamId::new(7))), 2, 30, 40)]
    );
}

#[test]
fn an_unknown_target_kind_or_an_invalid_action_is_refused_before_the_trait() {
    let lib = Lib::plain();
    let (_plugin, seen) = menu_plugin(&lib);
    assert_eq!(
        lib.host_call(1, op::MENU_POPULATE, 3),
        0,
        "kind 9 is not CLAP's"
    );
    assert_eq!(lib.host_call(1, op::MENU_POPUP, 3), 0);
    assert_eq!(
        lib.host_call(1, op::MENU_PERFORM, i64::from(u32::MAX) << 8),
        0,
        "CLAP_INVALID_ID is no action"
    );
    let seen = seen.lock().unwrap();
    assert!(seen.populate.is_empty() && seen.popup.is_empty() && seen.perform.is_empty());
}

#[test]
fn the_host_menu_is_main_thread_only_and_offered_only_when_registered() {
    let lib = Lib::plain();
    let (_plugin, seen) = menu_plugin(&lib);
    assert_eq!(lib.host_call_elsewhere(op::MENU_POPULATE, 1), 0);
    assert_eq!(lib.host_call_elsewhere(op::MENU_CAN_POPUP, 0), 0);
    assert!(seen.lock().unwrap().populate.is_empty());
    let other = Lib::plain();
    let _bare = make_with(&other, &host(), INSTRUMENT, None);
    assert_eq!(other.host_call(1, op::MENU_CAN_POPUP, 0), -1);
}

#[test]
fn a_call_made_while_the_menu_runs_answers_false_without_calling_it() {
    let lib = Lib::plain();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let answer = Arc::new(AtomicI64::new(-5));
    let menu = Menu {
        seen: Arc::clone(&seen),
        reenter: Some((lib.host_call_fn(), Arc::clone(&answer))),
    };
    let _plugin = make_with(&lib, &host().offer_context_menu(menu), INSTRUMENT, None);
    assert_eq!(lib.host_call(1, op::MENU_POPULATE, 1), 1);
    assert_eq!(
        answer.load(Ordering::SeqCst),
        0,
        "`can_popup` from inside `populate` is refused, though the trait would say true"
    );
}

struct PanickingMenu;

impl HostContextMenu for PanickingMenu {
    fn populate(
        &mut self,
        _: InstanceId,
        _: Option<ContextMenuTarget>,
        _: &mut dyn ContextMenuBuilder,
    ) -> bool {
        true
    }

    fn perform(&mut self, _: InstanceId, _: Option<ContextMenuTarget>, _: Id) -> bool {
        panic!("the app's perform panics")
    }

    fn can_popup(&self, _: InstanceId) -> bool {
        panic!("the app's can_popup panics")
    }

    fn popup(
        &mut self,
        _: InstanceId,
        _: Option<ContextMenuTarget>,
        _: i32,
        _: i32,
        _: i32,
    ) -> bool {
        panic!("the app's popup panics")
    }
}

#[test]
fn a_panic_in_perform_can_popup_or_popup_is_counted_and_refused_to_the_plugin() {
    std::panic::set_hook(Box::new(|_| {}));
    let lib = Lib::plain();
    let plugin = make_with(
        &lib,
        &host().offer_context_menu(PanickingMenu),
        INSTRUMENT,
        None,
    );
    assert_eq!(lib.host_call(1, op::MENU_PERFORM, 1), 0, "perform refused");
    assert_eq!(
        lib.host_call(1, op::MENU_CAN_POPUP, 0),
        0,
        "can_popup false"
    );
    assert_eq!(lib.host_call(1, op::MENU_POPUP, 0), 0, "popup refused");
    assert_eq!(plugin.counts().panics, 3);
    // A later call still reaches the trait: a panic does not leave the menu marked as running.
    assert_eq!(lib.host_call(1, op::MENU_PERFORM, 1), 0);
    assert_eq!(plugin.counts().panics, 4);
}
