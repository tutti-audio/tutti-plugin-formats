//! Runs a sine wave through a plugin without an audio device:
//! `cargo run --example offline_render -- path/to/Plugin.vst3 [class name] [blocks]`.
//!
//! It opens the module, creates the plugin (the audio-effect class named, or the first), sets it up offline at
//! 48 kHz, activates the buses the plugin flags default-active, feeds a 440 Hz sine into every active input
//! channel, processes `blocks` blocks of 256 frames (200 by default) and prints the peak of the plugin's
//! output. An instrument has no audio input and plays nothing here, so its peak is what it plays unprompted
//! (often 0). One thread is both the main thread and the audio thread, as in an offline bounce. Opening a
//! module runs its code: use only modules you trust. The blocks carry one buffer for each *active* bus, built
//! from the layout the activation read; `realtime_host` shows the same on two threads.

use std::error::Error;
use std::f32::consts::TAU;

use tutti_vst3::audio_buffer::{AudioBuffer, AudioBufferMut, AudioInput};
use tutti_vst3::events::EventCapacity;
use tutti_vst3::factory::Category;
use tutti_vst3::host::Host;
use tutti_vst3::module::Module;
use tutti_vst3::param_changes::ChangeCapacity;
use tutti_vst3::process::{Process, ProcessMode, ProcessSetup};
use tutti_vst3::tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
use tutti_vst3::tutti_units::{SampleRate, Samples};

const BLOCK: usize = 256;
const RATE: f32 = 48_000.0;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .ok_or("usage: offline_render <path to a .vst3 bundle or library> [class name] [blocks]")?;
    let name = args.next();
    let blocks: usize = args.next().map_or(Ok(200), |blocks| blocks.parse())?;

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
    println!("{} ({})", class.name, class.vendor);

    let host = Host::new(main, "offline-render")?;
    let plugin = factory.create_plugin(&class.id, &host, None)?;
    let setup = ProcessSetup::new(
        MaxBlock::new(Samples::new(BLOCK)).ok_or("block size")?,
        SampleRate::new(f64::from(RATE)).ok_or("sample rate")?,
    )
    .with_mode(ProcessMode::Offline);
    let mut plugin = plugin.configure::<f32>(setup).map_err(|e| e.into_error())?;
    plugin.activate_default_buses()?;
    let (mut plugin, mut processor) = plugin
        .activate(EventCapacity::default(), ChangeCapacity::default())
        .map_err(|e| e.into_error())?;

    // A block carries one buffer for each *active* audio bus: the layout says which, and how wide.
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
    println!(
        "{} active input bus(es), {} active output bus(es)",
        inputs.len(),
        outputs.len()
    );

    // Planar buffers: each bus's channels are one plane each, back to back.
    let mut input_data: Vec<Vec<f32>> = inputs
        .iter()
        .map(|c| vec![0.0; c.count() * BLOCK])
        .collect();
    let mut output_data: Vec<Vec<f32>> = outputs
        .iter()
        .map(|c| vec![0.0; c.count() * BLOCK])
        .collect();

    let mut peak = 0.0f32;
    {
        let mut audio = processor.enter()?;
        audio.start_processing()?;
        for block in 0..blocks {
            let start = block * BLOCK;
            for data in &mut input_data {
                for (i, sample) in data.iter_mut().enumerate() {
                    let at = (start + i % BLOCK) as f32;
                    *sample = 0.5 * (TAU * 440.0 * at / RATE).sin();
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
            // What the plugin asked of its host while it ran.
            let _ = plugin.take_notices();
            while plugin.next_host_event().is_some() {}
        }
        audio.stop_processing()?;
    }
    println!("peak {peak} over {blocks} block(s)");
    // Everything the binding refused or lost is a count, never a silent loss: see the crate's "counters".
    // Here one thread is both the main thread and the audio thread. The app's own drain above is a main-thread
    // call and is not counted; a host callback the plugin made inside `process` would be (the header puts them
    // on the UI thread), so a plugin that does shows up as a `misthreaded` count.
    println!(
        "refused blocks {:?}, refused events {:?}, host events lost {:?}, misthreaded {}",
        processor.refused_blocks().total(),
        processor.refused_events().total(),
        plugin.host_events_lost().total(),
        plugin.misthreaded()
    );
    let (plugin, refusal) = plugin
        .deactivate()
        .map_err(|error| error.into_error())?
        .into_parts();
    if let Some(refusal) = refusal {
        println!("the plugin refused to deactivate: {refusal}");
    }
    plugin.close().map_err(|error| error.into_error())?;
    Ok(())
}
