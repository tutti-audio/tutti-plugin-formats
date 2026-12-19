//! Background work: an activation, a deactivation, a save and a load the app runs on a thread of its own, with
//! the plugin's progress and cancelation, and what the lease holds while a job runs.

use std::io::Cursor;

use tutti_clap::ErrorKind;
use tutti_clap::ext::background_progress::Progress;
use tutti_clap::ext::scratch_memory::ScratchPool;
use tutti_clap::ext::state_context::StateContext;
use tutti_clap::plugin::{Active, Inactive, Plugin, Processor};
use tutti_clap_test_plugin::drafts::{ext, kind, mode, op};
use tutti_clap_test_plugin::kind as base_kind;
use tutti_units::{Normalized, SampleRate, Samples};

use crate::events::block;
use crate::fixture::{EFFECT, FRAMES, INSTRUMENT, Lib, activate, capacity, host, make_with};
use crate::host_side::pack;
use crate::process::start;

fn lib() -> Lib {
    let lib = Lib::plain();
    lib.set_draft_exts(ext::ALL);
    lib
}

fn activating(
    plugin: Plugin<Inactive>,
) -> (
    Plugin<tutti_clap::plugin::Activating>,
    tutti_clap::ext::background_activation::ActivateJob,
) {
    plugin
        .activate_in_background(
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
    let mut audio = start(&mut processor, &lib);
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
    // The plugin is inactive again and can be activated the ordinary way.
    let (_plugin, _processor) = activate(error.into_inner());
}

#[test]
fn a_job_of_another_plugin_abandons_the_activation_and_its_own_job_then_calls_nothing() {
    let lib = lib();
    let host = host();
    let (first, first_job) = activating(make_with(&lib, &host, INSTRUMENT, None));
    let (_second, second_job) = activating(make_with(&lib, &host, EFFECT, None));
    let done = second_job.run();
    let error = first.finish(done).unwrap_err();
    assert_eq!(error.error().kind(), ErrorKind::InvalidInput);
    let _own = error.into_inner();
    let _ = lib.records();
    drop(first_job.run());
    assert!(
        lib.of_kind(kind::D_BG_ACTIVATE).is_empty(),
        "the abandoned job's call is closed"
    );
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
        assert_eq!(
            plugin.progress(),
            Progress {
                fraction: Some(Normalized::new(0.5).unwrap()),
                message: Some("half".into()),
            }
        );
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
        let plugin = plugin.close().unwrap_err();
        assert!(lib.of_kind(base_kind::DESTROY).is_empty());
        lib.gate(2);
        drop(runner.join().unwrap());
        drop(plugin);
    });
    lib.gate(0);
}

/// The plugin's call reports, then spins until the host says it is canceled, so it can only return after
/// the drop has canceled the job: the test reads `progress` to know the call is inside the plugin, drops
/// the plugin, and finds the plugin's call finished (canceled) before the plugin was destroyed. The limit:
/// nothing public shows the drop is already waiting, so a drop that canceled and did not wait is caught
/// by the record order, which a destroy racing the call's return could in principle still satisfy.
#[test]
fn a_drop_cancels_a_running_job_and_waits_for_its_call_before_destroying_the_plugin() {
    let lib = lib();
    let (plugin, job) = activating(make_with(&lib, &host(), INSTRUMENT, None));
    lib.set_draft_mode(mode::BG_REPORT | mode::BG_UNTIL_CANCELED);
    let runner = std::thread::spawn(move || job.run());
    while plugin.progress().fraction.is_none() {
        std::thread::yield_now();
    }
    drop(plugin);
    drop(runner.join().unwrap());
    let records = lib.records();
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
}

#[test]
fn a_scratch_reservation_inside_the_job_is_accepted_and_one_past_the_pool_is_not() {
    for (bytes, expected) in [(2048, 1), (1 << 20, 0)] {
        let lib = lib();
        let host = host().scratch(ScratchPool::new(4096, 1).unwrap());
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
    let (plugin, _processor) = activate(make_with(&lib, &host(), INSTRUMENT, None));
    let (plugin, job) = plugin.deactivate_in_background().unwrap();
    let main_hash = lib.host_call(1, op::THREAD_HASH, 0);
    let done = std::thread::scope(|s| s.spawn(move || job.run()).join().unwrap());
    let r = &lib.of_kind(kind::D_BG_DEACTIVATE)[0];
    assert_ne!(r.i[0], main_hash);
    assert_eq!(r.i[1], 0, "the app's thread is not the audio thread");
    let plugin = plugin.finish(done).unwrap();
    // Inactive again: it activates the ordinary way.
    let (_plugin, _processor) = activate(plugin);
}

#[test]
fn a_deactivation_is_refused_while_this_thread_holds_the_audio_thread_role() {
    let lib = lib();
    let (plugin, mut processor) = activate(make_with(&lib, &host(), INSTRUMENT, None));
    let audio = processor.enter().unwrap();
    let error = plugin.deactivate_in_background().unwrap_err();
    assert_eq!(error.error().kind(), ErrorKind::Busy);
    drop(audio);
    let _ = error.into_inner();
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
