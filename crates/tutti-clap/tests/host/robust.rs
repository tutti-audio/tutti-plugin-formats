//! What must hold under pressure: nothing allocated or freed on the audio thread, panics kept off it,
//! deactivation that waits for a block in flight, a role that is always given back, and one `init` per path.

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, mpsc};

use tutti_buffers::{ChannelCount, PlanesMut};
use tutti_clap::ErrorKind;
use tutti_clap::audio_buffer::{AudioBufferMut, ConstantMask};
use tutti_clap::entry::Entry;
use tutti_clap::events::EventCapacity;
use tutti_clap::events::{Event, EventBody, Midi, MidiSysex, PortIndex, RawEvent};
use tutti_clap::host::{Changed, HostExtensions, Requests};
use tutti_clap::plugin::{Active, Plugin, Processor};
use tutti_clap::process::{OutEvents, Process};
use tutti_clap_test_plugin::{LOG_TEXT, kind, mode, op};
use tutti_events::{Events, Timed};
use tutti_rt_log::{LevelFilter, channel};
use tutti_rt_scope::RealtimeScope;
use tutti_units::Samples;

use crate::alloc_count::count;
use crate::events::{at, block, event};
use crate::fixture::{FRAMES, INSTRUMENT, Lib, activate, host};
use crate::process::{Rig, rig, start, start_here};

#[test]
fn a_block_with_raw_and_sysex_input_pushed_output_a_log_and_a_request_allocates_and_frees_nothing()
{
    let lib = Lib::plain();
    let entry = lib.entry();
    let woken = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&woken);
    let host = host()
        .with_extensions(HostExtensions::TAIL)
        .with_notify(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        });
    let plugin = entry
        .plugin_factory()
        .unwrap()
        .create_plugin(&host, INSTRUMENT, None)
        .unwrap();
    let (plugin, mut processor) = activate(plugin);
    let sysex = [0xF0u8, 0x7D, 0x01, 0xF7];
    let items: Vec<Timed<Event<'_>>> = vec![
        at(
            1,
            event(EventBody::Raw(RawEvent::new(7, 99, &[1, 2, 3, 4]).unwrap())),
        ),
        at(
            2,
            event(EventBody::MidiSysex(MidiSysex::new(
                PortIndex::new(0).unwrap(),
                &sysex,
            ))),
        ),
        at(
            3,
            event(EventBody::Midi(Midi::new(
                PortIndex::new(0).unwrap(),
                [0x90, 60, 100],
            ))),
        ),
    ];
    let mut out = OutEvents::with_capacity(EventCapacity::new(16, 256));
    let quiet = mode::QUIET | mode::PUSH_OUT;
    lib.set_mode(quiet);
    let (counts, pushed, logged) = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                tutti_rt_log::set_max_level(LevelFilter::DEBUG);
                let mut audio = start(&mut processor, &lib);
                // A first block takes the thread's one-time setup out of the counted one.
                block(&mut audio, FRAMES, &items, Some(&mut out)).unwrap();
                lib.set_mode(
                    quiet
                        | mode::LOG_IN_PROCESS
                        | mode::CALLBACK_IN_PROCESS
                        | mode::TAIL_CHANGED_IN_PROCESS,
                );
                let (result, counts) = count(|| {
                    let _scope = RealtimeScope::enter();
                    let result = block(&mut audio, FRAMES, &items, Some(&mut out));
                    // A flush between blocks takes the same adapters, from the activation's scratch.
                    let flush_items = [at(
                        0,
                        event(EventBody::Midi(Midi::new(
                            PortIndex::new(0).unwrap(),
                            [0x90, 61, 90],
                        ))),
                    )];
                    audio
                        .params()
                        .unwrap()
                        .flush(
                            Events::new(&flush_items, Samples::new(8)).unwrap(),
                            &mut out,
                        )
                        .unwrap();
                    result
                });
                result.unwrap();
                let (mut tx, mut rx) = channel(8);
                tx.flush(1, 0);
                let logged = rx.try_recv().ok().and_then(|r| r.text().map(str::to_owned));
                (counts, out.len(), logged)
            })
            .join()
            .unwrap()
    });
    assert_eq!(
        (counts.allocs, counts.frees),
        (0, 0),
        "the block allocated or freed: {counts:?}"
    );
    assert_eq!(pushed, 5, "the plugin's five events were taken");
    assert_eq!(
        logged.as_deref(),
        LOG_TEXT.to_str().ok(),
        "the log call ran on the realtime path"
    );
    assert_eq!(
        woken.load(Ordering::SeqCst),
        1,
        "the request woke the app from the audio thread"
    );
    let notices = plugin.take_notices();
    assert_eq!(notices.requests, Requests::CALLBACK);
    assert_eq!(
        notices.changed,
        Changed::TAIL,
        "tail.changed from the audio thread is a level"
    );
}

thread_local! {
    static QUIET_PANICS: Cell<bool> = const { Cell::new(false) };
}

fn panicking_host() -> tutti_clap::host::Host {
    host().with_notify(|_| panic!("the app's wake panics"))
}

#[test]
fn a_panic_in_a_host_callback_during_process_is_not_freed_there_and_is_freed_by_take_notices() {
    // The hook of a panic in the audio thread stays quiet: the default one formats and allocates.
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !QUIET_PANICS.with(Cell::get) {
            default(info);
        }
    }));
    let lib = Lib::plain();
    let entry = lib.entry();
    let plugin = entry
        .plugin_factory()
        .unwrap()
        .create_plugin(&panicking_host(), INSTRUMENT, None)
        .unwrap();
    let (mut plugin, mut processor) = activate(plugin);
    let quiet = mode::QUIET;
    lib.set_mode(quiet);
    let counts = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                QUIET_PANICS.with(|q| q.set(true));
                let mut audio = start(&mut processor, &lib);
                block(&mut audio, FRAMES, &[], None).unwrap();
                lib.set_mode(quiet | mode::CALLBACK_IN_PROCESS);
                let (result, counts) = count(|| {
                    let _scope = RealtimeScope::enter();
                    block(&mut audio, FRAMES, &[], None)
                });
                result.expect("a panic in a callback does not fail the block");
                counts
            })
            .join()
            .unwrap()
    });
    // The one free allowed is the unwinder's own exception record, which `catch_unwind` releases; the
    // payload is not: `take_notices` frees it below, which it could not if the audio thread had.
    assert!(
        counts.frees <= 1,
        "more than the unwinder's record was freed on the audio thread: {counts:?}"
    );
    assert_eq!(processor.counts().panics, 1);
    assert_eq!(
        plugin.counts().panics,
        0,
        "an audio-side panic is not counted twice"
    );
    let (_, main) = count(|| plugin.take_notices());
    assert!(main.frees >= 1, "take_notices frees the payload: {main:?}");
    // The role was given back when the block ended.
    assert!(plugin.enter_on_main_thread(&mut processor).is_ok());
    assert_eq!(lib.host_call(1, op::IS_AUDIO_THREAD, 0), 0);
}

#[test]
fn the_role_is_given_back_when_process_returns_an_error() {
    let mut rig = rig(INSTRUMENT);
    {
        let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
        let error = audio
            .process(Process::<f32>::new(Samples::new(FRAMES + 1)))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
        assert_eq!(
            rig.lib.host_call(1, op::IS_AUDIO_THREAD, 0),
            1,
            "held while the guard lives"
        );
    }
    assert_eq!(rig.lib.host_call(1, op::IS_AUDIO_THREAD, 0), 0);
    assert!(rig.plugin.enter_on_main_thread(&mut rig.processor).is_ok());
}

#[test]
fn a_plugin_that_refuses_start_processing_leaves_the_host_not_processing() {
    let mut rig = rig(INSTRUMENT);
    rig.lib.set_fail_start(true);
    {
        let mut audio = rig
            .plugin
            .enter_on_main_thread(&mut rig.processor)
            .unwrap()
            .0;
        assert_eq!(
            audio.start_processing().unwrap_err().kind(),
            ErrorKind::Refused
        );
        assert!(!audio.is_processing());
        assert_eq!(
            block(&mut audio, FRAMES, &[], None),
            Err(ErrorKind::NotProcessing)
        );
    }
    assert_eq!(rig.lib.host_call(1, op::IS_AUDIO_THREAD, 0), 0);
    rig.lib.set_fail_start(false);
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
}

#[test]
fn the_output_constant_mask_is_the_plugins_answer_and_never_last_blocks() {
    let mut rig = rig(INSTRUMENT);
    rig.lib.set_mode(mode::MASK_ONCE);
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    let mut data = [0f32; 2 * FRAMES];
    let mut out = [AudioBufferMut::from(
        PlanesMut::new(&mut data, ChannelCount::STEREO).unwrap(),
    )];
    for expected in [ConstantMask::first_n(2), ConstantMask::NONE] {
        audio
            .process(Process::<f32>::new(Samples::new(FRAMES)).audio_outputs(&mut out))
            .unwrap();
        assert_eq!(out[0].constant_mask, expected);
    }
    let masks: Vec<i64> = rig
        .lib
        .of_kind(kind::BUFFER)
        .iter()
        .map(|r| r.i[4])
        .collect();
    assert_eq!(
        masks,
        [0, 0],
        "the plugin was handed 0 both times, though the buffer held 0b11"
    );
}

/// Runs `teardown` on this thread while another thread is inside a block the plugin holds on its gate. The
/// gate is released from a third thread only after a counted run of yields, so a teardown that does not wait
/// reaches the plugin's `stop_processing` while the block is still inside it, which the plugin records.
fn teardown_with_a_block_in_flight(teardown: impl FnOnce(Plugin<Active>)) -> (Lib, Processor) {
    let Rig {
        lib,
        plugin,
        mut processor,
    } = rig(INSTRUMENT);
    lib.set_mode(mode::BLOCK);
    lib.gate(0);
    let (about_tx, about_rx) = mpsc::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut audio = start(&mut processor, &lib);
            block(&mut audio, FRAMES, &[], None).unwrap();
        });
        lib.gate(1);
        let lib_ref = &lib;
        scope.spawn(move || {
            about_rx.recv().unwrap();
            for _ in 0..YIELDS_BEFORE_RELEASE {
                std::thread::yield_now();
            }
            lib_ref.gate(2);
        });
        about_tx.send(()).unwrap();
        teardown(plugin);
    });
    (lib, processor)
}

/// How often the releasing thread yields before it lets the block go: it only gives the teardown the time to
/// be waiting, so the plugin's in-flight count is what fails a teardown that does not wait.
const YIELDS_BEFORE_RELEASE: usize = 2_000;
const REPEATS: usize = 200;

#[test]
fn deactivate_waits_for_the_block_in_flight_then_stops_and_deactivates() {
    for _ in 0..REPEATS {
        let mut inactive = None;
        let (lib, mut processor) = teardown_with_a_block_in_flight(|plugin| {
            inactive = Some(plugin.deactivate().unwrap());
        });
        let records = lib.records();
        let kinds: Vec<u32> = records.iter().map(|r| r.kind).collect();
        let done = kinds.iter().position(|k| *k == kind::PROCESS_DONE).unwrap();
        let stop = kinds.iter().position(|k| *k == kind::STOP).unwrap();
        let deactivate = kinds.iter().position(|k| *k == kind::DEACTIVATE).unwrap();
        assert!(
            done < stop && stop < deactivate,
            "process returns, then stop, then deactivate: {kinds:?}"
        );
        assert_eq!(
            (records[stop].i[1], records[deactivate].i[1]),
            (0, 0),
            "no block is inside the plugin at stop or deactivate"
        );
        assert_eq!(
            records[deactivate].i[0], 0,
            "deactivate runs with no audio-thread role held"
        );
        assert_eq!(processor.enter().unwrap_err().kind(), ErrorKind::Gone);
        drop(inactive);
    }
}

#[test]
fn dropping_the_plugin_waits_for_the_block_in_flight_then_stops_deactivates_and_destroys() {
    for _ in 0..REPEATS {
        let (lib, mut processor) = teardown_with_a_block_in_flight(drop);
        let records = lib.records();
        let teardown: Vec<_> = records
            .iter()
            .filter(|r| {
                [
                    kind::PROCESS_DONE,
                    kind::STOP,
                    kind::DEACTIVATE,
                    kind::DESTROY,
                ]
                .contains(&r.kind)
            })
            .collect();
        assert_eq!(
            teardown.iter().map(|r| r.kind).collect::<Vec<_>>(),
            [
                kind::PROCESS_DONE,
                kind::STOP,
                kind::DEACTIVATE,
                kind::DESTROY
            ],
            "the block ends before anything of the teardown"
        );
        assert_eq!(
            (teardown[1].i[1], teardown[2].i[1]),
            (0, 0),
            "no block is inside the plugin at stop or deactivate"
        );
        assert_eq!(processor.enter().unwrap_err().kind(), ErrorKind::Gone);
    }
}

#[test]
fn the_role_is_busy_while_deactivate_stops_the_plugin_and_gone_from_then_on() {
    for blocked_call in [mode::BLOCK_STOP, mode::BLOCK_DEACTIVATE] {
        let Rig {
            lib,
            mut plugin,
            mut processor,
        } = rig(INSTRUMENT);
        drop(start_here(&mut plugin, &mut processor, &lib));
        lib.set_mode(blocked_call);
        lib.gate(0);
        let during = std::thread::scope(|scope| {
            let lib_ref = &lib;
            let processor = &mut processor;
            let probe = scope.spawn(move || {
                // The plugin is inside the call: stop holds the role, deactivate has released it.
                lib_ref.gate(1);
                let answer = processor.enter().err().map(|e| e.kind());
                lib_ref.gate(2);
                answer
            });
            drop(plugin.deactivate().unwrap());
            probe.join().unwrap()
        });
        let expected = if blocked_call == mode::BLOCK_STOP {
            ErrorKind::Busy
        } else {
            ErrorKind::Gone
        };
        assert_eq!(
            during,
            Some(expected),
            "while the plugin is in {blocked_call}"
        );
        assert_eq!(processor.enter().unwrap_err().kind(), ErrorKind::Gone);
    }
}

#[test]
fn concurrent_opens_of_one_path_call_init_once() {
    let lib = Lib::plain();
    let barrier = Barrier::new(8);
    let entries: Vec<Entry> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    Entry::open(&lib.path).unwrap()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(lib.counts(), (1, 0));
    drop(entries);
    assert_eq!(lib.counts(), (1, 1));
}
