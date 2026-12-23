//! Store and restore: the archive the plug-in writes and reads through the app's stream, the filters, the late
//! calls, and a stream that fails or panics.

use std::io::{Cursor, Read, Seek, SeekFrom, Write};

use tutti_ara::{
    AudioModificationId, AudioModificationProperties, AudioSourceId, ErrorKind, HostServices,
    RestoreFilter, StoreFilter,
};

use crate::rig::*;

const SOURCE: AudioSourceId = AudioSourceId::new(1);
const MODIFICATION: AudioModificationId = AudioModificationId::new(1);

fn services() -> HostServices {
    builder().with_model_updates().build()
}

/// A controller with one source `src` and one modification `mod`.
fn graph(plug: &Plug) -> (tutti_ara::Initialized, tutti_ara::DocumentController) {
    let init = plug.initialize();
    let mut controller = plug.controller(&init, services());
    {
        let mut edit = controller.edit().unwrap();
        edit.create_audio_source(SOURCE, &source_properties("src"))
            .unwrap();
        edit.create_audio_modification(
            MODIFICATION,
            SOURCE,
            &AudioModificationProperties::new(pid("mod")),
        )
        .unwrap();
    }
    (init, controller)
}

fn restore(
    controller: &mut tutti_ara::DocumentController,
    bytes: Vec<u8>,
    filter: Option<&RestoreFilter>,
) -> Result<(), tutti_ara::Error> {
    let mut edit = controller.edit().unwrap();
    edit.restore(&mut Cursor::new(bytes), pid(ARCHIVE_ID), filter)
}

#[test]
fn what_the_plug_in_stores_is_what_it_restores_and_the_skipped_range_is_zero() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let script = "hold_readers 0\nnotify document_data\n";
    configure(&mut controller, script);

    let mut sink = Cursor::new(Vec::new());
    let info = controller.store(&mut sink, None).unwrap();
    let bytes = sink.into_inner();
    assert_eq!(info.bytes, bytes.len() as u64);
    assert_eq!(info.document_archive_id.as_str(), ARCHIVE_ID);
    assert_eq!(
        bytes,
        archive(script),
        "the plug-in wrote its header last, at 0"
    );
    let header = format!("TARA1 {}\n", script.len());
    assert!(
        bytes[header.len()..32].iter().all(|byte| *byte == 0),
        "the range the plug-in skipped is zero-filled: {:?}",
        &bytes[..32]
    );
    assert_eq!(
        lines("storeObjectsToArchive"),
        ["storeObjectsToArchive filter=none"]
    );
    assert_eq!(controller.take_notices().archiving.unwrap().get(), 1.0);

    // A second controller restores the bytes: the plug-in's script (one set of globals) then holds them twice.
    let (_init2, mut second) = graph(&plug);
    unsafe { ara_test_log_clear() };
    restore(&mut second, bytes.clone(), None).unwrap();
    let restored = lines("restoreObjectsFromArchive");
    assert_eq!(restored.len(), 1);
    assert_eq!(field(&restored[0], "archive_id"), ARCHIVE_ID);
    assert_eq!(field(&restored[0], "size"), bytes.len().to_string());
    assert_eq!(second.take_notices().unarchiving.unwrap().get(), 1.0);
    let mut again = Cursor::new(Vec::new());
    second.store(&mut again, None).unwrap();
    assert_eq!(again.into_inner(), archive(&format!("{script}{script}")));
}

#[test]
fn a_store_filter_reaches_the_plug_in_and_an_empty_filter_is_not_none() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let mut sink = Cursor::new(Vec::new());
    let filter = StoreFilter::new()
        .with_document_data(true)
        .with_source(SOURCE)
        .with_modification(MODIFICATION);
    controller.store(&mut sink, Some(&filter)).unwrap();
    controller
        .store(&mut Cursor::new(Vec::new()), Some(&StoreFilter::new()))
        .unwrap();
    let stores = lines("storeObjectsToArchive");
    let size = tutti_ara_sys::implemented_size::<tutti_ara_sys::ARAStoreObjectsFilter>(
        "audioModificationRefs",
    );
    assert_eq!(
        stores,
        [
            format!(
                "storeObjectsToArchive filter=yes doc=1 sources=0x30001 modifications=0x40001 struct_size={size}"
            ),
            format!(
                "storeObjectsToArchive filter=yes doc=0 sources=- modifications=- struct_size={size}"
            ),
        ]
    );
    // An object the controller does not hold is refused before the plug-in is reached.
    let error = controller
        .store(
            &mut Cursor::new(Vec::new()),
            Some(&StoreFilter::new().with_source(AudioSourceId::new(9))),
        )
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert_eq!(lines("storeObjectsToArchive").len(), 2);
}

#[test]
fn a_restore_filter_maps_archived_ids_to_the_current_ones_and_its_rules_are_checked_first() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let bytes = archive("");
    let filter = RestoreFilter::new()
        .with_source(pid("old-src"), SOURCE)
        .with_modification(pid("old-mod"), MODIFICATION);
    restore(&mut controller, bytes.clone(), Some(&filter)).unwrap();
    let line = &lines("restoreObjectsFromArchive")[0];
    assert!(
        line.contains("filter=yes doc=0 sources=old-src>src modifications=old-mod>mod"),
        "{line}"
    );

    let count = || lines("restoreObjectsFromArchive").len();
    // A modification restored without its source, in a cycle that restored no source.
    let alone = RestoreFilter::new().with_modification(pid("old-mod"), MODIFICATION);
    let error = restore(&mut controller, bytes.clone(), Some(&alone)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput, "{error}");
    // The same archived id named twice.
    let twice = RestoreFilter::new()
        .with_source(pid("a"), SOURCE)
        .with_source(pid("a"), SOURCE);
    assert_eq!(
        restore(&mut controller, bytes.clone(), Some(&twice))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    // An object the controller does not hold.
    let unknown = RestoreFilter::new().with_source(pid("a"), AudioSourceId::new(9));
    assert_eq!(
        restore(&mut controller, bytes.clone(), Some(&unknown))
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert_eq!(count(), 1, "none of them reached the plug-in");

    // A cycle that restores a source and then its modification is fine; the one with document data comes last.
    let mut edit = controller.edit().unwrap();
    let cursor = || Cursor::new(bytes.clone());
    edit.restore(
        &mut cursor(),
        pid(ARCHIVE_ID),
        Some(&RestoreFilter::new().with_source(pid("s"), SOURCE)),
    )
    .unwrap();
    edit.restore(&mut cursor(), pid(ARCHIVE_ID), Some(&alone))
        .unwrap();
    edit.restore(
        &mut cursor(),
        pid(ARCHIVE_ID),
        Some(&RestoreFilter::new().with_document_data(true)),
    )
    .unwrap();
    let after = edit
        .restore(&mut cursor(), pid(ARCHIVE_ID), None)
        .unwrap_err();
    assert_eq!(after.kind(), ErrorKind::InvalidInput, "{after}");
    drop(edit);
    assert_eq!(count(), 4);
}

/// An unfiltered restore counts as one that carried document data: nothing is restored after it in the cycle.
#[test]
fn an_unfiltered_restore_ends_the_cycle_for_restores() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let bytes = archive("");
    let mut edit = controller.edit().unwrap();
    let cursor = || Cursor::new(bytes.clone());
    edit.restore(&mut cursor(), pid(ARCHIVE_ID), None).unwrap();
    for filter in [
        None,
        Some(RestoreFilter::new().with_source(pid("s"), SOURCE)),
    ] {
        let error = edit
            .restore(&mut cursor(), pid(ARCHIVE_ID), filter.as_ref())
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{error}");
    }
    drop(edit);
    assert_eq!(
        lines("restoreObjectsFromArchive").len(),
        1,
        "the refused restores never reached the plug-in"
    );
}

#[test]
fn a_callback_after_the_operation_is_late_and_never_reaches_the_app() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    configure(&mut controller, "stash\n");
    let stashed = unsafe { ara_test_stashed_archive_ref() };
    assert_ne!(stashed, 0, "the plug-in kept the ref of its restore");
    assert_eq!(controller.counts().late_archive_calls, 0);
    // The restore is over: its ref is dead, and so is any ref made up.
    let mut byte = 7_u8;
    assert_eq!(
        unsafe { ara_test_archive_read(0, stashed, 0, 1, (&raw mut byte).cast()) },
        0
    );
    assert_eq!(byte, 0, "the buffer is zeroed first");
    assert_eq!(
        unsafe { ara_test_archive_write(0, stashed, 0, 1, (&raw const byte).cast()) },
        0
    );
    assert_eq!(unsafe { ara_test_archive_size(0, stashed) }, 0);
    assert_eq!(
        unsafe { ara_test_archive_read(0, 0, 0, 1, (&raw mut byte).cast()) },
        0
    );
    assert_eq!(controller.counts().late_archive_calls, 4);
    // The next operation has a new generation: the old ref stays dead.
    controller
        .store(&mut Cursor::new(Vec::new()), None)
        .unwrap();
    assert_eq!(
        unsafe { ara_test_archive_write(0, stashed, 0, 1, (&raw const byte).cast()) },
        0
    );
    assert_eq!(controller.counts().late_archive_calls, 5);
}

#[test]
fn a_read_past_the_end_is_refused_and_asserted_and_a_truncated_archive_is_refused() {
    let plug = plug();
    let (init, mut controller) = graph(&plug);
    restore(&mut controller, archive("overread 8\n"), None).unwrap();
    assert_eq!(
        lines("restore overread=0").len(),
        1,
        "the host answered kARAFalse"
    );
    assert_eq!(init.assertions().invalid_argument, 1);
    assert_eq!(controller.counts().bad_arguments, 1);

    // The header promises a body the archive does not have.
    let mut bytes = archive("hold_readers 1\n");
    bytes.truncate(36);
    let error = restore(&mut controller, bytes, None).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused, "{error}");
    assert!(
        error.reason().starts_with("restore from the archive:"),
        "{error}"
    );
    assert_eq!(lines("restore decode=failed").len(), 1);
    // And the controller still works.
    controller.edit().unwrap().finish();
}

/// A stream that runs a hook on its first read.
struct Spy {
    inner: Cursor<Vec<u8>>,
    hook: Option<Box<dyn FnOnce() + Send>>,
    fail_after: Option<usize>,
    reads: usize,
}

impl Spy {
    fn new(bytes: Vec<u8>) -> Self {
        Self {
            inner: Cursor::new(bytes),
            hook: None,
            fail_after: None,
            reads: 0,
        }
    }
}

impl Read for Spy {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if let Some(hook) = self.hook.take() {
            hook();
        }
        self.reads += 1;
        if self.fail_after.is_some_and(|after| self.reads > after) {
            return Err(std::io::Error::other("the disk went away"));
        }
        self.inner.read(buffer)
    }
}

impl Seek for Spy {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(position)
    }
}

#[test]
fn a_stream_that_fails_is_the_source_of_the_error_and_stops_being_called() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let mut spy = Spy::new(archive("hold_readers 0\n"));
    spy.fail_after = Some(0);
    let mut edit = controller.edit().unwrap();
    let error = edit.restore(&mut spy, pid(ARCHIVE_ID), None).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io, "{error}");
    let source = std::error::Error::source(&error).expect("the io error is the source");
    assert_eq!(source.to_string(), "the disk went away");
    assert_eq!(
        spy.reads, 1,
        "after the first failure the app is not called again"
    );
}

#[test]
fn a_stream_that_panics_is_caught_and_the_controller_stays_usable() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let mut spy = Spy::new(archive(""));
    spy.hook = Some(Box::new(|| panic!("the app's stream blew up")));
    {
        let mut edit = controller.edit().unwrap();
        let error = edit.restore(&mut spy, pid(ARCHIVE_ID), None).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Panicked, "{error}");
    }
    assert_eq!(controller.counts().panicked, 1);
    controller
        .store(&mut Cursor::new(Vec::new()), None)
        .unwrap();
}

#[test]
fn a_write_that_fails_is_an_io_error_and_the_sink_is_not_written_again() {
    struct Full(usize);
    impl Write for Full {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            self.0 += 1;
            Err(std::io::Error::other(format!(
                "full after {} bytes",
                buffer.len()
            )))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Seek for Full {
        fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
            Ok(0)
        }
    }
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    configure(&mut controller, "hold_readers 0\n");
    let mut full = Full(0);
    let error = controller.store(&mut full, None).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io, "{error}");
    assert_eq!(full.0, 1, "the first failed write ends the use of the sink");
}

#[test]
fn a_callback_that_arrives_while_the_stream_is_in_use_is_refused_and_counted() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let mut spy = Spy::new(archive("hold_readers 0\n"));
    // On the app's first `read` (the plug-in is inside it, holding the stream), another thread of the plug-in calls.
    spy.hook = Some(Box::new(|| {
        std::thread::spawn(|| {
            let stashed = unsafe { ara_test_stashed_archive_ref() };
            let mut byte = 9_u8;
            let answer = unsafe { ara_test_archive_read(0, stashed, 0, 1, (&raw mut byte).cast()) };
            assert_eq!(answer, 0, "the stream is busy");
            assert_eq!(byte, 0);
        })
        .join()
        .unwrap();
    }));
    {
        let mut edit = controller.edit().unwrap();
        edit.restore(&mut spy, pid(ARCHIVE_ID), None).unwrap();
    }
    assert_eq!(controller.counts().concurrent_archive_calls, 1);
    assert_eq!(controller.counts().late_archive_calls, 0);
}

#[test]
fn a_forgotten_edit_guard_refuses_store_with_busy() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    std::mem::forget(controller.edit().unwrap());
    let error = controller
        .store(&mut Cursor::new(Vec::new()), None)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Busy, "{error}");
    assert_eq!(lines("storeObjectsToArchive").len(), 0);
}

const CHUNK_ID: &str = "org.example.ara-test.archive.v0";

#[test]
fn a_chunk_stores_with_the_ids_the_plug_in_chose_and_restores_through_the_ordinary_path() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let script = format!("chunk_id {CHUNK_ID}\nchunk_open 1\nnotify document_data\n");
    configure(&mut controller, &script);

    let mut sink = Cursor::new(Vec::new());
    let info = controller
        .store_audio_file_chunk(&mut sink, SOURCE)
        .unwrap();
    let bytes = sink.into_inner();
    assert_eq!(
        info.document_archive_id.as_str(),
        CHUNK_ID,
        "the plug-in's id, not the factory's {ARCHIVE_ID}"
    );
    assert!(info.open_automatically);
    assert_eq!(info.persistent_id.as_str(), "src");
    assert_eq!(info.bytes, bytes.len() as u64);
    assert_eq!(bytes, archive(&script));
    assert_eq!(
        lines("storeAudioSourceToAudioFileChunk"),
        ["storeAudioSourceToAudioFileChunk ref=0x30001 id_out=1 open_out=1"]
    );
    assert!(lines("storeObjectsToArchive").is_empty());

    // The app restores the bytes it kept, under the id the plug-in chose and the persistent id of the entry.
    let (_init2, mut second) = graph(&plug);
    unsafe { ara_test_log_clear() };
    {
        let mut edit = second.edit().unwrap();
        let filter = RestoreFilter::new().with_source(pid(info.persistent_id.as_str()), SOURCE);
        edit.restore(
            &mut Cursor::new(bytes.clone()),
            pid(info.document_archive_id.as_str()),
            Some(&filter),
        )
        .unwrap();
    }
    let restored = lines("restoreObjectsFromArchive");
    assert_eq!(restored.len(), 1);
    assert_eq!(field(&restored[0], "archive_id"), CHUNK_ID);
    assert_eq!(field(&restored[0], "sources"), "src>src");
    let mut again = Cursor::new(Vec::new());
    second.store(&mut again, None).unwrap();
    assert_eq!(
        again.into_inner(),
        archive(&format!("{script}{script}")),
        "what the chunk held reached the second plug-in state"
    );
}

#[test]
fn a_chunk_of_a_plug_in_that_does_not_set_open_automatically_is_not_open() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let info = controller
        .store_audio_file_chunk(&mut Cursor::new(Vec::new()), SOURCE)
        .unwrap();
    assert!(!info.open_automatically);
    assert_eq!(
        info.document_archive_id.as_str(),
        "org.example.ara-test.archive.v1"
    );
}

#[test]
fn a_chunk_is_refused_before_the_plug_in_when_the_factory_does_not_support_it() {
    let plug = plug();
    unsafe { ara_test_set_supports_chunks(0) };
    let (_init, mut controller) = graph(&plug);
    assert!(
        !controller
            .factory()
            .info()
            .supports_storing_audio_file_chunks()
    );
    let error = controller
        .store_audio_file_chunk(&mut Cursor::new(Vec::new()), SOURCE)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported, "{error}");
    assert!(lines("storeAudioSourceToAudioFileChunk").is_empty());
    // Restoring a chunk is unaffected by the flag.
    restore(&mut controller, archive(""), None).unwrap();
}

#[test]
fn a_chunk_the_plug_in_refuses_or_asks_of_an_unknown_source_or_during_an_edit_is_an_error() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let error = controller
        .store_audio_file_chunk(&mut Cursor::new(Vec::new()), AudioSourceId::new(9))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error}");
    assert!(lines("storeAudioSourceToAudioFileChunk").is_empty());

    configure(&mut controller, "chunk_fail 1\n");
    let error = controller
        .store_audio_file_chunk(&mut Cursor::new(Vec::new()), SOURCE)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused, "{error}");
    assert_eq!(lines("storeAudioSourceToAudioFileChunk").len(), 1);

    std::mem::forget(controller.edit().unwrap());
    let error = controller
        .store_audio_file_chunk(&mut Cursor::new(Vec::new()), SOURCE)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Busy, "{error}");
    assert_eq!(lines("storeAudioSourceToAudioFileChunk").len(), 1);
}

#[test]
fn a_chunk_id_that_is_not_a_persistent_id_is_malformed() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    // A non-ASCII byte: the script's id is read to the first space, so it is one word.
    configure(&mut controller, "chunk_id \u{e9}\n");
    let error = controller
        .store_audio_file_chunk(&mut Cursor::new(Vec::new()), SOURCE)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed, "{error}");
}

/// A stream that makes the plug-in's progress calls from inside its first use: from the thread that is inside
/// `store` or `restore`, as the header lets the plug-in.
struct Reporting {
    inner: Cursor<Vec<u8>>,
    /// The `(value, unarchiving)` calls to make at the first use.
    calls: Vec<(f32, i32)>,
}

impl Reporting {
    fn report(&mut self) {
        for (value, unarchiving) in std::mem::take(&mut self.calls) {
            // SAFETY: the plug-in's globals are held by this test's `plug`.
            unsafe { ara_test_archive_progress(0, value, unarchiving) };
        }
    }
}

impl Write for Reporting {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.report();
        self.inner.write(buffer)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl Read for Reporting {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.report();
        self.inner.read(buffer)
    }
}

impl Seek for Reporting {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(to)
    }
}

#[test]
fn archiving_progress_inside_a_store_is_the_plug_ins_last_level_and_another_kind_or_a_bad_value_is_counted()
 {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    configure(&mut controller, "hold_readers 0\n");
    let _ = controller.take_notices();
    let mut sink = Reporting {
        inner: Cursor::new(Vec::new()),
        // Accepted: the plug-in's own 0.5 and 1.0 (its last, 1.0, is the level left). Refused and counted: a
        // restore's kind of progress inside a store, and 7.0.
        calls: vec![(0.25, 0), (0.5, 1), (7.0, 0)],
    };
    controller.store(&mut sink, None).unwrap();
    let notices = controller.take_notices();
    assert_eq!(notices.archiving.map(|p| p.get()), Some(1.0));
    assert_eq!(notices.unarchiving, None);
    assert_eq!(controller.counts().bad_arguments, 2);
}

#[test]
fn unarchiving_progress_inside_a_restore_is_the_plug_ins_last_level_and_another_kind_is_counted() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug);
    let mut source = Reporting {
        inner: Cursor::new(archive("hold_readers 0\n")),
        // A store's kind of progress inside a restore is refused and counted.
        calls: vec![(0.25, 1), (0.9, 0)],
    };
    let mut edit = controller.edit().unwrap();
    edit.restore(&mut source, pid(ARCHIVE_ID), None).unwrap();
    drop(edit);
    let notices = controller.take_notices();
    assert_eq!(notices.unarchiving.map(|p| p.get()), Some(1.0));
    assert_eq!(notices.archiving, None);
    assert_eq!(controller.counts().bad_arguments, 1);
}
