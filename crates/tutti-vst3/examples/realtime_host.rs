//! A plugin on a thread of its own, the way a host with an audio device runs it:
//! `cargo run --example realtime_host -- path/to/Plugin.vst3 [class name] [seconds]`.
//!
//! The main thread opens the module, creates, sets up and activates the plugin, then moves the [`Processor`]
//! to a thread that stands in for the device's callback: it takes the audio-thread role once, processes
//! blocks paced by the clock, and never allocates or waits for the main thread. The main thread keeps the
//! [`Plugin`]: it sleeps until the plugin's `notify` closure wakes it, then reads what the plugin asked of the
//! host (notices, edits, host events). Opening a module runs its code: use only modules you trust.

use std::error::Error;
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use tutti_vst3::audio_buffer::{AudioBuffer, AudioBufferMut, AudioInput};
use tutti_vst3::events::EventCapacity;
use tutti_vst3::factory::Category;
use tutti_vst3::host::Host;
use tutti_vst3::module::Module;
use tutti_vst3::param_changes::ChangeCapacity;
use tutti_vst3::plugin::Processor;
use tutti_vst3::process::{Process, ProcessSetup};
use tutti_vst3::tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
use tutti_vst3::tutti_units::{SampleRate, Samples};

const BLOCK: usize = 512;
const RATE: f32 = 48_000.0;

/// What the audio thread does with the device's callback: one block after another until told to stop.
fn audio_thread(
    mut processor: Processor,
    inputs: Vec<ChannelCount>,
    outputs: Vec<ChannelCount>,
    blocks: usize,
    stop: &AtomicBool,
) -> Result<f32, Box<dyn Error>> {
    // Everything the callback needs is allocated before it starts.
    let mut input_data: Vec<Vec<f32>> = inputs
        .iter()
        .map(|c| vec![0.0; c.count() * BLOCK])
        .collect();
    let mut output_data: Vec<Vec<f32>> = outputs
        .iter()
        .map(|c| vec![0.0; c.count() * BLOCK])
        .collect();
    let mut peak = 0.0f32;
    let mut audio = processor.enter()?;
    audio.start_processing()?;
    for block in 0..blocks {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        for data in &mut input_data {
            for (i, sample) in data.iter_mut().enumerate() {
                let at = (block * BLOCK + i % BLOCK) as f32;
                *sample = 0.25 * (TAU * 220.0 * at / RATE).sin();
            }
        }
        let input_buses = input_data
            .iter()
            .zip(&inputs)
            .map(|(data, c)| {
                Ok(AudioInput::Buffer(AudioBuffer::from(Planes::new(
                    data, *c,
                )?)))
            })
            .collect::<Result<Vec<_>, Box<dyn Error>>>()?;
        let mut output_buses = output_data
            .iter_mut()
            .zip(&outputs)
            .map(|(data, c)| Ok(AudioBufferMut::from(PlanesMut::new(data, *c)?)))
            .collect::<Result<Vec<_>, Box<dyn Error>>>()?;
        audio.process(
            Process::<f32>::new(Samples::new(BLOCK))
                .audio_inputs(&input_buses)
                .audio_outputs(&mut output_buses),
        )?;
        drop(output_buses);
        for sample in output_data.iter().flatten() {
            peak = peak.max(sample.abs());
        }
        // The device's clock: one block of time per block.
        std::thread::sleep(Duration::from_secs_f32(BLOCK as f32 / RATE));
    }
    audio.stop_processing()?;
    Ok(peak)
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .ok_or("usage: realtime_host <path to a .vst3 bundle or library> [class name] [seconds]")?;
    let name = args.next();
    let seconds: f32 = args.next().map_or(Ok(2.0), |s| s.parse())?;
    let blocks = (seconds * RATE / BLOCK as f32).ceil() as usize;

    let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    let module = Module::open(main, &path)?;
    let factory = module.factory(main);
    let mut class = None;
    for info in factory.class_infos()? {
        let info = info?;
        if info.category == Category::AudioEffect && name.as_ref().is_none_or(|n| *n == info.name) {
            class = Some(info);
            break;
        }
    }
    let class = class.ok_or("the module has no such audio class")?;

    // `notify` may run on any thread the plugin raises a notice from: it only wakes the main thread.
    let woken = Arc::new((Mutex::new(false), Condvar::new()));
    let wake = Arc::clone(&woken);
    let host = Host::new(main, "realtime-host")?.with_notify(move |_| {
        let (flag, cv) = &*wake;
        if let Ok(mut flag) = flag.lock() {
            *flag = true;
            cv.notify_one();
        }
    });
    let plugin = factory.create_plugin(&class.id, &host, None)?;
    let setup = ProcessSetup::new(
        MaxBlock::new(Samples::new(BLOCK)).ok_or("block size")?,
        SampleRate::new(f64::from(RATE)).ok_or("sample rate")?,
    );
    let mut plugin = plugin.configure::<f32>(setup).map_err(|e| e.into_error())?;
    plugin.activate_default_buses()?;
    let (mut plugin, processor) = plugin
        .activate(EventCapacity::default(), ChangeCapacity::default())
        .map_err(|e| e.into_error())?;
    let layout = plugin.bus_layout().clone();
    let buses = |masks: &[tutti_vst3::id::SpeakerMask], active: &[bool]| {
        masks
            .iter()
            .zip(active)
            .filter(|(_, on)| **on)
            .map(|(mask, _)| ChannelCount::try_from(mask.channel_count() as usize))
            .collect::<Result<Vec<_>, _>>()
    };
    let inputs = buses(&layout.audio_inputs, &layout.active_inputs)?;
    let outputs = buses(&layout.audio_outputs, &layout.active_outputs)?;
    println!("{} running for {seconds} s", class.name);

    let stop = Arc::new(AtomicBool::new(false));
    let audio = {
        let stop = Arc::clone(&stop);
        std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || {
                audio_thread(processor, inputs, outputs, blocks, &stop).map_err(|e| e.to_string())
            })?
    };
    // The main thread: sleep until woken (or a short while), then read what the plugin asked for.
    while !audio.is_finished() {
        let (flag, cv) = &*woken;
        let guard = flag.lock().map_err(|_| "poisoned")?;
        let (mut guard, _) = cv
            .wait_timeout_while(guard, Duration::from_millis(50), |woken| !*woken)
            .map_err(|_| "poisoned")?;
        *guard = false;
        drop(guard);
        let notices = plugin.take_notices();
        if !notices.is_empty() {
            println!("the plugin raised {notices:?}");
        }
        for (id, value) in plugin.edits() {
            println!("edit of parameter {id}: {value}");
        }
        while let Some(event) = plugin.next_host_event() {
            println!("host event {event:?}");
        }
    }
    stop.store(true, Ordering::Relaxed);
    let peak = audio.join().map_err(|_| "the audio thread panicked")??;
    println!("peak {peak}");
    plugin.deactivate().map_err(|error| error.into_error())?;
    Ok(())
}
