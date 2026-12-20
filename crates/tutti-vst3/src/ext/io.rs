//! Private: a plugin call that fills or reads one `IBStream`, run over the app's writer or reader.

use std::io::{Cursor, Read};
use std::sync::Arc;

use tutti_vst3_sys::Steinberg::{IBStream, tresult};

use crate::error::{Error, Operation};
use crate::plugin::Parts;
use crate::stream::{StreamHandle, WriteSeek, read_all};
use crate::tresult::only_ok;

/// What the three kinds of failure of a stream say, and a refusal.
pub(crate) type Reasons = (&'static str, &'static str, &'static str);

/// The most bytes of one blob a call reads from the app's reader: 256 MiB, as a state's.
pub(crate) const MAX_BLOB_LEN: usize = crate::ext::state::MAX_BLOB_LEN;

/// Runs `call` with a stream the plugin writes into `out`. The first failure of the stream is the error, else
/// the plugin's answer is the value: the caller reads it.
pub(crate) fn save_answer(
    parts: &Parts<'_>,
    operation: Operation,
    reasons: Reasons,
    out: &mut dyn WriteSeek,
    call: impl FnOnce(*mut IBStream) -> tresult,
) -> Result<tresult, Error> {
    let stream = StreamHandle::writer(
        out,
        parts.main.thread(),
        Some(Arc::clone(parts.shared)),
        None,
    );
    let answer = call(stream.as_ptr());
    stream.finish(operation, true, reasons)?;
    Ok(answer)
}

/// [`save_answer`], where only `kResultOk` is success.
pub(crate) fn save(
    parts: &Parts<'_>,
    operation: Operation,
    reasons: Reasons,
    out: &mut dyn WriteSeek,
    call: impl FnOnce(*mut IBStream) -> tresult,
) -> Result<(), Error> {
    let answer = save_answer(parts, operation, reasons, out, call)?;
    only_ok(operation, answer, reasons.2)
}

/// Reads `reader` to its end (`MAX_BLOB_LEN` at most) before the plugin is called, then runs `call` with a
/// stream that replays the bytes, so the plugin may seek in them and a failing reader leaves the plugin as it
/// was. A blob over `MAX_BLOB_LEN` is `InvalidInput` with `too_long`. Only `kResultOk` is success.
pub(crate) fn load(
    parts: &Parts<'_>,
    operation: Operation,
    reasons: Reasons,
    too_long: &'static str,
    reader: &mut dyn Read,
    call: impl FnOnce(*mut IBStream) -> tresult,
) -> Result<(), Error> {
    let bytes = read_all(
        reader,
        MAX_BLOB_LEN,
        operation,
        (reasons.0, reasons.1, too_long),
    )?;
    let mut cursor = Cursor::new(bytes.as_slice());
    let stream = StreamHandle::reader(
        &mut cursor,
        parts.main.thread(),
        Some(Arc::clone(parts.shared)),
        None,
    );
    let answer = call(stream.as_ptr());
    stream.finish(operation, true, reasons)?;
    only_ok(operation, answer, reasons.2)
}
