//! A real-time host in two threads:
//! `cargo run --example realtime_host -- path/to/Plugin.vst3 [class name] [restart]`.
//!
//! The main thread owns the `Plugin<Active>` and polls what the plugin asks of its host; an audio thread owns
//! the [`Processor`] and runs blocks paced like a device callback would. A parameter change travels from the
//! main thread to the audio thread through a bounded queue that was allocated before the first block (the
//! app's own change, and every edit the plugin's editor made), and the audio thread turns it into the block's
//! input parameter changes in arrays that live on its stack, so no block allocates. Shutdown is the order the
//! crate documents: the audio thread ends and gives the `Processor` back through `join`, then `deactivate`,
//! then `close`. A restart request (`IO_CHANGED`, `LATENCY_CHANGED`, ...) or the optional `restart` argument,
//! standing for a sample-rate change, takes the same road and starts again.
//!
//! The plugin may have at most one active audio input bus and one active audio output bus, which keeps the
//! buffers on the audio thread in fixed arrays. Opening a module runs its code: use only modules you trust.
//!
//! Errors go into `Box<dyn Error + Send + Sync>`. [`Error`] does; the errors that hand a plugin back
//! (`configure`, `activate`, `deactivate`, `close`) do not, because they hold the plugin, so each of those
//! calls is followed by `.map_err(Error::from)?`, which drops the plugin and keeps the cause.

use std::error::Error as StdError;
use std::f32::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use tutti_vst3::Error;
use tutti_vst3::audio_buffer::{AudioBuffer, AudioBufferMut, AudioInput};
use tutti_vst3::events::EventCapacity;
use tutti_vst3::factory::Category;
use tutti_vst3::host::{Host, HostExtensions};
use tutti_vst3::module::Module;
use tutti_vst3::param_changes::{ChangeCapacity, ParamPoint, ParamQueue};
use tutti_vst3::plugin::{Active, Plugin, Processor, SetUp};
use tutti_vst3::process::{Process, ProcessSetup};
use tutti_vst3::tutti_buffers::{ChannelCount, MaxBlock, Planes, PlanesMut};
use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
use tutti_vst3::tutti_units::{Normalized, ParamId, SampleRate, Samples};

type BoxError = Box<dyn StdError + Send + Sync>;

const BLOCK: usize = 128;
const RATE: f64 = 48_000.0;
/// Parameters one block may change: the lists' size, and what the plugin's activation reserves.
const CHANGES_PER_BLOCK: usize = 8;
/// Changes the main thread may have queued for the audio thread; one more is refused, never waited on.
const QUEUE: usize = 64;
/// The blocks the run lasts.
const BLOCKS: u64 = 300;

/// A parameter change on its way from the main thread to the audio thread.
#[derive(Clone, Copy)]
struct ParamChange {
    id: ParamId,
    value: Normalized,
}

/// The active audio buses of the plugin: the channels of the one input and the one output.
#[derive(Clone, Copy)]
struct Shape {
    input: Option<ChannelCount>,
    output: Option<ChannelCount>,
}

impl Shape {
    /// Reads the layout the activation took.
    fn read(plugin: &Plugin<Active>) -> Result<Self, BoxError> {
        let layout = plugin.bus_layout();
        let one = |masks: &[tutti_vst3::id::SpeakerMask], active: &[bool]| {
            let mut found = masks.iter().zip(active).filter(|(_, on)| **on);
            let first = found.next().map(|(mask, _)| mask.channel_count() as usize);
            if found.next().is_some() {
                return Err(BoxError::from(
                    "this example takes at most one active bus per direction",
                ));
            }
            first
                .map(|count| ChannelCount::try_from(count).map_err(|_| format!("{count} channels")))
                .transpose()
                .map_err(BoxError::from)
        };
        Ok(Shape {
            input: one(&layout.audio_inputs, &layout.active_inputs)?,
            output: one(&layout.audio_outputs, &layout.active_outputs)?,
        })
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
fn start(plugin: Plugin<SetUp>) -> Result<Running, BoxError> {
    // A refused activation hands the plugin back; this example gives it up and keeps the cause.
    let (plugin, processor) = plugin
        .activate(
            EventCapacity::default(),
            ChangeCapacity::new(CHANGES_PER_BLOCK, 4),
        )
        .map_err(Error::from)?;
    let shape = Shape::read(&plugin)?;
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

/// Ends the audio thread, takes the `Processor` back from it and deactivates; the plugin is set up again.
fn stop(running: Running) -> Result<(Plugin<SetUp>, f32), BoxError> {
    running.stop.store(true, Ordering::Release);
    let (processor, peak) = running
        .audio
        .join()
        .map_err(|_| "the audio thread panicked")??;
    // `deactivate` waits for no block: the audio thread has ended, so the role is free. A plugin that
    // refused `setActive(false)` still comes back set up, and the refusal beside it.
    let (plugin, refusal) = running
        .plugin
        .deactivate()
        .map_err(Error::from)?
        .into_parts();
    if let Some(refusal) = refusal {
        eprintln!("the plugin refused to deactivate: {refusal}");
    }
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
    let mut peak = 0.0f32;
    let mut block = 0u64;
    while !stop.load(Ordering::Acquire) {
        // The block's changes: the last value of each parameter, one point at the start of the block. A
        // host with timestamps puts each at its frame, in order. Everything is on the stack.
        let mut drained = [None::<ParamChange>; CHANGES_PER_BLOCK];
        let mut count = 0;
        while count < CHANGES_PER_BLOCK {
            match changes.try_recv() {
                Ok(change) => {
                    let slot = drained[..count]
                        .iter()
                        .position(|seen| seen.is_some_and(|seen| seen.id == change.id))
                        .unwrap_or(count);
                    drained[slot] = Some(change);
                    count = count.max(slot + 1);
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        let mut points = [ParamPoint::new(0, Normalized::MIN); CHANGES_PER_BLOCK];
        let mut queues = [ParamQueue::new(ParamId::new(0), &[]); CHANGES_PER_BLOCK];
        for (i, change) in drained[..count].iter().flatten().enumerate() {
            points[i] = ParamPoint::new(0, change.value);
        }
        for (i, change) in drained[..count].iter().flatten().enumerate() {
            queues[i] = ParamQueue::new(change.id, &points[i..=i]);
        }

        if let Some(data) = &mut input {
            for (i, sample) in data.iter_mut().enumerate() {
                let at = (block as usize * BLOCK + i % BLOCK) as f32;
                *sample = 0.5 * (TAU * 440.0 * at / RATE as f32).sin();
            }
        }
        // At most one bus each way: the slot arrays live on the stack. A bus the plugin keeps inactive gets
        // no buffer from the app.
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
                    .audio_inputs(inputs.as_ref().map_or(&[], |slots| &slots[..]))
                    .audio_outputs(outputs.as_mut().map_or(&mut [], |slots| &mut slots[..]))
                    .in_changes(&queues[..count]),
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
    Ok((processor, peak))
}

fn main() -> Result<(), BoxError> {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .ok_or("usage: realtime_host <path to a .vst3 bundle or library> [class name] [restart]")?;
    let wanted = args.next().filter(|arg| arg != "restart");
    let force_restart = std::env::args().skip(2).any(|arg| arg == "restart");

    let main_thread = MainThreadMarker::new().ok_or("not on the main thread")?;
    let module = Module::open(main_thread, &path)?;
    let factory = module.factory(main_thread);
    let class = factory
        .class_infos()?
        .filter_map(Result::ok)
        .find(|class| {
            class.category == Category::AudioEffect
                && wanted.as_ref().is_none_or(|n| *n == class.name)
        })
        .ok_or("the module has no such audio class")?;

    // The wake runs on whichever thread raised something: it only fills a slot of a bounded channel, which
    // allocates, locks and waits for nothing.
    let (wake, woken) = mpsc::sync_channel(1);
    let host = Host::new(main_thread, "realtime-host")?
        .with_notify(move |instance| match wake.try_send(instance) {
            Ok(()) | Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {}
        })
        .offer(HostExtensions::COMPONENT_HANDLER_2 | HostExtensions::PROGRESS);
    println!("{} ({})", class.name, class.vendor);
    let plugin = factory.create_plugin(&class.id, &host, None)?;
    let setup = ProcessSetup::new(
        MaxBlock::new(Samples::new(BLOCK)).ok_or("block size")?,
        SampleRate::new(RATE).ok_or("sample rate")?,
    );
    let mut plugin: Plugin<SetUp> = plugin.configure::<f32>(setup).map_err(Error::from)?;
    plugin.activate_default_buses()?;

    // One parameter to move once, a third of the way in: the first the host may automate.
    let target = match plugin.params() {
        Some(params) => params.iter().filter_map(Result::ok).find(|info| {
            info.flags
                .contains(tutti_vst3::ext::controller::ParamFlags::CAN_AUTOMATE)
        }),
        None => None,
    };
    let mut running = start(plugin)?;
    let (mut restarts, mut sent, mut changes_sent) = (0u32, false, 0u32);

    while running.blocks.load(Ordering::Acquire) < BLOCKS {
        // Wait for a wake, or poll anyway after a short time.
        let _ = woken.recv_timeout(Duration::from_millis(5));
        let now = running.blocks.load(Ordering::Acquire);

        // The app's own change: tell the controller (so reads agree), and the processor (so it is heard).
        if let (Some(info), false, true) = (&target, sent, now > BLOCKS / 3) {
            let value = Normalized::MAX;
            if let Some(mut params) = running.plugin.params() {
                params.set_value(info.id, value)?;
            }
            // A full queue refuses the change: retry on the next poll.
            if running
                .changes
                .try_send(ParamChange { id: info.id, value })
                .is_ok()
            {
                sent = true;
                changes_sent += 1;
            }
        }

        // What the plugin asked of its host, in the order the crate documents.
        let notices = running.plugin.take_notices();
        while let Some(event) = running.plugin.next_host_event() {
            println!("host event {event:?}");
        }
        // An edit the plugin's own editor made is carried to the processor as a change of the next block.
        let edits: Vec<_> = running.plugin.edits().collect();
        for (id, value) in edits {
            if running.changes.try_send(ParamChange { id, value }).is_ok() {
                changes_sent += 1;
            }
        }
        if notices.changed.bits() != 0 {
            println!("the plugin changed {:?}", notices.changed);
        }

        let restart =
            notices.needs_reactivation() || (force_restart && restarts == 0 && now > BLOCKS / 2);
        if restart {
            // The typestate road: end the audio thread, deactivate, choose the buses again, activate, start.
            let (mut set_up, _) = stop(running)?;
            set_up.activate_default_buses()?;
            running = start(set_up)?;
            restarts += 1;
        }
    }

    let (plugin, peak) = stop(running)?;
    plugin.close().map_err(Error::from)?;
    println!(
        "{BLOCKS} blocks, {restarts} restart(s), {changes_sent} parameter change(s) sent, peak {peak}"
    );
    Ok(())
}
