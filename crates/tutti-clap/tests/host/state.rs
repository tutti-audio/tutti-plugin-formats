//! `state` and `state-context`: the plugin's state through any `Write` and `Read`, and how each failure of
//! the caller's value reaches the caller.

use std::error::Error as _;
use std::io::{self, Read, Write};

use tutti_clap::{ErrorKind, StateContext};
use tutti_clap_test_plugin::{ext, fault, kind};

use crate::fixture::{INSTRUMENT, Lib, make};

/// What the plugin saves unless set: 0, 1, .. 200.
fn default_state() -> Vec<u8> {
    (0..=200u8).collect()
}

/// A writer that takes at most `limit` bytes per call and fails once with `Interrupted` first.
struct Slow {
    limit: usize,
    calls: usize,
    bytes: Vec<u8>,
    interrupted: bool,
}

impl Write for Slow {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        if !self.interrupted {
            self.interrupted = true;
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = buf.len().min(self.limit);
        self.bytes.extend_from_slice(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A reader that gives at most `limit` bytes per call.
struct Trickle<'a> {
    data: &'a [u8],
    limit: usize,
    calls: usize,
}

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.calls += 1;
        let n = buf.len().min(self.limit).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// A writer that takes `ok` bytes in its first call and fails every call after, counting them.
struct Breaks {
    ok: usize,
    calls: usize,
}

impl Write for Breaks {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        if self.calls == 1 {
            Ok(buf.len().min(self.ok))
        } else {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "the pipe broke"))
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn plain() -> (Lib, tutti_clap::Plugin) {
    let lib = Lib::plain();
    let plugin = make(&lib.entry(), INSTRUMENT);
    (lib, plugin)
}

fn source_io_kind(error: &tutti_clap::Error) -> Option<io::ErrorKind> {
    error
        .source()?
        .downcast_ref::<io::Error>()
        .map(io::Error::kind)
}

#[test]
fn state_round_trips_through_a_vec_and_a_slice() {
    let (lib, mut plugin) = plain();
    let mut bytes = Vec::new();
    plugin.state().unwrap().save(&mut bytes).unwrap();
    assert_eq!(bytes, default_state());
    let saved = lib.of_kind(kind::STATE_SAVED);
    assert_eq!(saved.len(), 1);
    assert_eq!(
        saved[0].i[0], 29,
        "the plugin wrote 201 bytes in chunks of 7"
    );

    plugin.state().unwrap().load(&mut bytes.as_slice()).unwrap();
    assert_eq!(lib.loaded_state(), default_state());
    let loaded = lib.of_kind(kind::STATE_LOADED);
    assert_eq!(loaded[0].i[0], 41 + 1, "chunks of 5, then the end");
    assert_eq!(loaded[0].i[1], 201);
    assert_eq!(loaded[0].i[3], 0, "a read after the end is the end again");
}

#[test]
fn a_save_takes_a_writer_by_value_or_by_mutable_reference() {
    let (_lib, mut plugin) = plain();
    let mut out = b"HEAD".to_vec();
    plugin.state().unwrap().save(&mut out).unwrap();
    assert_eq!(out, [b"HEAD".to_vec(), default_state()].concat());
    let mut fixed = [0u8; 201];
    plugin
        .state()
        .unwrap()
        .save(io::Cursor::new(&mut fixed[..]))
        .unwrap();
    assert_eq!(fixed.to_vec(), default_state());
}

#[test]
fn a_writer_that_takes_part_of_each_chunk_and_is_interrupted_gets_every_byte_once() {
    let (lib, mut plugin) = plain();
    let mut slow = Slow {
        limit: 3,
        calls: 0,
        bytes: Vec::new(),
        interrupted: false,
    };
    plugin.state().unwrap().save(&mut slow).unwrap();
    assert_eq!(slow.bytes, default_state());
    // 201 bytes, 3 per call, and the one call that was interrupted and tried again.
    assert_eq!(slow.calls, 201 / 3 + 1);
    assert_eq!(
        lib.of_kind(kind::STATE_SAVED)[0].i[0],
        201 / 3,
        "the plugin saw only the counts it was given: the interruption never reached it"
    );
}

#[test]
fn a_reader_that_gives_part_of_each_request_is_read_to_the_end() {
    let (lib, mut plugin) = plain();
    let data = default_state();
    let mut trickle = Trickle {
        data: &data,
        limit: 2,
        calls: 0,
    };
    plugin.state().unwrap().load(&mut trickle).unwrap();
    assert_eq!(lib.loaded_state(), data);
    let loaded = lib.of_kind(kind::STATE_LOADED);
    assert_eq!(loaded[0].i[0], 101 + 1);
}

#[test]
fn a_plugin_that_reads_in_any_chunk_size_gets_the_whole_state_and_the_end() {
    for chunk in [1, 2, 64, 201, 4096] {
        let (lib, mut plugin) = plain();
        lib.set_state_chunks(chunk, chunk);
        let mut bytes = Vec::new();
        plugin.state().unwrap().save(&mut bytes).unwrap();
        assert_eq!(bytes, default_state(), "written in chunks of {chunk}");
        plugin.state().unwrap().load(&mut bytes.as_slice()).unwrap();
        assert_eq!(
            lib.loaded_state(),
            default_state(),
            "read in chunks of {chunk}"
        );
    }
}

#[test]
fn a_failing_writer_is_the_errors_source_and_is_not_called_again_even_if_the_plugin_goes_on() {
    let (lib, mut plugin) = plain();
    let mut writer = Breaks { ok: 7, calls: 0 };
    let error = plugin.state().unwrap().save(&mut writer).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    assert_eq!(source_io_kind(&error), Some(io::ErrorKind::BrokenPipe));
    assert_eq!(error.source().unwrap().to_string(), "the pipe broke");
    assert_eq!(writer.calls, 2, "the plugin stopped at its first -1");

    // A plugin that ignores the -1, writes on and says it saved: the state is still incomplete.
    lib.set_fault(fault::STATE_IGNORE_ERRORS);
    let _ = lib.records();
    let mut writer = Breaks { ok: 7, calls: 0 };
    let error = plugin.state().unwrap().save(&mut writer).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::Io,
        "an I/O failure is an error whatever the plugin says"
    );
    assert_eq!(source_io_kind(&error), Some(io::ErrorKind::BrokenPipe));
    assert_eq!(
        writer.calls, 2,
        "the writer is never reached after its failure"
    );
    assert_eq!(
        lib.of_kind(kind::STATE_SAVED)[0].i[0],
        29,
        "the plugin did go on writing, and was answered -1 each time"
    );
}

struct BadReader {
    calls: usize,
}

impl Read for BadReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.calls += 1;
        if self.calls == 1 {
            buf[..3].fill(9);
            Ok(3)
        } else {
            Err(io::Error::new(io::ErrorKind::UnexpectedEof, "cut short"))
        }
    }
}

#[test]
fn a_failing_reader_is_the_errors_source() {
    let (_lib, mut plugin) = plain();
    let mut reader = BadReader { calls: 0 };
    let error = plugin.state().unwrap().load(&mut reader).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    assert_eq!(source_io_kind(&error), Some(io::ErrorKind::UnexpectedEof));
    assert_eq!(reader.calls, 2);
}

struct Stuck;

impl Write for Stuck {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Ok(0)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Overfull;

impl Write for Overfull {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len() + 1)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_writer_that_takes_nothing_or_claims_more_than_it_was_given_is_a_failure_not_a_hang() {
    let (_lib, mut plugin) = plain();
    let error = plugin.state().unwrap().save(&mut Stuck).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    assert_eq!(source_io_kind(&error), Some(io::ErrorKind::WriteZero));
    let error = plugin.state().unwrap().save(&mut Overfull).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    assert_eq!(source_io_kind(&error), Some(io::ErrorKind::Other));
}

struct PanicsWriting;

impl Write for PanicsWriting {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        panic!("the writer is broken")
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct PanicsReading;

impl Read for PanicsReading {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        panic!("the reader is broken")
    }
}

#[test]
fn a_panic_in_the_writer_or_reader_is_caught_counted_and_reported() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let (_lib, mut plugin) = plain();
    let error = plugin
        .state()
        .unwrap()
        .save(&mut PanicsWriting)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Panicked);
    assert!(
        error
            .source()
            .unwrap()
            .to_string()
            .contains("the writer is broken"),
        "{:?}",
        error.source()
    );
    assert_eq!(plugin.counts().panics, 1);
    let error = plugin
        .state()
        .unwrap()
        .load(&mut PanicsReading)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Panicked);
    assert!(
        error
            .source()
            .unwrap()
            .to_string()
            .contains("the reader is broken")
    );
    assert_eq!(plugin.counts().panics, 2);
    std::panic::set_hook(previous);
}

#[test]
fn a_plugin_that_returns_false_is_a_refusal_without_a_source() {
    let (lib, mut plugin) = plain();
    lib.set_fault(fault::STATE_REFUSES);
    let error = plugin.state().unwrap().save(&mut Vec::new()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert!(error.source().is_none());
}

#[test]
fn a_plugin_without_the_extension_has_no_state_view() {
    let (lib, mut plugin) = plain();
    lib.set_exts(ext::ALL & !ext::STATE & !ext::STATE_CONTEXT, 0);
    assert!(plugin.state().is_none());
    assert!(plugin.state_context().is_none());
}

#[test]
fn state_context_writes_and_reads_with_the_context_it_was_given() {
    let (lib, mut plugin) = plain();
    for (context, raw) in [
        (StateContext::ForPreset, 1u8),
        (StateContext::ForDuplicate, 2),
        (StateContext::ForProject, 3),
    ] {
        let _ = lib.records();
        let mut bytes = Vec::new();
        plugin
            .state_context()
            .unwrap()
            .save(&mut bytes, context)
            .unwrap();
        assert_eq!(bytes[0], raw, "the plugin saw context {raw}");
        assert_eq!(bytes[1..], default_state());
        let saved = lib.of_kind(kind::STATE_SAVED);
        assert_eq!((saved[0].i[1], saved[0].i[2]), (i64::from(raw), 1));

        // The state may be loaded for another context.
        plugin
            .state_context()
            .unwrap()
            .load(&mut bytes.as_slice(), StateContext::ForProject)
            .unwrap();
        let loaded = lib.of_kind(kind::STATE_LOADED);
        assert_eq!((loaded[0].i[2], loaded[0].i[4]), (3, 1));
        assert_eq!(lib.loaded_state(), bytes);
    }
}

#[test]
fn state_context_has_the_same_stream_failures() {
    let (_lib, mut plugin) = plain();
    let mut writer = Breaks { ok: 2, calls: 0 };
    let error = plugin
        .state_context()
        .unwrap()
        .save(&mut writer, StateContext::ForPreset)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    assert_eq!(source_io_kind(&error), Some(io::ErrorKind::BrokenPipe));
    let error = plugin
        .state_context()
        .unwrap()
        .load(&mut BadReader { calls: 0 }, StateContext::ForDuplicate)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
}

#[test]
fn an_empty_state_saves_no_write_and_loads_as_the_end_at_once() {
    let (lib, mut plugin) = plain();
    lib.set_state(&[]);
    let mut bytes = Vec::new();
    plugin.state().unwrap().save(&mut bytes).unwrap();
    assert!(bytes.is_empty());
    assert_eq!(lib.of_kind(kind::STATE_SAVED)[0].i[0], 0, "no write call");
    plugin.state().unwrap().load(&mut io::empty()).unwrap();
    assert!(lib.loaded_state().is_empty());
    assert_eq!(
        lib.of_kind(kind::STATE_LOADED)[0].i[0],
        1,
        "one read, which is the end"
    );
}

#[test]
fn a_stream_misused_by_the_plugin_is_an_error_even_if_the_plugin_ignores_it_and_says_it_succeeded()
{
    for (name, bit) in [
        ("a null buffer", fault::STATE_NULL_BUFFER),
        ("another thread", fault::STATE_FROM_THREAD),
    ] {
        let (lib, mut plugin) = plain();
        lib.set_fault(bit);
        let error = plugin.state().unwrap().save(&mut Vec::new()).unwrap_err();
        assert!(
            error.kind() == ErrorKind::Malformed,
            "save, {name}: {error:?}"
        );
        let error = plugin
            .state()
            .unwrap()
            .load(&mut default_state().as_slice())
            .unwrap_err();
        assert!(
            error.kind() == ErrorKind::Malformed,
            "load, {name}: {error:?}"
        );
    }
}

#[test]
fn a_null_buffer_and_another_thread_are_the_plugins_malformed_use_of_the_stream() {
    let (lib, mut plugin) = plain();
    lib.set_fault(fault::STATE_NULL_BUFFER);
    let error = plugin.state().unwrap().save(&mut Vec::new()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    lib.set_fault(fault::STATE_FROM_THREAD);
    let error = plugin.state().unwrap().save(&mut Vec::new()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
}

#[test]
fn a_reader_that_fails_is_an_error_even_if_the_plugin_ignores_it_and_returns_true() {
    let (lib, mut plugin) = plain();
    lib.set_fault(fault::STATE_IGNORE_ERRORS);
    let error = plugin
        .state()
        .unwrap()
        .load(&mut BadReader { calls: 0 })
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    assert_eq!(source_io_kind(&error), Some(io::ErrorKind::UnexpectedEof));
}

/// A reader that checks the buffer it is given is zeroed and no longer than 64 KiB.
struct Checks<'a> {
    data: &'a [u8],
    longest: usize,
}

impl Read for Checks<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        assert!(
            buf.iter().all(|&b| b == 0),
            "the plugin's uninitialised bytes reached the reader"
        );
        self.longest = self.longest.max(buf.len());
        let n = buf.len().min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

#[test]
fn the_reader_gets_zeroed_buffers_of_at_most_64_kib_and_the_plugin_still_reads_everything() {
    let (lib, mut plugin) = plain();
    let data: Vec<u8> = (0..150_000u32).map(|i| (i % 251) as u8).collect();
    // The plugin asks for 200 000 bytes at a time, into a buffer it filled with 0xAA.
    lib.set_state_chunks(200_000, 200_000);
    let mut reader = Checks {
        data: &data,
        longest: 0,
    };
    plugin.state().unwrap().load(&mut reader).unwrap();
    assert_eq!(lib.loaded_state(), data);
    assert_eq!(reader.longest, 64 * 1024);
}
