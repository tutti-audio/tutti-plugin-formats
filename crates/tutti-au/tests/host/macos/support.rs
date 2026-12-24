use std::sync::mpsc;
use std::time::{Duration, Instant};

use objc2_foundation::{NSDate, NSRunLoop};
use tutti_au::tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
use tutti_au::tutti_rt_main_thread::MainThreadMarker;
use tutti_au::tutti_units::{Frame, SampleRate, Samples};
use tutti_au::{
    Active, AudioBufferMut, Component, ComponentId, Error, FourCc, Host, Inactive, InstanceId,
    Plugin, Process, Processor, component_type,
};
use tutti_au_test_plugin::{MANUFACTURER, Variant, register};

pub(crate) const FRAMES: usize = 64;

pub(crate) fn main_thread() -> MainThreadMarker {
    MainThreadMarker::new().expect("the tests run on the main thread")
}

pub(crate) fn id_of(variant: Variant) -> ComponentId {
    ComponentId {
        kind: component_type::EFFECT,
        subtype: FourCc::new(variant.subtype()),
        manufacturer: FourCc::new(MANUFACTURER),
    }
}

pub(crate) fn test_unit(codes: ([u8; 4], [u8; 4])) -> Plugin<Inactive> {
    test_unit_with_wakes(codes).0
}

pub(crate) fn test_unit_with_wakes(
    (kind, subtype): ([u8; 4], [u8; 4]),
) -> (Plugin<Inactive>, mpsc::Receiver<InstanceId>) {
    register();
    let (plugin, woken) = instantiate_with_wakes(ComponentId {
        kind: FourCc::new(kind),
        subtype: FourCc::new(subtype),
        manufacturer: FourCc::new(MANUFACTURER),
    });
    (plugin.expect("a test unit"), woken)
}

pub(crate) fn apple(kind: FourCc, subtype: [u8; 4]) -> ComponentId {
    ComponentId {
        kind,
        subtype: FourCc::new(subtype),
        manufacturer: FourCc::new(*b"appl"),
    }
}

pub(crate) fn instantiate(id: ComponentId) -> Result<Plugin<Inactive>, Error> {
    instantiate_with_wakes(id).0
}

/// The plugin, and every wake its host gets after it is ready.
pub(crate) fn instantiate_with_wakes(
    id: ComponentId,
) -> (Result<Plugin<Inactive>, Error>, mpsc::Receiver<InstanceId>) {
    let (wake, woken) = mpsc::channel();
    let host = Host::new(main_thread()).with_notify(move |id| {
        let _ = wake.send(id);
    });
    let component = Component::find(id).expect("the unit is registered");
    let mut instantiation = component.instantiate(&host);
    let ready = woken
        .recv_timeout(Duration::from_secs(20))
        .expect("the system answers");
    assert_eq!(ready, instantiation.id());
    let answer = instantiation.try_take().expect("an answer after the wake");
    assert!(
        instantiation.try_take().is_none(),
        "the answer is given once"
    );
    (answer, woken)
}

pub(crate) fn load(variant: Variant) -> Plugin<Inactive> {
    register();
    let plugin = instantiate(id_of(variant)).expect("a test unit");
    enable_inputs(&plugin);
    plugin
}

pub(crate) fn enable_inputs(plugin: &Plugin<Inactive>) {
    for mut bus in plugin.input_buses().iter() {
        bus.set_enabled(true);
    }
}

pub(crate) fn activate(plugin: Plugin<Inactive>) -> (Plugin<Active>, Processor) {
    let rate = SampleRate::new(48_000.0).unwrap();
    let max = MaxBlock::new(Samples::new(FRAMES)).unwrap();
    plugin.activate(rate, max).expect("the unit activates")
}

/// Two channels of `frames`: the first counts up from `first`, the second down.
pub(crate) fn ramp(first: f32, frames: usize) -> Vec<f32> {
    let up = (0..frames).map(|i| first + i as f32);
    up.clone().chain(up.map(|sample| -sample)).collect()
}

/// Renders one block of the test unit's two inputs and gives its two outputs.
pub(crate) fn render(
    processor: &mut Processor,
    inputs: [Option<&[f32]>; 2],
    frames: usize,
) -> Result<[(Vec<f32>, bool); 2], Error> {
    let mut outputs = [vec![7.0; 2 * frames], vec![7.0; 2 * frames]];
    let inputs = inputs.map(|input| {
        input.map_or_else(
            || Planes::new(&[], ChannelCount::EMPTY).unwrap(),
            |input| Planes::new(input, ChannelCount::STEREO).unwrap(),
        )
    });
    let [first, second] = &mut outputs;
    let mut buffers = [first, second]
        .map(|out| AudioBufferMut::from(PlanesMut::new(out, ChannelCount::STEREO).unwrap()));
    processor.process(
        Process::new(Samples::new(frames), Frame::new(0))
            .audio_inputs(&inputs)
            .audio_outputs(&mut buffers),
    )?;
    let silent = buffers.map(|buffer| buffer.silent);
    let [first, second] = outputs;
    Ok([(first, silent[0]), (second, silent[1])])
}

/// Turns the run loop until `done`.
pub(crate) fn turn_until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "{what}");
        let soon = NSDate::dateWithTimeIntervalSinceNow(0.05);
        NSRunLoop::mainRunLoop().runUntilDate(&soon);
    }
}
