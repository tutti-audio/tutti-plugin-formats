//! `iplugincompatibility.h`: `IPluginCompatibility`, the JSON that says which older plugin classes a class
//! replaces.
//!
//! A module's `moduleinfo.json` carries the same information, and a host that finds one ignores this class
//! (the header says so); applying it is the app's. [`PluginCompatibility::json`] writes the class's JSON
//! into a stream; the binding does not parse it.

use std::io::{Seek, Write};

use tutti_rt_main_thread::MainThreadMarker;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::{IPluginCompatibility, IPluginCompatibilityTrait};

use crate::error::{Error, Operation};
use crate::factory::{Category, Factory};
use crate::id::ClassId;
use crate::stream::StreamHandle;

/// A plugin compatibility class made from a factory.
pub struct PluginCompatibility {
    object: ComPtr<IPluginCompatibility>,
    main: tutti_rt_main_thread::MainThreadId,
}

impl std::fmt::Debug for PluginCompatibility {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginCompatibility")
            .finish_non_exhaustive()
    }
}

impl PluginCompatibility {
    /// Creates the compatibility object of the class `class`, whose [`Category`] is
    /// [`PluginCompatibility`](Category::PluginCompatibility).
    ///
    /// # Errors
    ///
    /// `Operation::Compatibility`: [`ErrorKind::NotFound`](crate::ErrorKind::NotFound) when the factory has no such class,
    /// [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported) when the class is no `IPluginCompatibility`.
    pub fn new(
        factory: &Factory<'_>,
        class: &ClassId,
        main: MainThreadMarker,
    ) -> Result<Self, Error> {
        let object = factory
            .raw_create::<IPluginCompatibility>(class)
            .map_err(|e| Error::new(Operation::Compatibility, e.kind(), e.reason()))?;
        Ok(Self {
            object,
            main: main.thread(),
        })
    }

    /// Writes the class's compatibility JSON into `out`.
    ///
    /// # Errors
    ///
    /// `Operation::Compatibility`: [`ErrorKind::Io`] when `out` fails, [`ErrorKind::Panicked`] when it
    /// panics, [`ErrorKind::Refused`] when the plugin declines.
    pub fn json(&mut self, out: &mut (impl Write + Seek)) -> Result<(), Error> {
        let stream = StreamHandle::writer(out, self.main, None);
        // SAFETY: the stream's `IBStream` is valid while `stream` lives.
        let r = unsafe { self.object.getCompatibilityJSON(stream.as_ptr()) };
        stream.finish(
            Operation::Compatibility,
            crate::tresult::read(r) == crate::tresult::Reading::Ok,
            (
                "the output stream failed",
                "the output stream panicked",
                "the plugin declined to give its compatibility JSON",
            ),
        )
    }
}

#[allow(dead_code)]
fn _category(_: Category) {}
