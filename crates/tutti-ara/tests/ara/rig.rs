//! The test host: the C plug-in `tutti-ara-test-plugin`, one at a time, put in its pristine state.
#![allow(unsafe_code, clippy::missing_safety_doc)]

use std::ffi::{CStr, CString};
use std::sync::{Mutex, MutexGuard};

use tutti_ara::{
    AssertMode, AudioSourceProperties, ChannelArrangement, Companion, DocumentController,
    DocumentProperties, Factory, Generation, HostServices, Initialized, PersistentId,
};
use tutti_rt_main_thread::MainThreadMarker;
use tutti_units::{SampleRate, Samples};

pub(crate) use tutti_ara_test_plugin::*;

static LOCK: Mutex<()> = Mutex::new(());

/// A plug-in taken for one test.
pub(crate) struct Plug {
    _guard: MutexGuard<'static, ()>,
    pub(crate) main: MainThreadMarker,
}

pub(crate) fn c(text: &str) -> CString {
    CString::new(text).unwrap()
}

/// Takes the plug-in and resets it.
pub(crate) fn plug() -> Plug {
    let guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // SAFETY: the guard serialises the plug-in's globals, and the test thread is the model thread of
    // every controller it makes.
    unsafe { ara_test_reset() };
    // SAFETY: as above: the thread that drives the plug-in is the main thread of this test.
    let main = unsafe { MainThreadMarker::new_unchecked() };
    Plug {
        _guard: guard,
        main,
    }
}

impl Plug {
    pub(crate) fn factory(&self, companion: Companion) -> Factory {
        // SAFETY: the plug-in's factory is a static of the C library, valid for the whole process.
        unsafe { Factory::from_raw(ara_test_factory(), Box::new(()), companion) }.unwrap()
    }

    pub(crate) fn initialize(&self) -> Initialized {
        self.factory(Companion::Vst3)
            .initialize(self.main, Generation::V2_3Final, AssertMode::Count)
            .unwrap()
    }

    pub(crate) fn controller(
        &self,
        init: &Initialized,
        services: HostServices,
    ) -> DocumentController {
        init.create_controller(
            self.main,
            services,
            &DocumentProperties::new().with_name("doc"),
        )
        .unwrap()
    }
}

pub(crate) fn log() -> Vec<String> {
    // SAFETY: the plug-in's lines are NUL-terminated and valid for the call.
    unsafe {
        (0..ara_test_log_len())
            .map(|i| {
                CStr::from_ptr(ara_test_log_line(i))
                    .to_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }
}

/// The log lines that begin with `name`.
pub(crate) fn lines(name: &str) -> Vec<String> {
    log()
        .into_iter()
        .filter(|line| line.starts_with(name))
        .collect()
}

/// The `name` of every line, in order.
pub(crate) fn names() -> Vec<String> {
    log()
        .into_iter()
        .map(|line| {
            line.split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}

pub(crate) fn field(line: &str, key: &str) -> String {
    let marker = format!("{key}=");
    line.split_whitespace()
        .find_map(|word| word.strip_prefix(marker.as_str()))
        .unwrap_or_else(|| panic!("no {key} in {line}"))
        .to_owned()
}

pub(crate) fn pid(text: &str) -> PersistentId<'_> {
    PersistentId::new(text).unwrap()
}

pub(crate) fn source_properties(id: &str) -> AudioSourceProperties<'_> {
    AudioSourceProperties::new(
        pid(id),
        Samples::new(48_000),
        SampleRate::new(48_000.0).unwrap(),
        2,
        ChannelArrangement::Undefined,
    )
}

/// The bytes of an archive of the plug-in: `TARA1 <length>` at the start, the script at position 32 (see
/// `c/ara_test_plugin.c`).
pub(crate) fn archive(script: &str) -> Vec<u8> {
    let mut bytes = format!("TARA1 {}\n", script.len()).into_bytes();
    bytes.resize(32, 0);
    bytes.extend_from_slice(script.as_bytes());
    bytes
}

/// The archive id the plug-in's factory declares.
pub(crate) const ARCHIVE_ID: &str = "org.example.ara-test.archive.v2";

/// Configures the plug-in: once a controller exists its archive is the only way, so this restores `script` in one
/// edit cycle.
pub(crate) fn configure(controller: &mut DocumentController, script: &str) {
    let mut archive = std::io::Cursor::new(archive(script));
    let mut edit = controller.edit().unwrap();
    edit.restore(&mut archive, pid(ARCHIVE_ID), None).unwrap();
}

/// An audio access over a ramp: sample `i` of channel `c` is `1000 * c + i` inside the source and silence
/// outside it, so what a read must contain is computed by the test. `fail` makes reads fail and `panic` makes
/// them panic.
#[derive(Clone, Default)]
pub(crate) struct Ramp {
    pub(crate) fail: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(crate) panic: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The readers opened: the source and the format.
    pub(crate) opened:
        std::sync::Arc<Mutex<Vec<(tutti_ara::AudioSourceId, tutti_ara::ReaderFormat)>>>,
    /// A barrier every read waits at twice, on entering and before returning: it passes only when that many reads
    /// are inside at once.
    pub(crate) gate: std::sync::Arc<Mutex<Option<std::sync::Arc<std::sync::Barrier>>>>,
    /// The readers' own trace: the last read's position, to tell a reader from another.
    pub(crate) reads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

struct RampReader {
    ramp: Ramp,
    format: tutti_ara::ReaderFormat,
}

impl tutti_ara::AudioAccess for Ramp {
    fn open(
        &self,
        source: tutti_ara::AudioSourceId,
        format: tutti_ara::ReaderFormat,
    ) -> Result<Box<dyn tutti_ara::AudioReader>, tutti_ara::ReadError> {
        self.opened.lock().unwrap().push((source, format));
        Ok(Box::new(RampReader {
            ramp: self.clone(),
            format,
        }))
    }
}

impl tutti_ara::AudioReader for RampReader {
    fn read(
        &mut self,
        position: tutti_units::FrameOffset,
        buffers: &mut tutti_ara::AudioBuffers<'_>,
    ) -> Result<(), tutti_ara::ReadError> {
        use std::sync::atomic::Ordering;
        self.ramp.reads.fetch_add(1, Ordering::Relaxed);
        let gate = self.ramp.gate.lock().unwrap().clone();
        if let Some(gate) = &gate {
            gate.wait();
        }
        assert!(
            !self.ramp.panic.load(Ordering::Relaxed),
            "the app's read panicked"
        );
        if self.ramp.fail.load(Ordering::Relaxed) {
            // Writes before failing: the binding makes the buffers silence all the same.
            if let Some(channel) = buffers.channel_f32(0) {
                channel.fill(9.0);
            }
            return Err(tutti_ara::ReadError::new("the network went away"));
        }
        let frames = i64::try_from(self.format.frames.get()).unwrap();
        for channel in 0..buffers.channels() {
            let value = |i: usize| {
                let frame = position.get() + i64::try_from(i).unwrap();
                if (0..frames).contains(&frame) {
                    (1000 * channel) as f64 + frame as f64
                } else {
                    0.0
                }
            };
            if buffers.is_64_bit() {
                for (i, sample) in buffers.channel_f64(channel).unwrap().iter_mut().enumerate() {
                    *sample = value(i);
                }
            } else {
                for (i, sample) in buffers.channel_f32(channel).unwrap().iter_mut().enumerate() {
                    *sample = value(i) as f32;
                }
            }
        }
        // The second wait: the reader is still in use while the others pass the first.
        if let Some(gate) = &gate {
            gate.wait();
        }
        Ok(())
    }
}

/// The builder every test starts from: the ramp audio access.
pub(crate) fn builder() -> tutti_ara::HostServicesBuilder {
    HostServices::builder(Ramp::default())
}

/// The host ref the plug-in recorded for the `serial`th object of `kind`.
pub(crate) fn host_ref(kind: &str, serial: u32) -> usize {
    // SAFETY: the plug-in's recorded host refs are read under `plug`'s lock.
    unsafe { ara_test_host_ref(c(kind).as_ptr(), serial) }
}

/// Fails the process if the test it guards has not ended after a generous time: a test that waits for
/// threads to meet would otherwise hang the run. It asserts completion, never speed.
pub(crate) struct HangGuard(std::sync::mpsc::Sender<()>);

pub(crate) fn hang_guard(what: &'static str) -> HangGuard {
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if finished
            .recv_timeout(std::time::Duration::from_secs(300))
            .is_err_and(|error| error == std::sync::mpsc::RecvTimeoutError::Timeout)
        {
            eprintln!("{what}: the threads never met (a hang)");
            std::process::abort();
        }
    });
    HangGuard(done)
}

impl Drop for HangGuard {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}
