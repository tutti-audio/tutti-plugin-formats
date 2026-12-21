use std::io::{Seek, Write};

use tutti_rt_main_thread::MainThreadMarker;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::{IPluginCompatibility, IPluginCompatibilityTrait};

#[cfg(doc)]
use crate::error::ErrorKind;
use crate::error::{Call, Error};
use crate::factory::Factory;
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
            .field("object", &self.object.as_ptr())
            .finish_non_exhaustive()
    }
}

impl PluginCompatibility {
    /// Creates the compatibility object of the class `class`, whose [`Category`](crate::Category) is
    /// [`PluginCompatibility`](crate::Category::PluginCompatibility).
    ///
    /// # Errors
    ///
    /// "read the compatibility information": [`ErrorKind::NotFound`] when the factory has no such class,
    /// [`ErrorKind::Unsupported`] when the class is no `IPluginCompatibility`; for any other failure of
    /// `createInstance` the kind its answer names (as [`Factory::create_plugin`] lists).
    pub fn new(
        factory: &Factory<'_>,
        class: &ClassId,
        main: MainThreadMarker,
    ) -> Result<Self, Error> {
        let object = factory
            .raw_create::<IPluginCompatibility>(class)
            .map_err(|e| e.in_call(Call::Compatibility))?;
        Ok(Self {
            object,
            main: main.thread(),
        })
    }

    /// Writes the class's compatibility JSON into `out`.
    ///
    /// # Errors
    ///
    /// "read the compatibility information": [`ErrorKind::Io`] when `out` fails (the error is the source),
    /// [`ErrorKind::Panicked`] when it panics, [`ErrorKind::Malformed`] when the plugin uses the stream from
    /// another thread, [`ErrorKind::Refused`] when the plugin does not answer `kResultOk`.
    pub fn json(&mut self, out: &mut (impl Write + Seek)) -> Result<(), Error> {
        let stream = StreamHandle::writer(out, self.main, None, None);
        // SAFETY: the stream's `IBStream` is valid while `stream` lives.
        let r = unsafe { self.object.getCompatibilityJSON(stream.as_ptr()) };
        stream.finish(
            Call::Compatibility,
            crate::tresult::read(r) == crate::tresult::Reading::Ok,
            (
                "the output stream failed",
                "the output stream panicked",
                "the plugin declined to give its compatibility JSON",
            ),
        )
    }
}
