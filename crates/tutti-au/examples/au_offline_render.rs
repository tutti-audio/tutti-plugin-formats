//! Runs a sine wave through a unit without an audio device:
//! `cargo run --example au_offline_render -- aufx dely appl [blocks]`.
//!
//! The three codes are those that `au_list_plugins` prints. The program feeds a 440 Hz tone into
//! every channel of every input, at 48 kHz, and prints the loudest sample that comes out. It
//! renders `blocks` blocks of 256 frames (200 unless you say otherwise), as fast as it can: the
//! unit is told that it renders offline.
//!
//! An instrument has no input and gets no notes here, so its peak is what it plays unprompted
//! (often 0).

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "macos")]
    offline::render()?;
    Ok(())
}

#[cfg(target_os = "macos")]
mod offline {
    use std::error::Error;
    use std::f32::consts::TAU;

    use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
    use tutti_au::tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
    use tutti_au::tutti_rt_main_thread::MainThreadMarker;
    use tutti_au::tutti_units::{Frame, SampleRate, Samples};
    use tutti_au::{AudioBufferMut, Component, ComponentId, Host, Process};

    const BLOCK: usize = 256;
    const RATE: f64 = 48_000.0;

    pub(crate) fn render() -> Result<(), Box<dyn Error>> {
        let mut args = std::env::args().skip(1);
        let mut code = || {
            args.next()
                .ok_or("usage: au_offline_render <type> <subtype> <manufacturer> [blocks]")
        };
        let id = ComponentId {
            kind: code()?.parse()?,
            subtype: code()?.parse()?,
            manufacturer: code()?.parse()?,
        };
        let blocks: usize = args.next().map_or(Ok(200), |blocks| blocks.parse())?;

        let main = MainThreadMarker::new().ok_or("not on the main thread")?;
        let component = Component::find(id).ok_or("the system has no such unit")?;
        let mut instantiation = component.instantiate(&Host::new(main));
        let mut plugin = loop {
            match instantiation.try_take() {
                Some(plugin) => break plugin?,
                // The system may answer on this thread, from its run loop.
                None => {
                    // SAFETY: the mode is one of the system's constants.
                    let mode = unsafe { kCFRunLoopDefaultMode };
                    CFRunLoop::run_in_mode(mode, 0.01, true);
                }
            }
        };
        plugin.set_rendering_offline(true);
        for mut bus in plugin.input_buses().iter() {
            bus.set_enabled(true);
        }

        let block = Samples::new(BLOCK);
        let rate = SampleRate::new(RATE).ok_or("sample rate")?;
        let max = MaxBlock::new(block).ok_or("block size")?;
        let (plugin, mut processor) = plugin.activate(rate, max)?;
        let counts = |buses: tutti_au::Buses<'_, tutti_au::Active>| -> Vec<ChannelCount> {
            buses.iter().map(|bus| bus.channels()).collect()
        };
        let inputs = counts(plugin.input_buses());
        let outputs = counts(plugin.output_buses());

        // One bus after another, each of them one channel after another.
        let mut output: Vec<_> = outputs
            .iter()
            .map(|c| vec![0.0f32; c.count() * BLOCK])
            .collect();
        let mut peak = 0.0f32;
        for index in 0..blocks {
            let start = index * BLOCK;
            let input: Vec<Vec<f32>> = inputs
                .iter()
                .map(|channels| {
                    let frames = (0..channels.count()).flat_map(|_| 0..BLOCK);
                    frames
                        .map(|i| 0.5 * (TAU * 440.0 * (start + i) as f32 / RATE as f32).sin())
                        .collect()
                })
                .collect();
            let audio_inputs = input
                .iter()
                .zip(&inputs)
                .map(|(data, &channels)| Planes::new(data, channels))
                .collect::<Result<Vec<_>, _>>()?;
            let mut audio_outputs = output
                .iter_mut()
                .zip(&outputs)
                .map(|(data, &channels)| Ok(PlanesMut::new(data, channels)?.into()))
                .collect::<Result<Vec<AudioBufferMut<'_>>, Box<dyn Error>>>()?;
            processor.process(
                Process::new(block, Frame::new(start as u64))
                    .audio_inputs(&audio_inputs)
                    .audio_outputs(&mut audio_outputs),
            )?;
            peak = output
                .iter()
                .flatten()
                .fold(peak, |peak, sample| peak.max(sample.abs()));
        }
        println!("peak {peak} over {blocks} blocks");
        Ok(())
    }
}
