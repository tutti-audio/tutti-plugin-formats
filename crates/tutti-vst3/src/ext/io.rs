//! Private: a plugin call that fills or reads one `IBStream`, then written to or read from the caller's.

use std::io::{Read, Write};
use std::sync::Arc;

use tutti_vst3_sys::Steinberg::{IBStream, tresult};

use crate::error::{Call, Error};
use crate::ext::unit::MAX_PROGRAM_DATA_LEN;
use crate::plugin::Parts;
use crate::stream::{StreamHandle, read_all, write_all};
use crate::tresult::only_ok;

/// What the three kinds of failure of a stream say, and a refusal.
pub(crate) type Reasons = (&'static str, &'static str, &'static str);

/// Runs `call` with a stream the plugin writes into, then writes what it wrote to `out`. Only `kResultOk` is
/// success, and `out` is written only then.
pub(crate) fn save(
    parts: &Parts<'_>,
    operation: Call,
    reasons: Reasons,
    out: &mut dyn Write,
    call: impl FnOnce(*mut IBStream) -> tresult,
) -> Result<(), Error> {
    let stream = StreamHandle::writer(parts.main.thread(), Some(Arc::clone(parts.shared)), None);
    let answer = call(stream.as_ptr());
    let bytes = stream.finish(operation)?;
    only_ok(operation, answer, reasons.2)?;
    write_all(out, &bytes, operation, reasons)
}

/// Reads `reader` to its end (`MAX_PROGRAM_DATA_LEN` at most) before the plugin is called, then runs `call` with a
/// stream that replays the bytes, so the plugin may seek in them and a failing reader leaves the plugin as it
/// was. A blob over `MAX_PROGRAM_DATA_LEN` is `InvalidInput` with `too_long`. Only `kResultOk` is success.
pub(crate) fn load(
    parts: &Parts<'_>,
    operation: Call,
    reasons: Reasons,
    too_long: &'static str,
    reader: &mut dyn Read,
    call: impl FnOnce(*mut IBStream) -> tresult,
) -> Result<(), Error> {
    let bytes = read_all(
        reader,
        MAX_PROGRAM_DATA_LEN,
        operation,
        (reasons.0, reasons.1, too_long),
    )?;
    let stream = StreamHandle::reader(
        bytes,
        parts.main.thread(),
        Some(Arc::clone(parts.shared)),
        None,
    );
    let answer = call(stream.as_ptr());
    stream.finish(operation)?;
    only_ok(operation, answer, reasons.2)
}
