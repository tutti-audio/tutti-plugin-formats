//! `iplugincompatibility.h`: `IPluginCompatibility`, the JSON that says which older plugin classes a class
//! replaces.
//!
//! A module's `moduleinfo.json` carries the same information, and a host that finds one ignores this class
//! (the header says so); applying it is the app's. [`PluginCompatibility::json`] writes the class's JSON
//! into a stream; the binding does not parse it.
//!
//! # Using it
//!
//! 1. Find a class whose [`Category`](crate::factory::Category) is [`Category::PluginCompatibility`](crate::factory::Category::PluginCompatibility) among
//!    [`Factory::class_infos`].
//! 2. [`PluginCompatibility::new`] creates it from the factory, on the main thread.
//! 3. [`json`](PluginCompatibility::json) writes the JSON into any `Write + Seek` (a `Cursor<Vec<u8>>`). The
//!    plugin writes through the stream during the call only; the call returns when it has written all of it,
//!    and may be repeated.
//!
//! # Examples
//!
//! ```no_run
//! use std::io::Cursor;
//! use tutti_vst3::compat::PluginCompatibility;
//! use tutti_vst3::factory::Category;
//! use tutti_vst3::module::Module;
//! use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
//!
//! let main = MainThreadMarker::new().expect("on the main thread");
//! let module = Module::open(main, "/usr/lib/vst3/Example.vst3")?;
//! let factory = module.factory(main);
//! for class in factory.class_infos()? {
//!     let class = class?;
//!     if class.category == Category::PluginCompatibility {
//!         let mut compat = PluginCompatibility::new(&factory, &class.id, main)?;
//!         let mut json = Cursor::new(Vec::new());
//!         compat.json(&mut json)?;
//!         println!("{}", String::from_utf8_lossy(json.get_ref()));
//!     }
//! }
//! # Ok::<(), tutti_vst3::Error>(())
//! ```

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
    /// Creates the compatibility object of the class `class`, whose [`Category`](crate::factory::Category) is
    /// [`PluginCompatibility`](crate::factory::Category::PluginCompatibility).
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
