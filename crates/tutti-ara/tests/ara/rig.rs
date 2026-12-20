//! The test host: the C plug-in `tutti-ara-test-plugin`, one at a time, put in its pristine state.
#![allow(unsafe_code, clippy::missing_safety_doc)]

use std::ffi::{CStr, CString};
use std::sync::{Mutex, MutexGuard};

use tutti_ara::{
    AssertMode, AudioSourceProperties, ChannelArrangement, Companion, DocumentController,
    DocumentProperties, Factory, Generation, HostServices, Initialized, PersistentId, SampleCount,
};
use tutti_rt_main_thread::MainThreadMarker;
use tutti_units::SampleRate;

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
        SampleCount::new(48_000).unwrap(),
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
