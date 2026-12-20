//! A real-time host in two threads:
//! `cargo run --example realtime_host -- path/to/plugin.clap [plugin id] [restart]`.
//!
//! The main thread owns the `Plugin<Active>` and polls what the plugin asks of its host; an audio thread
//! owns the [`Processor`] and runs blocks paced like a device callback would. A parameter change travels from
//! the main thread to the audio thread through a bounded queue that was allocated before the first block, and
//! the audio thread turns it into the block's input events in a list that was allocated with the thread, so
//! no block allocates. Shutdown is the order the crate documents: the audio thread ends and gives the
//! `Processor` back through `join`, then `deactivate`, then `close`. A `RESTART` notice (or the optional
//! `restart` argument, standing for a sample-rate change) takes the same road and starts again.
//!
//! The plugin may have at most one audio input and one audio output port, which keeps the buffers on the
//! audio thread in fixed arrays. Opening a library runs its code: use only libraries you trust.
//!
//! Errors go into `Box<dyn Error + Send + Sync>`. [`Error`] does; the errors that hand a plugin back
//! (`activate`, `deactivate`, `close`) do not, because they hold the plugin, so each of those calls is
//! followed by `.map_err(|failed| failed.into_parts().1)?`, which drops the plugin and keeps the cause.

use std::error::Error as StdError;
use std::f32::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use tutti_clap::audio_buffer::{AudioBuffer, AudioBufferMut, AudioInput};
use tutti_clap::entry::Entry;
use tutti_clap::events::{Event, EventBody, EventCapacity, ParamValue};
use tutti_clap::ext::audio_ports::Direction;
use tutti_clap::host::{Host, HostExtensions, Requests};
use tutti_clap::plugin::{Active, Inactive, Plugin, Processor};
use tutti_clap::process::Process;
use tutti_clap::tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
use tutti_clap::tutti_events::{Events, Timed};
use tutti_clap::tutti_param::ParamId;
use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
use tutti_clap::tutti_units::{Frame, SampleRate, Samples};

type BoxError = Box<dyn StdError + Send + Sync>;

const BLOCK: usize = 128;
const RATE: f64 = 48_000.0;
/// Input events one block carries at most: the list's size, and what the plugin's activation reserves.
const EVENTS_PER_BLOCK: usize = 16;
/// Changes the main thread may have queued for the audio thread; one more is refused, never waited on.
const QUEUE: usize = 64;
/// The blocks the run lasts.
const BLOCKS: u64 = 300;

/// A parameter change on its way from the main thread to the audio thread.
#[derive(Clone, Copy)]
struct ParamChange {
    id: ParamId,
    value: f64,
}

/// The audio ports of the plugin, read while it is inactive: the channels of the one input and the one output.
#[derive(Clone, Copy)]
struct Shape {
    input: Option<ChannelCount>,
    output: Option<ChannelCount>,
}

impl Shape {
    fn read(plugin: &mut Plugin<Inactive>) -> Result<Self, BoxError> {
        let mut shape = Shape {
            input: None,
            output: None,
        };
        let Some(ports) = plugin.audio_ports() else {
            return Ok(shape);
        };
        for (direction, slot) in [
            (Direction::Input, &mut shape.input),
            (Direction::Output, &mut shape.output),
        ] {
            let mut found = ports.ports(direction);
            if found.len() > 1 {
                return Err("this example takes at most one port per direction".into());
            }
            if let Some(port) = found.next() {
                let count = port?.channel_count;
                *slot =
                    Some(ChannelCount::try_from(count).map_err(|_| format!("{count} channels"))?);
            }
        }
        Ok(shape)
    }
}

/// A plugin that is running: the main-thread handle, and the audio thread with what reaches it.
struct Running {
    plugin: Plugin<Active>,
    audio: JoinHandle<Result<(Processor, f32), BoxError>>,
    stop: Arc<AtomicBool>,
    changes: SyncSender<ParamChange>,
    blocks: Arc<AtomicU64>,
}

/// Activates the plugin and starts its audio thread.
fn start(plugin: Plugin<Inactive>, shape: Shape) -> Result<Running, BoxError> {
    // A refused activation hands the plugin back; this example gives it up and keeps the cause.
    let (plugin, processor) = plugin
        .activate(
            SampleRate::new(RATE).ok_or("sample rate")?,
            Samples::new(1),
            MaxBlock::new(Samples::new(BLOCK)).ok_or("block size")?,
            EventCapacity::new(EVENTS_PER_BLOCK, 256),
        )
        .map_err(|failed| failed.into_parts().1)?;
    let (changes, queue) = mpsc::sync_channel(QUEUE);
    let stop = Arc::new(AtomicBool::new(false));
    let blocks = Arc::new(AtomicU64::new(0));
    let audio = {
        let (stop, blocks) = (Arc::clone(&stop), Arc::clone(&blocks));
        thread::spawn(move || audio_thread(processor, shape, queue, &stop, &blocks))
    };
    Ok(Running {
        plugin,
        audio,
        stop,
        changes,
        blocks,
    })
}

/// Ends the audio thread, takes the `Processor` back from it and deactivates; the plugin is inactive again.
fn stop(running: Running) -> Result<(Plugin<Inactive>, f32), BoxError> {
    running.stop.store(true, Ordering::Release);
    let (processor, peak) = running
        .audio
        .join()
        .map_err(|_| "the audio thread panicked")??;
    // `deactivate` waits for no block: the audio thread has ended, so the role is free.
    let plugin = running
        .plugin
        .deactivate()
        .map_err(|failed| failed.into_parts().1)?;
    // The processor of the ended activation is dropped here, on a control thread.
    drop(processor);
    Ok((plugin, peak))
}

/// The audio thread: everything it uses is allocated before its first block.
fn audio_thread(
    mut processor: Processor,
    shape: Shape,
    changes: Receiver<ParamChange>,
    stop: &AtomicBool,
    blocks: &AtomicU64,
) -> Result<(Processor, f32), BoxError> {
    let mut input = shape
        .input
        .map(|channels| vec![0.0f32; channels.count() * BLOCK]);
    let mut output = shape
        .output
        .map(|channels| vec![0.0f32; channels.count() * BLOCK]);
    // The block's input events: filled from the queue, cleared at the start of the next block. Pushing
    // below its capacity never allocates.
    let mut events: Vec<Timed<Event>> = Vec::with_capacity(EVENTS_PER_BLOCK);
    let mut peak = 0.0f32;
    let mut block = 0u64;
    while !stop.load(Ordering::Acquire) {
        events.clear();
        while events.len() < EVENTS_PER_BLOCK {
            match changes.try_recv() {
                // A change takes effect at the start of the block. A host with timestamps puts each at its
                // frame, in order: `Events::new` refuses a list that is not sorted or leaves the block.
                Ok(change) => events.push(Timed::new(
                    Samples::new(0),
                    Event::new(EventBody::ParamValue(ParamValue::new(
                        change.id,
                        change.value,
                    ))),
                )),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        if let Some(data) = &mut input {
            for (i, sample) in data.iter_mut().enumerate() {
                let at = (block as usize * BLOCK + i % BLOCK) as f32;
                *sample = 0.5 * (TAU * 440.0 * at / RATE as f32).sin();
            }
        }
        // At most one port each way: the slot arrays live on the stack.
        let inputs = match (&input, shape.input) {
            (Some(data), Some(channels)) => Some([AudioInput::Buffer(AudioBuffer::from(
                Planes::new(data, channels)?,
            ))]),
            _ => None,
        };
        let mut outputs = match (&mut output, shape.output) {
            (Some(data), Some(channels)) => {
                Some([AudioBufferMut::from(PlanesMut::new(data, channels)?)])
            }
            _ => None,
        };
        // The role is held for this block only; a plugin being deactivated would make `enter` answer `Busy`.
        {
            let mut audio = processor.enter()?;
            if !audio.is_processing() {
                audio.start_processing()?;
            }
            audio.process(
                Process::<f32>::new(Samples::new(BLOCK))
                    .steady_time(Frame::new(block * BLOCK as u64))
                    .audio_inputs(inputs.as_ref().map_or(&[], |slots| &slots[..]))
                    .audio_outputs(outputs.as_mut().map_or(&mut [], |slots| &mut slots[..]))
                    .in_events(Events::new(&events, Samples::new(BLOCK))?),
            )?;
        }
        if let Some(data) = &output {
            peak = data
                .iter()
                .fold(peak, |peak, sample| peak.max(sample.abs()));
        }
        block += 1;
        blocks.store(block, Ordering::Release);
        // Stands for the device: the real callback is called when the device wants a block.
        thread::sleep(Duration::from_micros(1_000));
    }
    processor.enter()?.stop_processing()?;
    Ok((processor, peak))
}

fn main() -> Result<(), BoxError> {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .ok_or("usage: realtime_host <path to a .clap file> [plugin id] [restart]")?;
    let wanted = args.next().filter(|arg| arg != "restart");
    let force_restart = std::env::args().skip(2).any(|arg| arg == "restart");

    let entry = Entry::open(&path)?;
    let factory = entry.plugin_factory().ok_or("the library has no plugins")?;
    let id = match wanted {
        Some(id) => id,
        None => {
            factory
                .descriptors()
                .next()
                .ok_or("the library has no plugins")??
                .id
        }
    };

    // The wake runs on whichever thread raised a notice, the audio thread included: it only fills a slot of
    // a bounded channel, which allocates, locks and waits for nothing.
    let main_thread = MainThreadMarker::new().ok_or("not on the main thread")?;
    let (wake, woken) = mpsc::sync_channel(1);
    let host = Host::new(main_thread, "realtime-host", "0.1")?
        .with_notify(move |instance| match wake.try_send(instance) {
            Ok(()) | Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {}
        })
        .with_extensions(HostExtensions::PARAMS | HostExtensions::LATENCY);
    let mut plugin = factory.create_plugin(&host, &id, None)?;
    println!("{}", plugin.descriptor());

    let target = match plugin.params() {
        Some(params) => params.iter().next().transpose()?,
        None => None,
    };
    let mut shape = Shape::read(&mut plugin)?;
    let mut running = start(plugin, shape)?;
    let (mut restarts, mut sent, mut changes_sent) = (0u32, false, 0u32);

    while running.blocks.load(Ordering::Acquire) < BLOCKS {
        // Wait for a wake, or poll anyway after a short time: a notice raised on this thread has no wake.
        let _ = woken.recv_timeout(Duration::from_millis(5));

        // Carry one parameter change to the audio thread, once, a third of the way in.
        let now = running.blocks.load(Ordering::Acquire);
        if let (Some(info), false, true) = (&target, sent, now > BLOCKS / 3) {
            let change = ParamChange {
                id: info.id,
                value: info.max_value,
            };
            // A full queue refuses the change and gives it back: retry on the next poll.
            if running.changes.try_send(change).is_ok() {
                sent = true;
                changes_sent += 1;
            }
        }

        // What the plugin asked of its host.
        let notices = running.plugin.take_notices();
        if notices.requests.contains(Requests::CALLBACK) {
            running.plugin.on_main_thread();
        }
        running.plugin.host_events().for_each(drop);
        // `PROCESS` and `PARAMS_FLUSH` ask for a block: this host runs blocks all the time, so there is
        // nothing more to do for them.
        let restart = notices.requests.contains(Requests::RESTART)
            || (force_restart && restarts == 0 && now > BLOCKS / 2);
        if restart {
            // The typestate road: end the audio thread, deactivate, re-read the ports, activate, start.
            let (mut inactive, _) = stop(running)?;
            shape = Shape::read(&mut inactive)?;
            running = start(inactive, shape)?;
            restarts += 1;
        }
    }

    let (plugin, peak) = stop(running)?;
    plugin.close().map_err(|failed| failed.into_parts().1)?;
    println!(
        "{BLOCKS} blocks, {restarts} restart(s), {changes_sent} parameter change(s) sent, peak {peak}"
    );
    Ok(())
}
