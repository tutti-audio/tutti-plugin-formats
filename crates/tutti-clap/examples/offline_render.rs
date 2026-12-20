//! Runs a sine wave through a plugin without an audio device:
//! `cargo run --example offline_render -- path/to/plugin.clap [plugin id] [blocks]`.
//!
//! It opens the library, creates the plugin (the one named, or the first), reads the plugin's audio ports,
//! activates it at 48 kHz, feeds a 440 Hz sine into every input channel, processes `blocks` blocks of 256
//! frames (200 by default) and prints the peak of the plugin's output. An instrument has no input and sends
//! no note events here, so its peak is what it plays unprompted (often 0). One thread is both the main thread and the audio
//! thread, as in an offline bounce. Opening a library runs its code: use only libraries you trust.

use std::error::Error;
use std::f32::consts::TAU;

use tutti_clap::audio_buffer::{AudioBuffer, AudioBufferMut, AudioInput};
use tutti_clap::entry::Entry;
use tutti_clap::events::EventCapacity;
use tutti_clap::ext::audio_ports::Direction;
use tutti_clap::host::{Host, HostInfo, Requests};
use tutti_clap::process::Process;
use tutti_clap::tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
use tutti_clap::tutti_units::{Frame, SampleRate, Samples};

const BLOCK: usize = 256;
const RATE: f32 = 48_000.0;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .ok_or("usage: offline_render <path to a .clap file> [plugin id] [blocks]")?;
    let id = args.next();
    let blocks: usize = args.next().map_or(Ok(200), |blocks| blocks.parse())?;

    let entry = Entry::open(&path)?;
    let factory = entry.plugin_factory().ok_or("the library has no plugins")?;
    let id = match id {
        Some(id) => id,
        None => {
            factory
                .descriptors()
                .next()
                .ok_or("the library has no plugins")??
                .id
        }
    };
    let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    let host = Host::new(main, &HostInfo::new("offline-render", "0.1"))?;
    let mut plugin = factory.create_plugin(&host, &id, None)?;
    println!("{}", plugin.descriptor());

    // The ports are read while the plugin is inactive; `process` is checked against them.
    let mut channels = |direction| -> Result<Vec<ChannelCount>, Box<dyn Error>> {
        let Some(ports) = plugin.audio_ports() else {
            return Ok(Vec::new());
        };
        ports
            .ports(direction)
            .map(|port| {
                let count = port?.channel_count;
                ChannelCount::try_from(count).map_err(|_| format!("{count} channels").into())
            })
            .collect()
    };
    let inputs = channels(Direction::Input)?;
    let outputs = channels(Direction::Output)?;
    println!(
        "{} input port(s), {} output port(s)",
        inputs.len(),
        outputs.len()
    );

    let (mut plugin, mut processor) = plugin.activate(
        SampleRate::new(f64::from(RATE)).ok_or("sample rate")?,
        Samples::new(1),
        MaxBlock::new(Samples::new(BLOCK)).ok_or("block size")?,
        EventCapacity::new(64, 4096),
    )?;

    // Planar buffers: each port's channels are one plane each, back to back.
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
        // One thread is both main and audio thread: `enter_here` borrows the plugin with the role.
        let mut audio = plugin.enter_here(&mut processor)?;
        audio.start_processing()?;
        for block in 0..blocks {
            let start = block * BLOCK;
            for data in &mut input_data {
                for (i, sample) in data.iter_mut().enumerate() {
                    let at = (start + i % BLOCK) as f32;
                    *sample = 0.5 * (TAU * 440.0 * at / RATE).sin();
                }
            }
            let input_ports = input_data
                .iter()
                .zip(&inputs)
                .map(|(data, c)| {
                    Ok(AudioInput::Buffer(AudioBuffer::from(Planes::new(
                        data, *c,
                    )?)))
                })
                .collect::<Result<Vec<_>, Box<dyn Error>>>()?;
            let mut output_ports = output_data
                .iter_mut()
                .zip(&outputs)
                .map(|(data, c)| Ok(AudioBufferMut::from(PlanesMut::new(data, *c)?)))
                .collect::<Result<Vec<_>, Box<dyn Error>>>()?;
            audio.process(
                Process::<f32>::new(Samples::new(BLOCK))
                    .steady_time(Frame::new(start as u64))
                    .audio_inputs(&input_ports)
                    .audio_outputs(&mut output_ports),
            )?;
            drop(output_ports);
            for sample in output_data.iter().flatten() {
                peak = peak.max(sample.abs());
            }
            // What the plugin asked of its host while it ran: call it back when it said so.
            if audio
                .plugin()
                .take_notices()
                .requests
                .contains(Requests::CALLBACK)
            {
                audio.plugin().on_main_thread();
            }
            while audio.plugin().next_host_event().is_some() {}
        }
        audio.stop_processing()?;
    }
    println!("peak {peak} over {blocks} block(s)");
    plugin.deactivate().map_err(|error| error.into_error())?;
    Ok(())
}
