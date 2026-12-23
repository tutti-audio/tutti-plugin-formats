//! Audio access: the app's samples reach the plug-in through readers the plug-in makes inside model calls,
//! read from any non-realtime thread.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Barrier};
use tutti_ara::tutti_buffers::ChannelCount;

use tutti_ara::{AudioSourceId, DocumentController, HostServices};

use crate::rig::*;

const SOURCE: AudioSourceId = AudioSourceId::new(1);

/// A controller whose plug-in holds a reader of each of `sources` sources (as the archive says: `width` is 1
/// for 32-bit readers, 2 for 64-bit).
fn held(
    plug: &Plug,
    ramp: &Ramp,
    sources: u32,
    width: u32,
) -> (tutti_ara::Initialized, DocumentController) {
    let init = plug.initialize();
    let mut controller = plug.controller(
        &init,
        HostServices::builder(ramp.clone())
            .with_model_updates()
            .build(),
    );
    configure(&mut controller, &format!("hold_readers {width}\n"));
    for n in 1..=sources {
        let mut edit = controller.edit().unwrap();
        let id = format!("src{n}");
        edit.create_audio_source(AudioSourceId::new(u64::from(n)), &source_properties(&id))
            .unwrap();
    }
    for n in 1..=sources {
        controller
            .enable_samples_access(AudioSourceId::new(u64::from(n)))
            .unwrap();
    }
    (init, controller)
}

/// One read through the plug-in's door: two channels of `count` samples.
fn read32(reader: usize, position: i64, count: usize) -> (bool, Vec<f32>) {
    let mut out = vec![-1.0_f32; 2 * count];
    // SAFETY: room for two channels of `count` samples.
    let ok = unsafe {
        ara_test_audio_read(
            0,
            reader,
            position,
            count as i64,
            2,
            0,
            out.as_mut_ptr().cast(),
        )
    };
    (ok == 1, out)
}

fn ramp(channel: usize, first: i64, count: usize, frames: i64) -> Vec<f32> {
    (0..count as i64)
        .map(|i| {
            let frame = first + i;
            if (0..frames).contains(&frame) {
                (1000 * channel as i64 + frame) as f32
            } else {
                0.0
            }
        })
        .collect()
}

#[test]
fn a_read_gets_the_apps_samples_and_what_is_outside_the_source_is_silence() {
    let plug = plug();
    let ramp_access = Ramp::default();
    let (_init, controller) = held(&plug, &ramp_access, 1, 1);
    let reader = unsafe { ara_test_held_reader(0) };
    assert_ne!(reader, 0, "the plug-in made its reader inside the call");

    let opened = ramp_access.opened.lock().unwrap().clone();
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].0, SOURCE);
    assert_eq!(opened[0].1.channels, ChannelCount::STEREO);
    assert_eq!(opened[0].1.sample_rate.get(), 48_000.0);
    assert_eq!(opened[0].1.frames.get(), 48_000);
    assert!(!opened[0].1.is_64_bit);

    for (position, count) in [(100, 6), (-2, 5), (47_998, 5), (-10, 4), (50_000, 3)] {
        let (ok, out) = read32(reader, position, count);
        assert!(ok);
        let mut expected = ramp(0, position, count, 48_000);
        expected.extend(ramp(1, position, count, 48_000));
        assert_eq!(out, expected, "position {position}");
    }
    assert_eq!(controller.counts().read_failures, 0);
}

#[test]
fn a_64_bit_reader_is_read_as_64_bit() {
    let plug = plug();
    let (_init, _controller) = held(&plug, &Ramp::default(), 1, 2);
    let reader = unsafe { ara_test_held_reader(0) };
    let mut out = vec![-1.0_f64; 2 * 4];
    let ok = unsafe { ara_test_audio_read(0, reader, 10, 4, 2, 1, out.as_mut_ptr().cast()) };
    assert_eq!(ok, 1);
    assert_eq!(
        out,
        [10.0, 11.0, 12.0, 13.0, 1010.0, 1011.0, 1012.0, 1013.0]
    );
}

#[test]
fn a_buffer_the_plug_in_misaligned_is_filled_all_the_same() {
    let plug = plug();
    let (_init, controller) = held(&plug, &Ramp::default(), 1, 1);
    let reader = unsafe { ara_test_held_reader(0) };
    let mut bytes = vec![0xAA_u8; 2 * 4 * 4 + 1];
    // SAFETY: room for two channels of four samples after the one-byte offset.
    let ok =
        unsafe { ara_test_audio_read(0, reader, 3, 4, 2, 0, bytes.as_mut_ptr().add(1).cast()) };
    assert_eq!(ok, 1);
    let samples: Vec<f32> = bytes[1..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_ne_bytes(*chunk))
        .collect();
    assert_eq!(
        samples,
        [3.0, 4.0, 5.0, 6.0, 1003.0, 1004.0, 1005.0, 1006.0]
    );
    assert_eq!(controller.counts().read_failures, 0);
}

#[test]
fn readers_of_different_sources_are_read_at_once_from_several_threads() {
    let plug = plug();
    let access = Ramp::default();
    let (_init, controller) = held(&plug, &access, 4, 1);
    let _guard = hang_guard("readers of different sources are read at once");
    let readers: Vec<usize> = (0..4).map(|i| unsafe { ara_test_held_reader(i) }).collect();
    assert!(readers.iter().all(|reader| *reader != 0));
    // Every read waits for the other three inside the app's call: this passes only if the four run at once.
    *access.gate.lock().unwrap() = Some(Arc::new(Barrier::new(4)));
    std::thread::scope(|scope| {
        for (n, reader) in readers.iter().enumerate() {
            let reader = *reader;
            scope.spawn(move || {
                let position = 100 * (n as i64 + 1);
                let (ok, out) = read32(reader, position, 3);
                assert!(ok, "thread {n}");
                let mut expected = ramp(0, position, 3, 48_000);
                expected.extend(ramp(1, position, 3, 48_000));
                assert_eq!(out, expected, "thread {n}");
            });
        }
    });
    assert_eq!(access.reads.load(Ordering::Relaxed), 4);
    let counts = controller.counts();
    assert_eq!((counts.read_failures, counts.concurrent_reads), (0, 0));
}

#[test]
fn a_second_thread_in_one_reader_is_refused_with_silence_and_counted() {
    let plug = plug();
    let access = Ramp::default();
    let (_init, controller) = held(&plug, &access, 1, 1);
    let reader = unsafe { ara_test_held_reader(0) };
    let _guard = hang_guard("a second thread in one reader");
    let gate = Arc::new(Barrier::new(2));
    *access.gate.lock().unwrap() = Some(Arc::clone(&gate));
    std::thread::scope(|scope| {
        let first = scope.spawn(|| read32(reader, 0, 2));
        // The first read is inside the app's reader once both have passed the first wait.
        gate.wait();
        let (ok, out) = read32(reader, 0, 2);
        assert!(!ok, "the reader is in use by the other thread");
        assert!(out.iter().all(|sample| *sample == 0.0), "{out:?}");
        // Let the first read finish.
        gate.wait();
        let (ok, out) = first.join().unwrap();
        assert!(ok);
        assert_eq!(out, [0.0, 1.0, 1000.0, 1001.0]);
    });
    assert_eq!(controller.counts().concurrent_reads, 1);
    assert_eq!(controller.counts().read_failures, 1);
    assert_eq!(
        access.reads.load(Ordering::Relaxed),
        1,
        "the refused read never reached the app"
    );
}

#[test]
fn a_failing_read_is_silence_and_the_app_hears_about_it() {
    let plug = plug();
    let access = Ramp::default();
    let (_init, mut controller) = held(&plug, &access, 1, 1);
    let reader = unsafe { ara_test_held_reader(0) };
    access.fail.store(true, Ordering::Relaxed);
    let (ok, out) = read32(reader, 0, 4);
    assert!(!ok);
    assert!(
        out.iter().all(|sample| *sample == 0.0),
        "the 9.0 the app wrote before failing is silence again: {out:?}"
    );
    assert_eq!(controller.counts().read_failures, 1);
    let notices = controller.take_notices();
    assert_eq!(notices.read_failures.len(), 1);
    assert_eq!(notices.read_failures[0].audio_source, SOURCE);
    assert_eq!(
        notices.read_failures[0].error.to_string(),
        "the network went away"
    );
    // The reader recovers when the app does.
    access.fail.store(false, Ordering::Relaxed);
    assert!(read32(reader, 0, 2).0);
}

#[test]
fn a_panic_in_the_apps_read_is_caught_and_that_reader_stays_failed() {
    let plug = plug();
    let access = Ramp::default();
    let (_init, controller) = held(&plug, &access, 1, 1);
    let reader = unsafe { ara_test_held_reader(0) };
    access.panic.store(true, Ordering::Relaxed);
    let (ok, out) = read32(reader, 0, 2);
    assert!(!ok);
    assert!(out.iter().all(|sample| *sample == 0.0));
    assert_eq!(controller.counts().panics, 1);
    access.panic.store(false, Ordering::Relaxed);
    let (ok, _) = read32(reader, 0, 2);
    assert!(!ok, "the reader that panicked answers failure from now on");
    assert_eq!(
        access.reads.load(Ordering::Relaxed),
        1,
        "and is not called again"
    );
    assert_eq!(controller.counts().read_failures, 2);
}

#[test]
fn a_read_on_a_render_thread_is_silence_counted_and_never_allocates_or_locks() {
    let plug = plug();
    let access = Ramp::default();
    let (_init, controller) = held(&plug, &access, 1, 1);
    let reader = unsafe { ara_test_held_reader(0) };
    let mut out = vec![-1.0_f32; 2 * 4];
    let before = crate::alloc::IN_SCOPE.load(Ordering::Relaxed);
    assert_eq!(tutti_ara::thread_realtime_reads(), 0);
    let scope = tutti_rt_scope::RealtimeScope::enter();
    // A lock taken here would panic in a debug build: the scope refuses `Mutex::lock`.
    let ok = unsafe { ara_test_audio_read(0, reader, 0, 4, 2, 0, out.as_mut_ptr().cast()) };
    let created = unsafe { ara_test_audio_create_reader(0, 0x3000_0001_0000_0000, 0) };
    unsafe { ara_test_notify_document_data(0) };
    let mine = tutti_ara::thread_realtime_reads();
    drop(scope);
    assert_eq!(ok, 0);
    assert_eq!(created, 0);
    assert_eq!(mine, 1);
    let others = std::thread::spawn(tutti_ara::thread_realtime_reads);
    assert_eq!(others.join().unwrap(), 0, "another thread made none");
    assert!(out.iter().all(|sample| *sample == 0.0));
    assert_eq!(crate::alloc::IN_SCOPE.load(Ordering::Relaxed), before);
    let counts = controller.counts();
    assert_eq!(counts.realtime_reads, 1);
    assert_eq!(
        counts.wrong_thread_calls, 2,
        "the creation and the notification: refused before any lookup"
    );
    assert_eq!(access.reads.load(Ordering::Relaxed), 0);
    assert_eq!(
        counts.read_failures, 0,
        "a refused read is not a failed one"
    );
    assert_eq!(counts.late_calls, 0);
}

#[test]
fn a_read_of_a_destroyed_reader_or_with_a_bad_length_is_silence_and_counted() {
    let plug = plug();
    let (_init, controller) = held(&plug, &Ramp::default(), 1, 1);
    let reader = unsafe { ara_test_held_reader(0) };
    // A length no buffer can have.
    let mut out = vec![1.0_f32; 8];
    let ok = unsafe { ara_test_audio_read(0, reader, 0, -1, 2, 0, out.as_mut_ptr().cast()) };
    assert_eq!(ok, 0);
    assert_eq!(controller.counts().bad_read_lengths, 1);
    // A reader the plug-in destroyed, and then read.
    unsafe { ara_test_audio_destroy_reader(0, reader) };
    let (ok, out) = read32(reader, 0, 4);
    assert!(!ok);
    assert!(out.iter().all(|sample| *sample == 0.0));
    assert_eq!(controller.counts().stale_refs, 1);
    // Destroyed twice: stale the second time.
    unsafe { ara_test_audio_destroy_reader(0, reader) };
    assert_eq!(controller.counts().stale_refs, 2);
}

#[test]
fn a_reader_asked_for_outside_the_bindings_calls_is_made_and_a_refusing_app_reaches_notices() {
    use tutti_ara::{AudioAccess, AudioReader, ReadError, ReaderFormat};

    /// Opens one reader, and refuses the next.
    struct Once(std::sync::atomic::AtomicBool);
    struct Silence;
    impl AudioReader for Silence {
        fn read(
            &mut self,
            _: tutti_units::FrameOffset,
            _: &mut tutti_ara::AudioBuffers<'_>,
        ) -> Result<(), ReadError> {
            Ok(())
        }
    }
    impl AudioAccess for Once {
        fn open(
            &self,
            _: AudioSourceId,
            _: ReaderFormat,
        ) -> Result<Box<dyn AudioReader>, ReadError> {
            if self.0.swap(false, Ordering::Relaxed) {
                return Ok(Box::new(Silence));
            }
            Err(ReadError::new("no such file"))
        }
    }

    let plug = plug();
    let init = plug.initialize();
    let mut controller = plug.controller(&init, HostServices::builder(Once(true.into())).build());
    configure(&mut controller, "hold_readers 1\n");
    controller
        .edit()
        .unwrap()
        .create_audio_source(SOURCE, &source_properties("src"))
        .unwrap();
    let source = host_ref("audio_source", 1);
    // As a plug-in that makes its renderer's reader while it is activated.
    assert_ne!(unsafe { ara_test_audio_create_reader(0, source, 0) }, 0);
    // Inside the plug-in's own call the app is asked, and refuses.
    controller.enable_samples_access(SOURCE).unwrap();
    assert_eq!(unsafe { ara_test_held_reader(0) }, 0);
    let notices = controller.take_notices();
    assert_eq!(notices.read_failures.len(), 1);
    assert_eq!(notices.read_failures[0].error.to_string(), "no such file");
}

/// The header lets a reader be made only on the model thread: a plug-in worker that asks while the model thread is
/// inside a call is refused.
#[test]
fn a_reader_asked_for_from_a_worker_thread_during_a_model_call_is_refused() {
    use std::sync::atomic::AtomicUsize;
    use tutti_ara::{AudioAccess, AudioReader, ReadError, ReaderFormat};

    struct FromWorker {
        worker_got: AtomicUsize,
        opened: AtomicUsize,
    }
    struct Access(Arc<FromWorker>);
    impl AudioAccess for Access {
        fn open(
            &self,
            _: AudioSourceId,
            _: ReaderFormat,
        ) -> Result<Box<dyn AudioReader>, ReadError> {
            // The app's open runs on the model thread inside the plug-in's call; the worker asks meanwhile.
            let this = &self.0;
            this.opened.fetch_add(1, Ordering::Relaxed);
            if this.opened.load(Ordering::Relaxed) == 1 {
                let source = host_ref("audio_source", 1);
                std::thread::scope(|scope| {
                    let got = scope
                        .spawn(|| unsafe { ara_test_audio_create_reader(0, source, 0) })
                        .join()
                        .unwrap();
                    this.worker_got.store(got, Ordering::Relaxed);
                });
            }
            Err(ReadError::new("not wanted"))
        }
    }

    let plug = plug();
    let access = Arc::new(FromWorker {
        worker_got: AtomicUsize::new(usize::MAX),
        opened: AtomicUsize::new(0),
    });
    let init = plug.initialize();
    let mut controller = plug.controller(
        &init,
        HostServices::builder(Access(Arc::clone(&access))).build(),
    );
    configure(&mut controller, "hold_readers 1\n");
    controller
        .edit()
        .unwrap()
        .create_audio_source(SOURCE, &source_properties("src"))
        .unwrap();
    controller.enable_samples_access(SOURCE).unwrap();
    assert_eq!(
        access.worker_got.load(Ordering::Relaxed),
        0,
        "the worker's reader is refused"
    );
    assert_eq!(
        access.opened.load(Ordering::Relaxed),
        1,
        "the app was asked once: by the model thread's own request, not the worker's"
    );
    assert_eq!(controller.counts().off_model_thread, 1);
}

/// The channel count in a reader's ref is the plug-in's word, checked against what the host recorded: a ref
/// that says another shape is refused and none of the plug-in's buffers is touched.
#[test]
fn a_reader_ref_that_says_another_shape_than_the_host_recorded_touches_no_buffer() {
    let plug = plug();
    let access = Ramp::default();
    let (_init, controller) = held(&plug, &access, 1, 1);
    let reader = unsafe { ara_test_held_reader(0) };
    // Three channels in the ref, two recorded.
    let forged = reader ^ (1 << 48);
    let (ok, out) = read32(forged, 0, 2);
    assert!(!ok);
    assert!(out.iter().all(|sample| *sample == -1.0), "{out:?}");
    let counts = controller.counts();
    assert_eq!((counts.stale_refs, counts.read_failures), (1, 1));
    assert_eq!(access.reads.load(Ordering::Relaxed), 0);
    // The real ref still reads.
    assert!(read32(reader, 0, 2).0);
}

/// Disabling access makes the plug-in destroy its readers; one it keeps no longer reaches the app's audio.
#[test]
fn a_reader_the_plug_in_keeps_past_disabled_access_reads_silence() {
    let plug = plug();
    let (_init, mut controller) = held(&plug, &Ramp::default(), 1, 1);
    configure(&mut controller, "keep_readers 1\n");
    let reader = unsafe { ara_test_held_reader(0) };
    assert!(read32(reader, 0, 4).0);
    controller
        .disable_samples_access(AudioSourceId::new(1))
        .unwrap();
    let (ok, out) = read32(reader, 0, 4);
    assert!(!ok);
    assert!(out.iter().all(|sample| *sample == 0.0));
    let counts = controller.counts();
    assert_eq!((counts.stale_refs, counts.read_failures), (1, 1));
}
