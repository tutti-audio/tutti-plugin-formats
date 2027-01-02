use libtest_mimic::Trial;

/// Lists the tests of a module.
macro_rules! trials {
    ($($test:ident),* $(,)?) => {
        pub(crate) fn trials() -> Vec<libtest_mimic::Trial> {
            vec![$(libtest_mimic::Trial::test(
                concat!(module_path!(), "::", stringify!($test))
                    .trim_start_matches("host::macos::"),
                || {
                    $test();
                    Ok(())
                },
            )),*]
        }
    };
}

mod allocations;
mod events;
mod kept;
mod load;
mod notices;
mod parameters;
mod probe;
mod render;
mod separate;
mod state;
mod support;
mod view;

pub(crate) fn trials() -> Vec<Trial> {
    [
        events::trials(),
        kept::trials(),
        load::trials(),
        notices::trials(),
        parameters::trials(),
        probe::trials(),
        render::trials(),
        separate::trials(),
        state::trials(),
        view::trials(),
    ]
    .into_iter()
    .flatten()
    .collect()
}
