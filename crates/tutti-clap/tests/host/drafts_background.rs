//! Background work: an activation, a deactivation, a save and a load the app runs on a thread of its own, with
//! the plugin's progress and cancelation, and what the lease holds while a job runs.

use std::io::Cursor;

use tutti_clap::{
    Active, ErrorKind, Inactive, Plugin, Processor, Progress, ScratchPool, StateContext, Unfinished,
};
use tutti_clap_test_plugin::drafts::{ext, kind, mode, op};
use tutti_clap_test_plugin::kind as base_kind;
use tutti_units::{Normalized, SampleRate, Samples};

use crate::events::block;
use crate::fixture::{
    EFFECT, FRAMES, Holder, INSTRUMENT, Lib, activate, capacity, host, make_with,
};
use crate::host_side::pack;
use crate::process::start_here;

fn lib() -> Lib {
    let lib = Lib::plain();
    lib.set_draft_exts(ext::ALL);
    lib
}

fn activating(
    plugin: Plugin<Inactive>,
) -> (Plugin<tutti_clap::Activating>, tutti_clap::ActivateJob) {
    plugin
        .activate_in_background::<f32>(
            SampleRate::new(48_000.0).unwrap(),
            Samples::new(1),
            tutti_buffers::MaxBlock::new(Samples::new(FRAMES)).unwrap(),
            capacity(),
        )
        .expect("activate in the background")
}

#[test]
fn the_job_runs_where_the_app_runs_it_and_finish_gives_the_active_plugin_that_processes() {
    let lib = lib();
    let plugin = make_with(&lib, &host(), INSTRUMENT, None);
    let (plugin, job) = activating(plugin);
    let main_hash = lib.host_call(1, op::THREAD_HASH, 0);
    let (done, here) = std::thread::scope(|s| {
        s.spawn(|| (job.run(), lib.host_call(1, op::THREAD_HASH, 0)))
            .join()
            .unwrap()
    });
    let records = lib.of_kind(kind::D_BG_ACTIVATE);
    assert_eq!(records.len(), 1);
    let r = &records[0];
    assert_eq!((r.i[0], r.i[1]), (1, FRAMES as i64), "min and max frames");
    assert_eq!(r.f[0], 48_000.0);
    assert_eq!(
        r.i[2], here,
        "the plugin ran on the thread that ran the job"
    );
    assert_ne!(r.i[2], main_hash);
    assert_eq!(r.i[3], 0, "not canceled when it began");
    let (mut plugin, mut processor): (Plugin<Active>, Processor) = plugin.finish(done).unwrap();
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    block(&mut audio, FRAMES, &[], None).unwrap();
    assert_eq!(lib.of_kind(base_kind::PROCESS).len(), 1);
    drop(audio);
    assert!(plugin.latency().is_some());
}

#[test]
fn a_plugin_that_refuses_comes_back_inactive_with_the_refusal() {
    let lib = lib();
    let plugin = make_with(&lib, &host(), INSTRUMENT, None);
    let (plugin, job) = activating(plugin);
    lib.set_draft_mode(mode::BG_REFUSE);
    let done = job.run();
    let error = plugin.finish(done).unwrap_err();
    assert_eq!(error.error().kind(), ErrorKind::Refused);
    assert_eq!(error.to_string(), "the job did not finish");
    // The plugin is inactive again and can be activated the ordinary way.
    let Ok(inactive) = error.into_inner() else {
        panic!("the plugin's own job failed")
    };
    let (_plugin, _processor) = activate(inactive);
}

#[test]
fn a_job_of_another_plugin_is_refused_and_the_plugin_keeps_its_own_job() {
    let lib = lib();
    let host = host();
    let (first, first_job) = activating(make_with(&lib, &host, INSTRUMENT, None));
    let (_second, second_job) = activating(make_with(&lib, &host, EFFECT, None));
    let foreign = second_job.run();
    let error = first.finish(foreign).unwrap_err();
    assert_eq!(error.error().kind(), ErrorKind::InvalidInput);
    // Unchanged, still activating: its own job is valid and finishes it.
    let (Err(first), cause) = error.into_parts() else {
        panic!("the token was another plugin's")
    };
    assert_eq!(cause.kind(), ErrorKind::InvalidInput);
    let _ = lib.records();
    let done = first_job.run();
    assert_eq!(
        lib.of_kind(kind::D_BG_ACTIVATE).len(),
        1,
        "the plugin's job still calls the plugin"
    );
    let (_first, _processor) = first.finish(done).unwrap();
}

#[test]
fn a_deactivation_token_of_another_plugin_is_refused_and_the_plugin_keeps_its_own_job() {
    let lib = lib();
    let host = host();
    let (first, _first_processor) = activate(make_with(&lib, &host, INSTRUMENT, None));
    let (second, _second_processor) = activate(make_with(&lib, &host, EFFECT, None));
    let (first, first_job) = first.deactivate_in_background().unwrap();
    let (_second, second_job) = second.deactivate_in_background().unwrap();
    let foreign = second_job.run();
    let error = first.finish(foreign).unwrap_err();
    assert_eq!(error.error().kind(), ErrorKind::InvalidInput);
    let Unfinished::WrongJob(wrong) = error else {
        panic!("the token was another plugin's")
    };
    let first = wrong.into_inner();
    let _ = lib.records();
    let done = first_job.run();
    assert_eq!(lib.of_kind(kind::D_BG_DEACTIVATE).len(), 1);
    let _inactive = first.finish(done).unwrap();
}

#[test]
fn latency_is_read_only_after_the_job_ran_and_succeeded() {
    let lib = lib();
    let (mut plugin, job) = activating(make_with(&lib, &host(), INSTRUMENT, None));
    assert!(plugin.latency().is_none(), "the job has not run");
    lib.set_draft_mode(mode::BG_BLOCK);
    lib.gate(0);
    let mut plugin = std::thread::scope(|s| {
        let runner = s.spawn(move || job.run());
        lib.gate(1);
        assert!(plugin.latency().is_none(), "the job is inside the plugin");
        lib.gate(2);
        let done = runner.join().unwrap();
        assert!(plugin.latency().is_some(), "the job ran and succeeded");
        let (active, _processor) = plugin.finish(done).unwrap();
        active
    });
    lib.gate(0);
    assert!(plugin.latency().is_some());
    // A refused activation never has a latency.
    let (mut refused, job) = activating(make_with(&lib, &host(), INSTRUMENT, None));
    lib.set_draft_mode(mode::BG_REFUSE);
    let done = job.run();
    assert!(refused.latency().is_none());
    drop(refused.finish(done));
}

#[test]
fn a_refused_activation_ends_the_scratch_reservation_it_made() {
    let lib = lib();
    let pool = ScratchPool::new(4096, 1).unwrap();
    let host = host().with_scratch(pool);
    let (plugin, job) = activating(make_with(&lib, &host, INSTRUMENT, None));
    lib.set_draft_mode(mode::RESERVE_ON_ACTIVATE | mode::BG_REFUSE);
    lib.set_draft_arg(0, 1000);
    let done = job.run();
    assert_eq!(
        lib.of_kind(kind::D_BG_ACTIVATE)[0].i[4],
        1,
        "the reservation was accepted"
    );
    let Unfinished::Failed(failed) = plugin.finish(done).unwrap_err() else {
        panic!("the plugin refused")
    };
    // The next activation makes no reservation: access in `process` is null.
    lib.set_draft_mode(mode::ACCESS_IN_PROCESS);
    let (mut plugin, mut processor) = activate(failed.into_inner());
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    block(&mut audio, FRAMES, &[], None).unwrap();
    assert_eq!(lib.of_kind(kind::D_SCRATCH)[0].i[0], 0);
}

#[test]
fn a_close_that_cannot_finish_cancels_and_closes_nothing() {
    let lib = lib();
    let (mut plugin, _processor) = activate(make_with(&lib, &host(), INSTRUMENT, None));
    // A background save is inside the plugin and holds its lease for its whole call; the deactivation, which
    // `close` would cancel first, has not run.
    let save = plugin
        .save_in_background(Vec::new(), StateContext::ForProject)
        .unwrap();
    let (plugin, job) = plugin.deactivate_in_background().unwrap();
    lib.set_draft_mode(mode::BG_BLOCK);
    lib.gate(0);
    std::thread::scope(|s| {
        let runner = s.spawn(move || save.run());
        lib.gate(1);
        let plugin = plugin.close().unwrap_err().into_inner();
        // Nothing was canceled or closed: the deactivation still runs and calls the plugin.
        lib.gate(2);
        let (_writer, result) = runner.join().unwrap();
        result.unwrap();
        let _ = lib.records();
        let done = job.run();
        assert_eq!(
            lib.of_kind(kind::D_BG_DEACTIVATE).len(),
            1,
            "its job was not closed"
        );
        let _inactive = plugin.finish(done).unwrap();
    });
    lib.gate(0);
}

#[test]
fn a_deactivating_plugin_is_given_back_by_close_while_another_thread_holds_its_role() {
    let lib = lib();
    let (plugin, processor) = activate(make_with(&lib, &host(), INSTRUMENT, None));
    let (plugin, job) = plugin.deactivate_in_background().unwrap();
    // Another thread holds the role; the job (not run) would wait for it, so a close must not.
    let holder = Holder::hold(processor);
    let plugin = plugin.close().unwrap_err().into_inner();
    let _processor = holder.release();
    let done = job.run();
    let _ = plugin.finish(done).unwrap();
}

#[test]
fn a_cancelation_is_not_seen_on_the_audio_thread() {
    let lib = lib();
    let (mut plugin, mut processor) = activate(make_with(&lib, &host(), INSTRUMENT, None));
    let job = plugin
        .save_in_background(Vec::new(), StateContext::ForProject)
        .unwrap();
    lib.set_draft_mode(mode::BG_REPORT | mode::BG_BLOCK);
    lib.gate(0);
    std::thread::scope(|s| {
        let runner = s.spawn(move || job.run());
        lib.gate(1);
        plugin.cancel_state();
        assert_eq!(
            lib.host_call(1, op::BG_IS_CANCELED, 0),
            1,
            "the main thread sees it"
        );
        let audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
        assert_eq!(
            lib.host_call(1, op::BG_IS_CANCELED, 0),
            0,
            "the audio thread is refused: no lookup, no lock"
        );
        drop(audio);
        lib.gate(2);
        runner.join().unwrap().1.unwrap();
    });
    lib.gate(0);
}

#[test]
fn a_job_that_runs_after_its_plugin_was_closed_never_calls_the_plugin() {
    let lib = lib();
    let (plugin, job) = activating(make_with(&lib, &host(), INSTRUMENT, None));
    plugin.close().unwrap();
    let _ = lib.records();
    drop(job.run());
    assert!(lib.of_kind(kind::D_BG_ACTIVATE).is_empty());
}

#[test]
fn a_progress_outside_zero_to_one_or_not_a_number_is_dropped_and_never_clamped() {
    let cases = [
        (f64::NAN, None),
        (f64::INFINITY, None),
        (f64::NEG_INFINITY, None),
        (1.5, None),
        (-0.1, None),
        (1.0 + f64::EPSILON, None),
        (-0.0, Some(0.0)),
        (0.0, Some(0.0)),
        (0.25, Some(0.25)),
        (1.0, Some(1.0)),
    ];
    for (reported, expected) in cases {
        let lib = lib();
        let (plugin, job) = activating(make_with(&lib, &host(), INSTRUMENT, None));
        lib.set_draft_arg(2, reported.to_bits() as i64);
        lib.set_draft_mode(mode::BG_REPORT_ARG | mode::BG_BLOCK);
        lib.gate(0);
        let done = std::thread::scope(|s| {
            let runner = s.spawn(move || job.run());
            lib.gate(1);
            let progress = plugin.progress();
            assert_eq!(
                progress.fraction.map(Normalized::get),
                expected,
                "reported {reported}"
            );
            assert_eq!(
                progress.message.as_deref(),
                Some("arg"),
                "the message is kept whatever the fraction"
            );
            lib.gate(2);
            runner.join().unwrap()
        });
        lib.gate(0);
        let (_plugin, _processor) = plugin.finish(done).unwrap();
    }
}

#[test]
fn progress_and_cancelation_reach_the_plugin_while_the_job_runs() {
    let lib = lib();
    let (plugin, job) = activating(make_with(&lib, &host(), INSTRUMENT, None));
    assert_eq!(plugin.progress(), Progress::default());
    lib.set_draft_mode(mode::BG_REPORT | mode::BG_BLOCK | mode::BG_UNTIL_CANCELED);
    lib.gate(0);
    let done = std::thread::scope(|s| {
        let runner = s.spawn(move || job.run());
        // The plugin reported, and waits on the gate before it looks at the cancelation.
        lib.gate(1);
        let progress = plugin.progress();
        assert_eq!(progress.fraction, Some(Normalized::new(0.5).unwrap()));
        assert_eq!(progress.message.as_deref(), Some("half"));
        plugin.cancel();
        lib.gate(2);
        runner.join().unwrap()
    });
    lib.gate(0);
    let r = &lib.of_kind(kind::D_BG_ACTIVATE)[0];
    assert_eq!(
        (r.i[3], r.i[5]),
        (0, 1),
        "not canceled at the start, canceled at the end"
    );
    let (_plugin, _processor) = plugin.finish(done).unwrap();
}

/// A bound on waiting for the job to report, far past what a started thread needs: it guards a hang only.
const YIELD_LIMIT: u32 = 100_000_000;
/// How long the helper lets the drop run before the call is released: the drop that did not wait would
/// have destroyed the plugin by then, which `destroy` records.
const DROP_WINDOW_YIELDS: u32 = 10_000;

#[test]
fn close_gives_the_plugin_back_while_a_job_runs() {
    let lib = lib();
    let (plugin, job) = activating(make_with(&lib, &host(), INSTRUMENT, None));
    lib.set_draft_mode(mode::BG_BLOCK);
    lib.gate(0);
    std::thread::scope(|s| {
        let runner = s.spawn(move || job.run());
        lib.gate(1);
        // The job is inside the plugin: close does not wait, it gives the plugin back.
        let plugin = plugin.close().unwrap_err().into_inner();
        assert!(lib.of_kind(base_kind::DESTROY).is_empty());
        lib.gate(2);
        drop(runner.join().unwrap());
        drop(plugin);
    });
    lib.gate(0);
}

/// The plugin's call spins until the host says it is canceled, then blocks on a gate. The test drops the
/// plugin; a helper thread waits until the call is at the gate (so the drop has canceled the job), lets the
/// drop run for a bounded number of `yield_now`s (a drop that did not wait would destroy the plugin now), and
/// then releases the call. The plugin's `destroy` records whether the call was still inside it: it must
/// find the call finished.
#[test]
fn a_drop_cancels_a_running_job_and_waits_for_its_call_before_destroying_the_plugin() {
    let lib = lib();
    let (plugin, job) = activating(make_with(&lib, &host(), INSTRUMENT, None));
    lib.set_draft_mode(mode::BG_REPORT | mode::BG_UNTIL_CANCELED | mode::BG_TAIL_GATE);
    lib.gate(0);
    let runner = std::thread::spawn(move || job.run());
    // The job reports once it is inside the plugin; a generous count of yields guards a job that never does.
    for attempt in 0.. {
        if plugin.progress().fraction.is_some() {
            break;
        }
        assert!(attempt < YIELD_LIMIT, "the job never reported progress");
        std::thread::yield_now();
    }
    std::thread::scope(|s| {
        s.spawn(|| {
            // The call passed the cancelation loop: the drop has canceled the job.
            lib.gate(1);
            for _ in 0..DROP_WINDOW_YIELDS {
                std::thread::yield_now();
            }
            lib.gate(2);
        });
        drop(plugin);
    });
    drop(runner.join().unwrap());
    let records = lib.records();
    let in_call = records
        .iter()
        .find(|r| r.kind == kind::D_DESTROY_IN_CALL)
        .expect("the plugin was destroyed");
    assert_eq!(
        in_call.i[0], 0,
        "destroy ran while the job's call was still inside the plugin"
    );
    let order: Vec<u32> = records
        .iter()
        .map(|r| r.kind)
        .filter(|k| *k == kind::D_BG_ACTIVATE || *k == base_kind::DESTROY)
        .collect();
    assert_eq!(order, [kind::D_BG_ACTIVATE, base_kind::DESTROY]);
    let call = records
        .iter()
        .find(|r| r.kind == kind::D_BG_ACTIVATE)
        .unwrap();
    assert_eq!(call.i[5], 1, "the drop canceled the job");
    lib.gate(0);
}

#[test]
fn a_scratch_reservation_inside_the_job_is_accepted_and_one_past_the_pool_is_not() {
    for (bytes, expected) in [(2048, 1), (1 << 20, 0)] {
        let lib = lib();
        let host = host().with_scratch(ScratchPool::new(4096, 1).unwrap());
        let (plugin, job) = activating(make_with(&lib, &host, INSTRUMENT, None));
        lib.set_draft_mode(mode::RESERVE_ON_ACTIVATE);
        lib.set_draft_arg(0, bytes);
        let done = std::thread::scope(|s| s.spawn(move || job.run()).join().unwrap());
        assert_eq!(
            lib.of_kind(kind::D_BG_ACTIVATE)[0].i[4],
            expected,
            "{bytes}"
        );
        let _ = plugin.finish(done).unwrap();
    }
}

#[test]
fn a_deactivation_runs_on_the_apps_thread_and_finish_gives_the_inactive_plugin() {
    let lib = lib();
    let host = host().with_scratch(ScratchPool::new(64, 1).unwrap());
    let (plugin, processor) = activate(make_with(&lib, &host, INSTRUMENT, None));
    let (plugin, job) = plugin.deactivate_in_background().unwrap();
    let main_hash = lib.host_call(1, op::THREAD_HASH, 0);
    let done = std::thread::scope(|s| s.spawn(move || job.run()).join().unwrap());
    let r = &lib.of_kind(kind::D_BG_DEACTIVATE)[0];
    assert_ne!(r.i[0], main_hash);
    assert_eq!(r.i[1], 0, "the app's thread is not the audio thread");
    let plugin = plugin.finish(done).unwrap();
    // The ended activation's counts are final: a scratch access outside any call is no processor's.
    assert_eq!(lib.host_call(1, op::SCRATCH_ACCESS, 0), 0);
    assert_eq!(processor.counts().wrong_thread_calls, 0);
    // Inactive again: it activates the ordinary way.
    let (_plugin, _processor) = activate(plugin);
}

#[test]
fn a_deactivation_is_refused_after_this_thread_forgot_its_audio_thread() {
    // `enter_on_main_thread`'s `AudioThread` borrows the plugin, so the call cannot be written while it lives; a
    // forgotten one keeps the role, and the call answers `Busy` instead of waiting for it.
    let lib = lib();
    let (mut plugin, mut processor) = activate(make_with(&lib, &host(), INSTRUMENT, None));
    std::mem::forget(plugin.enter_on_main_thread(&mut processor).unwrap().0);
    let error = plugin.deactivate_in_background().unwrap_err();
    assert_eq!(error.error().kind(), ErrorKind::Busy);
    // The role is held for good: the plugin is neither dropped nor closed here.
    std::mem::forget(error);
    std::mem::forget(processor);
}

fn saved(lib: &Lib, plugin: &mut Plugin<Inactive>, context: StateContext) -> Vec<u8> {
    let job = plugin.save_in_background(Vec::new(), context).unwrap();
    let (writer, result) = std::thread::scope(|s| s.spawn(move || job.run()).join().unwrap());
    result.unwrap();
    let r = lib.of_kind(kind::D_BG_SAVE);
    assert_eq!((r[0].i[0], r[0].i[1]), (i64::from(u32::from(context)), 4));
    writer
}

#[test]
fn a_background_save_writes_what_the_plugin_wrote_and_a_load_reads_it_back() {
    let lib = lib();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    let bytes = saved(&lib, &mut plugin, StateContext::ForProject);
    assert_eq!(bytes, b"bgst");
    let job = plugin
        .load_in_background(Cursor::new(bytes), StateContext::ForPreset)
        .unwrap();
    let (_reader, result) = std::thread::scope(|s| s.spawn(move || job.run()).join().unwrap());
    result.unwrap();
    let r = &lib.of_kind(kind::D_BG_LOAD)[0];
    assert_eq!((r.i[0], r.i[1], r.i[3]), (1, 4, pack(b"bgst")));
}

#[test]
fn a_state_job_holds_the_state_until_it_is_run_or_dropped() {
    let lib = lib();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    let job = plugin
        .save_in_background(Vec::new(), StateContext::ForProject)
        .unwrap();
    let busy = |plugin: &mut Plugin<Inactive>| {
        let mut sink = Vec::new();
        let main = plugin.state().unwrap().save(&mut sink).unwrap_err().kind();
        let context = plugin
            .state_context()
            .unwrap()
            .save(&mut sink, StateContext::ForProject)
            .unwrap_err()
            .kind();
        let second = plugin
            .load_in_background(Cursor::new(Vec::new()), StateContext::ForProject)
            .unwrap_err()
            .kind();
        [main, context, second]
    };
    assert_eq!(busy(&mut plugin), [ErrorKind::Busy; 3]);
    // Dropped unrun: the slot is free and the plugin was never called.
    drop(job);
    assert!(lib.of_kind(kind::D_BG_SAVE).is_empty());
    let mut sink = Vec::new();
    plugin.state().unwrap().save(&mut sink).unwrap();
    // Run: free again afterwards.
    let job = plugin
        .save_in_background(Vec::new(), StateContext::ForProject)
        .unwrap();
    assert_eq!(busy(&mut plugin), [ErrorKind::Busy; 3]);
    let _ = std::thread::scope(|s| s.spawn(move || job.run()).join().unwrap());
    plugin.state().unwrap().save(&mut sink).unwrap();
}

#[test]
fn a_state_jobs_progress_and_cancelation_are_the_plugins_to_read() {
    let lib = lib();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    assert_eq!(plugin.state_progress(), Progress::default());
    let job = plugin
        .save_in_background(Vec::new(), StateContext::ForProject)
        .unwrap();
    lib.set_draft_mode(mode::BG_REPORT | mode::BG_BLOCK);
    lib.gate(0);
    std::thread::scope(|s| {
        let runner = s.spawn(move || job.run());
        lib.gate(1);
        assert_eq!(plugin.state_progress().message.as_deref(), Some("half"));
        plugin.cancel_state();
        assert_eq!(
            lib.host_call(1, op::BG_IS_CANCELED, 0),
            1,
            "asked off the job's thread: the running state job answers"
        );
        lib.gate(2);
        let (_writer, result) = runner.join().unwrap();
        result.unwrap();
    });
    lib.gate(0);
}
