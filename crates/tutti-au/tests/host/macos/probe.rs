//! What throws when a separate unit is dropped with a view on its way, and what the system's copy
//! of a separate unit's value and state are right after a block brought a value. A probe: it
//! prints, and is not to be merged.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSArray, NSDate, NSRunLoop, NSString};
use tutti_au::tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
use tutti_au::tutti_events::{Events, Timed};
use tutti_au::tutti_units::{Frame, SampleRate, Samples};
use tutti_au::{
    AudioBufferMut, AudioUnitProcess, Component, Event, Host, Inactive, ParameterEvent, Plugin,
    Process, component_type,
};

use super::support::{apple, main_thread, turn_until};

trials!(
    probe_a_request_and_a_drop,
    probe_a_request_a_drop_and_a_turn,
    probe_a_request_a_drop_and_the_request_kept_through_a_turn,
    probe_a_request_and_its_answer,
    probe_a_plugin_dropped_alone,
    probe_a_value_a_block_brings_read_at_once,
);

type Preprocessor = unsafe extern "C" fn(*mut AnyObject) -> *mut AnyObject;

#[link(name = "objc", kind = "dylib")]
unsafe extern "C" {
    fn objc_setExceptionPreprocessor(preprocessor: Preprocessor) -> *const c_void;
}

/// Prints what is thrown, and where from, before it goes on its way.
unsafe extern "C" fn print_exception(exception: *mut AnyObject) -> *mut AnyObject {
    // SAFETY: the runtime passes the object that is thrown, which Apple's code makes an
    // `NSException`.
    unsafe {
        let name: Retained<NSString> = msg_send![&*exception, name];
        let reason: Option<Retained<NSString>> = msg_send![&*exception, reason];
        eprintln!("THROWN {name}: {reason:?}");
    }
    // SAFETY: a class method that gives the calling thread's stack as strings.
    let stack: Retained<NSArray<NSString>> =
        unsafe { msg_send![class!(NSThread), callStackSymbols] };
    for line in &stack {
        eprintln!("  {line}");
    }
    exception
}

fn say(step: &str) {
    eprintln!("STEP {step}");
}

fn turn(milliseconds: u64) {
    let until = Instant::now() + Duration::from_millis(milliseconds);
    while Instant::now() < until {
        let soon = NSDate::dateWithTimeIntervalSinceNow(0.01);
        NSRunLoop::mainRunLoop().runUntilDate(&soon);
    }
}

fn delay(process: AudioUnitProcess) -> Plugin<Inactive> {
    // SAFETY: the function has the type the runtime calls, and gives back what it is given.
    unsafe { objc_setExceptionPreprocessor(print_exception) };
    let id = apple(component_type::EFFECT, *b"dely");
    let component = Component::find(id).expect("the system's delay");
    let mut instantiation = component.instantiate_in(&Host::new(main_thread()), process);
    let mut answer = None;
    turn_until("the system did not answer", || {
        answer = instantiation.try_take();
        answer.is_some()
    });
    let plugin = answer.expect("an answer").expect("the delay loads");
    say(&format!(
        "loaded, in this process: {}",
        plugin.is_loaded_in_process()
    ));
    plugin
}

fn probe_a_request_and_a_drop() {
    let plugin = delay(AudioUnitProcess::Separate);
    say("has a view?");
    let has = plugin.provides_user_interface();
    say(&format!("{has}; request the view"));
    let mut request = plugin.request_view();
    say("drop the plugin");
    drop(plugin);
    say("ask the request");
    let answer = request.try_take().map(|view| view.map(drop));
    say(&format!("{answer:?}; drop the request"));
    drop(request);
    say("end");
}

fn probe_a_request_a_drop_and_a_turn() {
    let plugin = delay(AudioUnitProcess::Separate);
    say("request the view");
    let request = plugin.request_view();
    say("drop the plugin");
    drop(plugin);
    say("drop the request");
    drop(request);
    say("turn the loop");
    turn(3000);
    say("end");
}

fn probe_a_request_a_drop_and_the_request_kept_through_a_turn() {
    let plugin = delay(AudioUnitProcess::Separate);
    say("request the view");
    let mut request = plugin.request_view();
    say("drop the plugin");
    drop(plugin);
    say("turn the loop");
    turn(3000);
    let answer = request.try_take().map(|view| view.map(drop));
    say(&format!("answered {answer:?}; drop the request"));
    drop(request);
    say("turn the loop again");
    turn(1000);
    say("end");
}

fn probe_a_request_and_its_answer() {
    let plugin = delay(AudioUnitProcess::Separate);
    say("request the view");
    let mut request = plugin.request_view();
    let mut view = None;
    turn_until("no view", || {
        view = request.try_take();
        view.is_some()
    });
    say("answered; drop the view");
    drop(view);
    say("drop the plugin");
    drop(plugin);
    turn(1000);
    say("end");
}

fn probe_a_plugin_dropped_alone() {
    let plugin = delay(AudioUnitProcess::Separate);
    say("has a view?");
    let has = plugin.provides_user_interface();
    say(&format!("{has}; drop the plugin"));
    drop(plugin);
    say("end");
}

fn probe_a_value_a_block_brings_read_at_once() {
    for process in [AudioUnitProcess::SystemDefault, AudioUnitProcess::Separate] {
        let plugin = delay(process);
        let mix = plugin
            .parameters()
            .into_iter()
            .find(|parameter| parameter.key_path() == "global.0")
            .expect("the mix");
        let rate = SampleRate::new(48_000.0).expect("a rate");
        let largest = MaxBlock::new(Samples::new(512)).expect("a block");
        let (plugin, mut processor) = plugin.activate(rate, largest).expect("it activates");
        let before = plugin.full_state().expect("a state");
        let events = [Timed::new(
            Samples::new(10),
            Event::from(ParameterEvent {
                address: mix.address(),
                value: 75.0,
                ramp: Samples::ZERO,
            }),
        )];
        let input = [0.0; 2 * 512];
        let mut output = [0.0; 2 * 512];
        let inputs = [Planes::new(&input, ChannelCount::STEREO).unwrap()];
        let mut outputs = [AudioBufferMut::from(
            PlanesMut::new(&mut output, ChannelCount::STEREO).unwrap(),
        )];
        let block = Process::new(Samples::new(512), Frame::new(0))
            .audio_inputs(&inputs)
            .audio_outputs(&mut outputs)
            .in_events(Events::new(&events, Samples::new(512)).expect("of the block"));
        processor.process(block).expect("it renders");
        let at_once = mix.value();
        let state_at_once = plugin.full_state().expect("a state");
        let after_state = mix.value();
        let mut seen = Vec::new();
        for milliseconds in [0, 1, 10, 100, 500] {
            turn(milliseconds);
            seen.push((milliseconds, mix.value()));
        }
        let state_later = plugin.full_state().expect("a state");
        say(&format!(
            "{process:?}: reads {at_once} at once, {after_state} after a state was asked, then \
             {seen:?}; edits {:?}; state at once is the one before the block: {}, is the later \
             one: {}; the later one is the one before: {}",
            plugin.take_edits(),
            state_at_once == before,
            state_at_once == state_later,
            state_later == before,
        ));
    }
}
