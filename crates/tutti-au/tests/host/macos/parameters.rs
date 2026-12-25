use objc2::rc::autoreleasepool;
use tutti_au::{DisplayScale, ParameterFlags, ParameterUnit, component_type};
use tutti_au_test_plugin::{CUTOFF, GAIN, MODE, MUSIC_EFFECT, V2_EFFECT, Variant};

use super::support::{activate, apple, enable_inputs, instantiate, load, test_unit, turn_until};

trials!(
    parameters_are_listed_with_their_groups_and_details,
    a_value_is_read_set_and_shown_as_text,
    a_parameter_listed_before_the_unit_replaced_its_tree_reaches_the_unit,
    a_version_2_units_parameters_have_key_paths_of_numbers,
    a_version_2_parameter_without_texts_has_none,
    a_parameter_without_a_short_name_gives_its_name,
    a_unit_without_parameters_has_an_empty_list,
);

fn parameters_are_listed_with_their_groups_and_details() {
    let plugin = test_unit(MUSIC_EFFECT);
    let parameters = plugin.parameters();
    let listed: Vec<_> = parameters
        .iter()
        .map(|p| {
            (
                p.key_path().to_owned(),
                p.address().get(),
                p.groups().join("/"),
                p.name(),
            )
        })
        .collect();
    let row = |path: &str, address, groups: &str, name: &str| {
        (path.to_owned(), address, groups.to_owned(), name.to_owned())
    };
    assert_eq!(
        listed,
        [
            row("filter.cutoff", CUTOFF, "Filter", "Cutoff"),
            row("filter.mode", MODE, "Filter", "Mode"),
            row("gain", GAIN, "", "Gain"),
        ]
    );
    let [cutoff, mode, gain] = &parameters[..] else {
        unreachable!()
    };
    assert_eq!((cutoff.min_value(), cutoff.max_value()), (20.0, 20_000.0));
    assert_eq!(cutoff.unit(), ParameterUnit::Hertz);
    assert_eq!(cutoff.unit_name().as_deref(), Some("Hz"));
    assert!(
        cutoff
            .flags()
            .contains(ParameterFlags::CAN_RAMP | ParameterFlags::WRITABLE)
    );
    assert_eq!(cutoff.flags().display_scale(), DisplayScale::Logarithmic);
    assert_eq!(cutoff.short_name(3), "Cutoff");
    assert_eq!(cutoff.dependent_parameters(), []);

    assert_eq!(mode.unit(), ParameterUnit::Indexed);
    assert_eq!(mode.value_strings(), ["Low", "High"]);
    assert_eq!(mode.dependent_parameters(), [cutoff.address()]);

    assert_eq!(gain.flags().display_scale(), DisplayScale::Linear);
    assert!(!gain.flags().contains(ParameterFlags::CAN_RAMP));
    assert!(gain.value_strings().is_empty());

    let overview = plugin.parameters_for_overview(1);
    assert_eq!(overview, [cutoff.address()]);
}

fn a_value_is_read_set_and_shown_as_text() {
    let plugin = test_unit(MUSIC_EFFECT);
    let cutoff = &plugin.parameters()[0];
    assert_eq!(cutoff.value(), 1000.0);
    cutoff.set_value(440.0);
    assert_eq!(cutoff.value(), 440.0);
    // Another view of the same parameter reads the unit, not a copy.
    assert_eq!(plugin.parameters()[0].value(), 440.0);
    assert_eq!(cutoff.value_to_text(250.0).as_deref(), Some("250 units"));
    assert_eq!(cutoff.text_to_value("251 units"), 251.0);
}

fn a_parameter_listed_before_the_unit_replaced_its_tree_reaches_the_unit() {
    // Apple's filter has another highest cutoff at another rate, so its activation gives it a new tree.
    // The pool lets go of the first tree, which its parameters need to reach the unit.
    let (cutoff, plugin, _processor) = autoreleasepool(|_| {
        let plugin = instantiate(apple(component_type::EFFECT, *b"lpas")).unwrap();
        enable_inputs(&plugin);
        let cutoff = plugin.parameters().swap_remove(0);
        let (plugin, processor) = activate(plugin);
        turn_until("the unit replaces its tree", || {
            plugin.parameters()[0].max_value() != cutoff.max_value()
        });
        (cutoff, plugin, processor)
    });

    assert_eq!(cutoff.key_path(), "global.0");
    cutoff.set_value(440.0);
    assert_eq!(cutoff.value(), 440.0);
    assert_eq!(plugin.parameters()[0].value(), 440.0);
}

fn a_version_2_units_parameters_have_key_paths_of_numbers() {
    let plugin = test_unit(V2_EFFECT);
    let listed: Vec<_> = plugin
        .parameters()
        .iter()
        .map(|p| (p.key_path().to_owned(), p.name(), p.value()))
        .collect();
    assert_eq!(
        listed,
        [
            ("global.11".to_owned(), "Eleven".to_owned(), 0.25),
            ("input.22".to_owned(), "Twenty-two".to_owned(), 0.5),
        ]
    );
}

fn a_version_2_parameter_without_texts_has_none() {
    let parameter = &test_unit(V2_EFFECT).parameters()[0];
    assert!(
        !parameter
            .flags()
            .contains(ParameterFlags::VALUES_HAVE_STRINGS)
    );
    assert_eq!(parameter.value_to_text(0.5), None);
}

fn a_parameter_without_a_short_name_gives_its_name() {
    let plugin = load(Variant::NilAnswers);
    assert_eq!(plugin.parameters()[0].short_name(2), "Level");
}

fn a_unit_without_parameters_has_an_empty_list() {
    assert!(load(Variant::Plain).parameters().is_empty());
}
