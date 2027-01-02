//! The view of a unit in another process, which needs the program to have its `NSApplication`.
//!
//! This is a binary of its own, with one test: an application cannot be taken back once it is made,
//! and what comes before it has to come first.

#[cfg(target_os = "macos")]
mod macos {
    use std::time::{Duration, Instant};

    use objc2_app_kit::NSApplication;
    use objc2_foundation::{NSDate, NSRunLoop};
    use tutti_au::tutti_rt_main_thread::MainThreadMarker;
    use tutti_au::{
        AudioUnitProcess, Component, ComponentId, ErrorKind, FourCc, Host, Inactive, Plugin,
        ViewRequest, component_type,
    };

    /// Turns the main run loop until `done`, or for `longest`.
    fn turn_while(longest: Duration, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() && start.elapsed() < longest {
            let soon = NSDate::dateWithTimeIntervalSinceNow(0.01);
            NSRunLoop::mainRunLoop().runUntilDate(&soon);
        }
    }

    /// Apple's delay, in a separate process.
    fn separate_delay() -> Plugin<Inactive> {
        let component = Component::find(ComponentId {
            kind: component_type::EFFECT,
            subtype: FourCc::new(*b"dely"),
            manufacturer: FourCc::new(*b"appl"),
        })
        .expect("the system's delay");
        let main = MainThreadMarker::new().expect("the main thread");
        let mut instantiation =
            component.instantiate_in(&Host::new(main), AudioUnitProcess::Separate);
        let mut answer = None;
        turn_while(Duration::from_secs(20), || {
            answer = instantiation.try_take();
            answer.is_some()
        });
        let plugin = answer.expect("an answer").expect("the delay loads");
        assert!(!plugin.is_loaded_in_process());
        plugin
    }

    /// The request answers, with a view.
    fn answer(request: &mut ViewRequest) {
        let mut answer = None;
        turn_while(Duration::from_secs(20), || {
            answer = request.try_take();
            answer.is_some()
        });
        let view = answer.expect("an answer").expect("a view");
        let size = view.size();
        assert!(size.width > 0.0 && size.height > 0.0, "{size:?}");
    }

    pub(crate) fn a_separate_view_needs_an_application() {
        let plugin = separate_delay();
        assert!(plugin.provides_user_interface());
        let refused = plugin.request_view().try_take().expect("an answer at once");
        assert_eq!(refused.unwrap_err().kind(), ErrorKind::Refused);
        turn_while(Duration::from_secs(1), || false);
        drop(plugin);

        let main = objc2::MainThreadMarker::new().expect("the main thread");
        let _application = NSApplication::sharedApplication(main);

        println!("a request and its answer");
        let plugin = separate_delay();
        answer(&mut plugin.request_view());
        drop(plugin);

        println!("a plugin and its request dropped at once, then a turn");
        let plugin = separate_delay();
        let request = plugin.request_view();
        drop(plugin);
        drop(request);
        turn_while(Duration::from_secs(3), || false);

        println!("a plugin dropped, its request kept through a turn");
        let plugin = separate_delay();
        let mut request = plugin.request_view();
        drop(plugin);
        answer(&mut request);
        drop(request);
        turn_while(Duration::from_secs(1), || false);

        println!("a request and a plugin dropped before any turn");
        let plugin = separate_delay();
        let request = plugin.request_view();
        drop(request);
        drop(plugin);
        turn_while(Duration::from_secs(3), || false);
    }
}

fn main() {
    let arguments = libtest_mimic::Arguments::from_args();
    #[cfg(target_os = "macos")]
    let trials = vec![libtest_mimic::Trial::test(
        "a_separate_view_needs_an_application",
        || {
            macos::a_separate_view_needs_an_application();
            Ok(())
        },
    )];
    #[cfg(not(target_os = "macos"))]
    let trials = Vec::new();
    // On one thread, which is the program's main one.
    let arguments = libtest_mimic::Arguments {
        test_threads: Some(1),
        ..arguments
    };
    libtest_mimic::run(&arguments, trials).exit();
}
