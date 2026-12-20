//! What the glue tests share: the shell's library in a private copy, its doors and a small ARA model.
#![allow(
    dead_code,
    unsafe_code,
    reason = "each test binary uses part of the support, and the doors are C functions"
)]

use std::ffi::{CStr, c_char};
use std::path::{Path, PathBuf};

use libloading::Library;
use tutti_ara::{
    AssertMode, AudioAccess, AudioModificationId, AudioModificationProperties, AudioReader,
    AudioSourceId, AudioSourceProperties, ChannelArrangement, DocumentController,
    DocumentProperties, Factory, Generation, HostServices, Initialized, MusicalContextId,
    MusicalContextProperties, PersistentId, PlaybackRegionId, PlaybackRegionProperties, ReadError,
    ReaderFormat, RegionSequenceId, RegionSequenceProperties, SampleCount, TimeRange,
};
use tutti_rt_main_thread::MainThreadMarker;
use tutti_units::{SampleRate, Seconds};

pub(crate) const FACTORY_ID: &str = "org.example.ara-test.factory.v1";

pub(crate) fn main() -> MainThreadMarker {
    // SAFETY: a test is the host's main thread.
    unsafe { MainThreadMarker::new_unchecked() }
}

/// The shell's library, as built next to the test executable.
pub(crate) fn built_library() -> PathBuf {
    let exe = std::env::current_exe().expect("the test executable's path");
    let name = format!(
        "{}tutti_ara_test_shell{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!(
                "{name} is not above {}: `cargo build -p tutti-ara-test-shell` first",
                exe.display()
            )
        })
}

/// A directory of the test's own under the target's temporary directory, removed when it drops.
pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    pub(crate) fn new(tag: &str) -> Scratch {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "ara-glue-{tag}-{}-{}",
            std::process::id(),
            std::thread::current()
                .name()
                .unwrap_or("t")
                .replace("::", "-")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The `ara_shell_*` doors of one loaded copy of the shell.
pub(crate) struct Doors {
    library: Library,
}

impl Doors {
    /// Loads `path` a second time for the doors (one path is one image), and resets the plug-in.
    pub(crate) fn open(path: &Path) -> Doors {
        // SAFETY: loading the shell runs no initializer of its own.
        let library = unsafe { Library::new(path) }.expect("load the copy");
        let doors = Doors { library };
        doors.call(b"ara_shell_reset\0");
        doors
    }

    fn door<T: Copy>(&self, name: &[u8]) -> T {
        // SAFETY: every caller names one of the shell's `ara_shell_*` doors and gives its exact type.
        unsafe { *self.library.get::<T>(name).expect("a door") }
    }

    fn call(&self, name: &[u8]) {
        self.door::<extern "C" fn()>(name)();
    }

    pub(crate) fn set(&self, name: &[u8], value: i32) {
        self.door::<extern "C" fn(i32)>(name)(value);
    }

    pub(crate) fn set_bind_mode(&self, mode: i32) {
        self.set(b"ara_shell_set_bind_mode\0", mode);
    }

    /// Whether the shells' `process` notifies the host's controller (see `ara_shell_set_process_notifies`).
    pub(crate) fn set_process_notifies(&self, on: bool) {
        self.set(b"ara_shell_set_process_notifies\0", i32::from(on));
    }

    /// The plug-in's notification, made on the calling thread.
    pub(crate) fn notify_document_data(&self) {
        self.call(b"ara_shell_notify_document_data\0");
    }

    pub(crate) fn set_head_tail(&self, head: f64, tail: f64) {
        self.door::<extern "C" fn(f64, f64)>(b"ara_shell_set_head_tail\0")(head, tail);
    }

    pub(crate) fn head_tail_calls(&self) -> std::ffi::c_long {
        self.door::<extern "C" fn() -> std::ffi::c_long>(b"ara_shell_head_tail_calls\0")()
    }

    /// The plug-in's log, oldest first.
    pub(crate) fn log(&self) -> Vec<String> {
        let len = self.door::<extern "C" fn() -> usize>(b"ara_shell_log_len\0")();
        let line = self.door::<extern "C" fn(usize) -> *const c_char>(b"ara_shell_log_line\0");
        (0..len)
            .map(|i| {
                // SAFETY: a line below `len` is a NUL-terminated string the plug-in owns.
                unsafe { CStr::from_ptr(line(i)) }
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    pub(crate) fn clear_log(&self) {
        self.call(b"ara_shell_log_clear\0");
    }

    /// The log lines that begin with `name`.
    pub(crate) fn lines(&self, name: &str) -> Vec<String> {
        self.log()
            .into_iter()
            .filter(|line| line.starts_with(name))
            .collect()
    }
}

/// The value of `key=` in a log line.
pub(crate) fn field(line: &str, key: &str) -> String {
    let marker = format!("{key}=");
    line.split_whitespace()
        .find_map(|word| word.strip_prefix(marker.as_str()))
        .unwrap_or_else(|| panic!("no {key} in {line}"))
        .to_owned()
}

/// An audio access that opens nothing: these tests read no audio.
pub(crate) struct NoAudio;

impl AudioAccess for NoAudio {
    fn open(
        &self,
        _source: AudioSourceId,
        _format: ReaderFormat,
    ) -> Result<Box<dyn AudioReader>, ReadError> {
        Err(ReadError::new("these tests read no audio"))
    }
}

pub(crate) fn initialize(factory: &Factory) -> Initialized {
    factory
        .initialize(main(), Generation::V2_3Final, AssertMode::Count)
        .expect("initialize")
}

pub(crate) fn controller(init: &Initialized, services: HostServices) -> DocumentController {
    init.create_controller(
        main(),
        services,
        &DocumentProperties::new().with_name("doc"),
    )
    .expect("a controller")
}

pub(crate) const SEQUENCE: RegionSequenceId = RegionSequenceId::new(1);
pub(crate) const SECOND_SEQUENCE: RegionSequenceId = RegionSequenceId::new(2);
pub(crate) const REGION: PlaybackRegionId = PlaybackRegionId::new(1);
pub(crate) const SECOND_REGION: PlaybackRegionId = PlaybackRegionId::new(2);

fn region_properties() -> PlaybackRegionProperties<'static> {
    PlaybackRegionProperties::new(
        SEQUENCE,
        TimeRange::new(Seconds::new(0.0), Seconds::new(1.0)),
        TimeRange::new(Seconds::new(0.0), Seconds::new(1.0)),
    )
}

/// A context, two region sequences, a source, a modification and two playback regions.
pub(crate) fn build_model(controller: &mut DocumentController) {
    let mut edit = controller.edit().expect("an edit cycle");
    let context = MusicalContextId::new(1);
    edit.create_musical_context(context, &MusicalContextProperties::new())
        .unwrap();
    edit.create_region_sequence(SEQUENCE, &RegionSequenceProperties::new(context))
        .unwrap();
    edit.create_region_sequence(SECOND_SEQUENCE, &RegionSequenceProperties::new(context))
        .unwrap();
    let source = AudioSourceId::new(1);
    edit.create_audio_source(
        source,
        &AudioSourceProperties::new(
            PersistentId::new("src").unwrap(),
            SampleCount::new(48_000).unwrap(),
            SampleRate::new(48_000.0).unwrap(),
            2,
            ChannelArrangement::Undefined,
        ),
    )
    .unwrap();
    let modification = AudioModificationId::new(1);
    edit.create_audio_modification(
        modification,
        source,
        &AudioModificationProperties::new(PersistentId::new("mod").unwrap()),
    )
    .unwrap();
    edit.create_playback_region(REGION, modification, &region_properties())
        .unwrap();
    edit.create_playback_region(SECOND_REGION, modification, &region_properties())
        .unwrap();
}

/// The ref the C plug-in gave the `n`th (from 0) playback region it created (`kind << 16 | serial`).
pub(crate) fn region_ref(n: usize) -> String {
    format!("0x{:x}", (5 << 16) | (n + 1))
}

/// The ref the C plug-in gave the `n`th (from 0) region sequence it created.
pub(crate) fn sequence_ref(n: usize) -> String {
    format!("0x{:x}", (2 << 16) | (n + 1))
}
