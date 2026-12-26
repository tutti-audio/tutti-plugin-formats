use std::io::Write;

use tutti_rt_main_thread::MainThreadMarker;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::{IPluginCompatibility, IPluginCompatibilityTrait};

use crate::error::{Call, Error, ErrorKind};
use crate::factory::Factory;
use crate::id::ClassId;
use crate::stream::{StreamHandle, write_all};

/// The object of a module that lists which older plugins its classes replace.
///
/// A host reads it when a project asks for a plugin that is no longer installed. The answer is a
/// JSON text (`IPluginCompatibility::getCompatibilityJSON`). With the `moduleinfo` feature,
/// `Module::compatibility` reads that text for you.
///
/// A module's `moduleinfo.json` carries the same information, and a host that finds one ignores
/// this class (the header says so). `Module::compatibility` does both and gives the entries.
/// Applying them is your app's.
///
/// The header is `iplugincompatibility.h`. [`json`](PluginCompatibility::json) may be called again.
///
/// # Examples
///
/// Reading the JSON of the test plugin's compatibility class:
///
/// ```
/// use tutti_vst3::{Category, PluginCompatibility};
/// # use tutti_vst3::Module;
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, tutti_vst3_test_plugin::library_path())?;
/// # let factory = module.factory(main);
///
/// // The class is marked by its category, not by its name.
/// let class = factory
///     .class_infos()?
///     .filter_map(Result::ok)
///     .find(|class| class.category == Category::PluginCompatibility)
///     .ok_or("no compatibility class")?;
///
/// let mut compatibility = PluginCompatibility::new(main, &factory, &class.id)?;
/// let mut json = Vec::new();
/// compatibility.json(&mut json)?;
/// assert!(!json.is_empty());
/// # Ok(())
/// # }
/// ```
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
    /// Creates the compatibility object of the class `class`, on the main thread.
    ///
    /// The class's [`Category`](crate::Category) is
    /// [`PluginCompatibility`](crate::Category::PluginCompatibility).
    ///
    /// # Errors
    ///
    /// The reason starts "read the compatibility information".
    ///
    /// - [`ErrorKind::NotFound`] if the factory has no such class.
    /// - [`ErrorKind::Unsupported`] if the class is no `IPluginCompatibility`.
    /// - For any other failure of `createInstance`, the kind its answer names, as
    ///   [`Factory::create_plugin`] lists.
    ///
    /// See [`PluginCompatibility`] for an example.
    pub fn new(
        main: MainThreadMarker,
        factory: &Factory<'_>,
        class: &ClassId,
    ) -> Result<Self, Error> {
        let object = factory
            .raw_create::<IPluginCompatibility>(class)
            .map_err(|e| e.in_call(Call::Compatibility))?;
        Ok(Self {
            object,
            main: main.thread(),
        })
    }

    /// Writes the class's compatibility JSON to `out`.
    ///
    /// `out` is written only once the plugin has given all of the text. It is not touched when the
    /// plugin fails.
    ///
    /// # Errors
    ///
    /// The reason starts "read the compatibility information".
    ///
    /// - [`ErrorKind::Io`] if `out` fails. The I/O error is the source.
    /// - [`ErrorKind::Panicked`] if `out` panics.
    /// - [`ErrorKind::Malformed`] if the plugin misuses the stream or writes more than
    ///   [`MAX_BLOB_LEN`](crate::MAX_BLOB_LEN) bytes.
    /// - [`ErrorKind::Refused`] if the plugin does not answer `kResultOk`.
    ///
    /// See [`PluginCompatibility`] for an example.
    pub fn json(&mut self, mut out: impl Write) -> Result<(), Error> {
        let reasons = (
            "the output stream failed",
            "the output stream panicked",
            "the plugin declined to give its compatibility JSON",
        );
        let stream = StreamHandle::writer(self.main, None, None);
        // SAFETY: the stream's `IBStream` is valid while `stream` lives.
        let r = unsafe { self.object.getCompatibilityJSON(stream.as_ptr()) };
        let json = stream.finish(Call::Compatibility)?;
        if crate::tresult::read(r) != crate::tresult::Reading::Ok {
            return Err(Error::new(
                Call::Compatibility,
                ErrorKind::Refused,
                reasons.2,
            ));
        }
        write_all(&mut out, &json, Call::Compatibility, reasons)
    }
}
