use std::borrow::Cow;
use std::ffi::{CStr, CString, c_char};
use std::fmt;
use std::io::{Read, Write};
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::ptr::NonNull;

use clap_sys::factory::draft::plugin_state_converter::{
    CLAP_PLUGIN_STATE_CONVERTER_FACTORY_ID, clap_plugin_state_converter,
    clap_plugin_state_converter_descriptor, clap_plugin_state_converter_factory,
};
use tutti_param::ParamId;

use crate::entry::Entry;
use crate::error::{Error, ErrorKind};
use crate::ext::Indices;
use crate::stream::{InStream, OutStream};
use crate::universal_plugin_id::UniversalPluginId;
use crate::version::Version;

/// What a converter is (`clap_plugin_state_converter_descriptor`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct StateConverterDescriptor {
    /// The CLAP version the converter was built against.
    pub clap_version: Version,
    /// The plugin whose state the converter reads.
    pub src_plugin_id: UniversalPluginId,
    /// The plugin whose state the converter writes.
    pub dst_plugin_id: UniversalPluginId,
    /// The converter's id, for [`PluginStateConverterFactory::create`].
    pub id: String,
    /// The displayable name.
    pub name: String,
    /// The converter's vendor.
    pub vendor: Option<String>,
    /// The converter's version.
    pub version: Option<String>,
    /// What the converter does.
    pub description: Option<String>,
}

/// Converts another plugin's saved state, so that an old project opens with the plugin replacing
/// it.
///
/// A *converter* reads the state of one plugin and writes that of another. Get the factory with
/// [`Entry::plugin_state_converter_factory`](crate::Entry::plugin_state_converter_factory). This is
/// `clap_plugin_state_converter_factory`, a draft.
///
/// # Examples
///
/// Finding a converter and using it:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_clap_test_plugin::library_path();
/// # // The test plugin offers its draft extensions only when told to.
/// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
/// # let test = unsafe { libloading::Library::new(&path) }?;
/// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
/// # offer(0x7FFF);
/// # let entry = Entry::open(&path)?;
/// let factory = entry.plugin_state_converter_factory().ok_or("no converters")?;
/// let descriptor = factory.descriptors().next().ok_or("none listed")??;
/// assert_eq!((descriptor.name.as_str(), descriptor.vendor.as_deref()), ("Converter", Some("Acme")));
///
/// let converter = factory.create(&descriptor.id)?;
/// let mut converted = Vec::new();
/// converter.convert_state(&b"abc"[..], &mut converted)?;
/// assert_eq!(converted, b"cba"); // this test converter reverses the bytes
/// # Ok(())
/// # }
/// ```
///
/// Upgrading a saved state:
///
/// ```no_run
/// use tutti_clap::Entry;
///
/// // Convert a saved state of the plugin `old_id` into the state of the plugin that replaced it.
/// fn upgrade(entry: &Entry, old_id: &str, saved: &[u8]) -> Result<Option<Vec<u8>>, tutti_clap::Error> {
///     let Some(factory) = entry.plugin_state_converter_factory() else { return Ok(None) };
///     for descriptor in factory.descriptors() {
///         let descriptor = descriptor?;
///         if descriptor.src_plugin_id.id == old_id {
///             let converter = factory.create(&descriptor.id)?;
///             let mut converted = Vec::new();
///             converter.convert_state(saved, &mut converted)?;
///             return Ok(Some(converted));
///         }
///     }
///     Ok(None)
/// }
/// # let _ = upgrade;
/// ```
///
/// # Using it
///
/// A vendor that replaces a plugin (a rewrite, a rename, a move from another format) can ship a
/// converter, so a project that uses the old plugin opens with the new one and keeps its settings.
///
/// 1. List the converters with [`descriptors`](Self::descriptors). Pick the one whose
///    [`src_plugin_id`](StateConverterDescriptor::src_plugin_id) is the plugin the project saved;
///    [`dst_plugin_id`](StateConverterDescriptor::dst_plugin_id) is the one it writes.
/// 2. [`create`](Self::create) it by the descriptor's id.
/// 3. [`convert_state`](StateConverter::convert_state) gives the state of the destination plugin,
///    for its [`PluginState::load`](crate::PluginState::load). Map automation with
///    [`convert_normalized_value`](StateConverter::convert_normalized_value) or
///    [`convert_plain_value`](StateConverter::convert_plain_value).
///
/// The host has no flag or event for this factory. A [`StateConverter`] is dropped on the thread
/// that made it, and keeps the library loaded until then. A conversion takes `&self`, is
/// `[thread-safe]`, and **blocks** for as long as the converter and the stream's `read` and `write`
/// take.
///
/// # Threads
///
/// It is `Send + Sync`: plugin-state-converter.h makes its methods `[thread-safe]`. The
/// [`StateConverter`] it makes is `!Send`, and so is the [`ConverterDescriptors`] iterator.
#[derive(Debug)]
pub struct PluginStateConverterFactory<'a> {
    raw: NonNull<clap_plugin_state_converter_factory>,
    entry: &'a Entry,
}

// SAFETY: the factory is a static of the library, which the borrowed `Entry` keeps loaded, and CLAP makes
// its methods `[thread-safe]`; `Entry` is `Send + Sync`, so the shared borrow of it is too.
unsafe impl Send for PluginStateConverterFactory<'_> {}
// SAFETY: as above.
unsafe impl Sync for PluginStateConverterFactory<'_> {}

impl Entry {
    /// The library's state converter factory (`clap.plugin-state-converter-factory/1`), `None` when
    /// it has none. `get_factory` is `[thread-safe]`; [`PluginStateConverterFactory`] shows its
    /// use.
    #[must_use]
    #[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
    pub fn plugin_state_converter_factory(&self) -> Option<PluginStateConverterFactory<'_>> {
        let raw = self.raw_factory(CLAP_PLUGIN_STATE_CONVERTER_FACTORY_ID)?;
        Some(PluginStateConverterFactory {
            raw: raw.non_null().cast(),
            entry: self,
        })
    }
}

unsafe fn optional(s: *const c_char) -> Result<Option<String>, Error> {
    if s.is_null() {
        return Ok(None);
    }
    // SAFETY: by the caller's contract.
    unsafe { CStr::from_ptr(s) }
        .to_str()
        .map(|t| Some(t.to_owned()))
        .map_err(|e| {
            Error::with_source(
                ErrorKind::Malformed,
                "read a converter descriptor",
                "a descriptor's text is not UTF-8",
                e,
            )
        })
}

impl<'a> PluginStateConverterFactory<'a> {
    fn vtable(&self) -> &clap_plugin_state_converter_factory {
        // SAFETY: the factory is a static of the library, which the borrowed `Entry` keeps loaded.
        unsafe { self.raw.as_ref() }
    }

    /// The converters' descriptors, in index order (`[thread-safe]`): the count is read now, and
    /// each item asks the factory for one index. An index the factory counted and then refuses, or
    /// a descriptor that breaks a rule (no id or name, a text that is not UTF-8), is an
    /// [`ErrorKind::Malformed`] `Err`, as a refused entry of `fs::read_dir` is. A factory with no
    /// `count` has no descriptors.
    pub fn descriptors(&self) -> ConverterDescriptors<'_> {
        let end = self.vtable().count.map_or(0, |count| {
            // SAFETY: the factory's own function with its own pointer; CLAP makes it thread-safe.
            unsafe { count(self.raw.as_ptr()) }
        });
        ConverterDescriptors {
            raw: self.raw,
            get: self.vtable().get_descriptor,
            indices: Indices::new(end, "read a converter descriptor"),
            _borrow: PhantomData,
        }
    }

    /// Creates the converter `converter_id` (`[thread-safe]`): a descriptor's
    /// [`id`](StateConverterDescriptor::id).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when the id holds a NUL; [`ErrorKind::Refused`] when the factory
    /// has no converter of that id (it returns null); [`ErrorKind::Malformed`] when the factory has
    /// no `create`.
    ///
    /// # Examples
    ///
    /// An id the factory does not have is refused:
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_clap_test_plugin::library_path();
    /// # // The test plugin offers its draft extensions only when told to.
    /// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
    /// # let test = unsafe { libloading::Library::new(&path) }?;
    /// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
    /// # offer(0x7FFF);
    /// # let entry = Entry::open(&path)?;
    /// use tutti_clap::ErrorKind;
    ///
    /// let factory = entry.plugin_state_converter_factory().ok_or("no converters")?;
    /// let unknown = factory.create("missing");
    /// assert_eq!(unknown.unwrap_err().kind(), ErrorKind::Refused);
    /// # Ok(())
    /// # }
    /// ```
    pub fn create(&self, converter_id: &str) -> Result<StateConverter, Error> {
        let id = CString::new(converter_id).map_err(|e| {
            Error::with_source(
                ErrorKind::InvalidInput,
                "create a converter",
                "the id holds a NUL",
                e,
            )
        })?;
        let create = self.vtable().create.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                "create a converter",
                "the factory has no create",
            )
        })?;
        // SAFETY: the factory's own function with its own pointer and a NUL-terminated id.
        let raw = unsafe { create(self.raw.as_ptr(), id.as_ptr()) };
        let raw = NonNull::new(raw).ok_or_else(|| {
            Error::new(
                ErrorKind::Refused,
                "create a converter",
                "the factory has no such converter",
            )
        })?;
        Ok(StateConverter {
            raw,
            _entry: self.entry.clone(),
        })
    }
}

/// The descriptors of a factory: [`PluginStateConverterFactory::descriptors`].
#[derive(Clone)]
pub struct ConverterDescriptors<'a> {
    raw: NonNull<clap_plugin_state_converter_factory>,
    get: Option<
        unsafe extern "C" fn(
            *const clap_plugin_state_converter_factory,
            u32,
        ) -> *const clap_plugin_state_converter_descriptor,
    >,
    indices: Indices,
    _borrow: PhantomData<&'a ()>,
}

impl fmt::Debug for ConverterDescriptors<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConverterDescriptors")
            .field("remaining", &self.indices.len())
            .finish_non_exhaustive()
    }
}

impl Iterator for ConverterDescriptors<'_> {
    type Item = Result<StateConverterDescriptor, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let index = match self.indices.next()? {
            Ok(index) => index,
            Err(error) => return Some(Err(error)),
        };
        let malformed =
            |what| Error::new(ErrorKind::Malformed, "read a converter descriptor", what);
        let Some(get) = self.get else {
            return Some(Err(malformed("the factory has no get_descriptor")));
        };
        // SAFETY: the factory's own function; `get_descriptor` is `[thread-safe]`.
        let d = unsafe { get(self.raw.as_ptr(), index) };
        // SAFETY: a non-null descriptor and its strings are valid while the library is loaded.
        let Some(d) = (unsafe { d.as_ref() }) else {
            return Some(Err(malformed(
                "the factory refused a descriptor it counted",
            )));
        };
        let missing = || {
            Error::new(
                ErrorKind::Malformed,
                "read a converter descriptor",
                "a descriptor has no id or name",
            )
        };
        // SAFETY: as above, for every string of the descriptor.
        Some(unsafe {
            (|| {
                Ok(StateConverterDescriptor {
                    clap_version: Version::from_raw(d.clap_version),
                    src_plugin_id: UniversalPluginId::read(
                        "read a converter descriptor",
                        &d.src_plugin_id,
                    )?,
                    dst_plugin_id: UniversalPluginId::read(
                        "read a converter descriptor",
                        &d.dst_plugin_id,
                    )?,
                    id: optional(d.id)?.ok_or_else(missing)?,
                    name: optional(d.name)?.ok_or_else(missing)?,
                    vendor: optional(d.vendor)?,
                    version: optional(d.version)?,
                    description: optional(d.description)?,
                })
            })()
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.indices.size_hint()
    }
}

impl ExactSizeIterator for ConverterDescriptors<'_> {}
impl FusedIterator for ConverterDescriptors<'_> {}

/// A state converter (`clap_plugin_state_converter`): destroyed when dropped. It holds the library
/// loaded.
///
/// Its conversions are `[thread-safe]`, so they take `&self`. It is `!Send`:
/// plugin-state-converter.h does not say `destroy` may run on any thread, so the converter is
/// dropped on the thread that made it.
///
/// ```compile_fail,E0277
/// fn is_send<T: Send>() {}
/// is_send::<tutti_clap::StateConverter>();
/// ```
pub struct StateConverter {
    raw: NonNull<clap_plugin_state_converter>,
    _entry: Entry,
}

impl fmt::Debug for StateConverter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StateConverter").finish_non_exhaustive()
    }
}

impl StateConverter {
    fn vtable(&self) -> &clap_plugin_state_converter {
        // SAFETY: the converter lives until `destroy`, which `drop` calls last.
        unsafe { self.raw.as_ref() }
    }

    /// Reads a state from `src` and writes its conversion to `dst` (`[thread-safe]`).
    ///
    /// This **blocks** the calling thread for the length of the converter's call, which includes
    /// every `read` and `write` it makes. After a failure `src` may be partly read and `dst` may
    /// hold part of a state; discard it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`], whose [reason](Error::reason) carries the converter's error text
    /// when it gave one; [`ErrorKind::Io`] or [`ErrorKind::Panicked`] when `src` or `dst` failed or
    /// panicked (the first failure; the converter's answer does not matter then);
    /// [`ErrorKind::Malformed`] when the converter has no `convert_state`.
    ///
    /// # Examples
    ///
    /// See [`PluginStateConverterFactory`] for an example.
    pub fn convert_state(&self, mut src: impl Read, mut dst: impl Write) -> Result<(), Error> {
        self.convert_stream(&mut src, &mut dst)
    }

    fn convert_stream(&self, src: &mut dyn Read, dst: &mut dyn Write) -> Result<(), Error> {
        const CALL: &str = "convert the state";
        let Some(convert) = self.vtable().convert_state else {
            return Err(Error::new(
                ErrorKind::Malformed,
                CALL,
                "the converter has no convert_state",
            ));
        };
        let input = InStream::detached(src);
        let output = OutStream::detached(dst);
        let (c_in, c_out) = (input.c_stream(), output.c_stream());
        let mut error = [0 as c_char; 256];
        // SAFETY: the converter's own function; the streams and the buffer outlive the call.
        let accepted = unsafe {
            convert(
                self.raw.as_ptr(),
                &raw const c_in,
                &raw const c_out,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        // The streams' failure comes first: the converter's answer is moot after it. The streams are asked
        // only whether they failed; the converter's refusal is its own text below.
        input.finish(CALL, true)?;
        output.finish(CALL, true)?;
        if accepted {
            return Ok(());
        }
        let bytes: Vec<u8> = error
            .iter()
            .map(|&c| c as u8)
            .take_while(|&b| b != 0)
            .collect();
        // The converter's text is for people, and a refusal stays a refusal when it is not UTF-8.
        let text = String::from_utf8_lossy(&bytes);
        let what = if text.is_empty() {
            Cow::Borrowed("the converter refused the state")
        } else {
            Cow::Owned(format!("the converter refused the state, saying {text:?}"))
        };
        Err(Error::new(ErrorKind::Refused, CALL, what))
    }

    /// The parameter and normalized value in the destination plugin for a source parameter's
    /// normalized value (`[thread-safe]`); `None` when the converter has no answer, has no such
    /// function, or answers a value that is not a number.
    ///
    /// # Examples
    ///
    /// Carrying automation over to the new plugin's parameter:
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_clap_test_plugin::library_path();
    /// # // The test plugin offers its draft extensions only when told to.
    /// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
    /// # let test = unsafe { libloading::Library::new(&path) }?;
    /// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
    /// # offer(0x7FFF);
    /// # let entry = Entry::open(&path)?;
    /// use tutti_clap::tutti_param::ParamId;
    ///
    /// let converters = entry.plugin_state_converter_factory().ok_or("no converters")?;
    /// let converter = converters.create("conv")?;
    /// let moved = converter.convert_normalized_value(ParamId::new(1), 0.5);
    /// assert_eq!(moved, Some((ParamId::new(2), 0.25)));
    /// assert_eq!(converter.convert_normalized_value(ParamId::new(9), 0.5), None);
    /// # Ok(())
    /// # }
    /// ```
    pub fn convert_normalized_value(
        &self,
        src_param_id: ParamId,
        value: f64,
    ) -> Option<(ParamId, f64)> {
        let call = self.vtable().convert_normalized_value?;
        self.convert_value(call, src_param_id, value)
    }

    /// As [`convert_normalized_value`](Self::convert_normalized_value), for a plain value.
    ///
    /// # Examples
    ///
    /// A converter without this function has no answer:
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_clap_test_plugin::library_path();
    /// # // The test plugin offers its draft extensions only when told to.
    /// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
    /// # let test = unsafe { libloading::Library::new(&path) }?;
    /// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
    /// # offer(0x7FFF);
    /// # let entry = Entry::open(&path)?;
    /// use tutti_clap::tutti_param::ParamId;
    ///
    /// let converters = entry.plugin_state_converter_factory().ok_or("no converters")?;
    /// let converter = converters.create("conv")?;
    /// assert_eq!(converter.convert_plain_value(ParamId::new(1), 0.5), None);
    /// # Ok(())
    /// # }
    /// ```
    pub fn convert_plain_value(&self, src_param_id: ParamId, value: f64) -> Option<(ParamId, f64)> {
        let call = self.vtable().convert_plain_value?;
        self.convert_value(call, src_param_id, value)
    }

    fn convert_value(
        &self,
        call: unsafe extern "C" fn(
            *mut clap_plugin_state_converter,
            u32,
            f64,
            *mut u32,
            *mut f64,
        ) -> bool,
        src_param_id: ParamId,
        value: f64,
    ) -> Option<(ParamId, f64)> {
        let (mut dst_id, mut dst_value) = (0u32, 0.0f64);
        // SAFETY: the converter's own function; the out pointers are writable locals.
        let found = unsafe {
            call(
                self.raw.as_ptr(),
                src_param_id.get(),
                value,
                &raw mut dst_id,
                &raw mut dst_value,
            )
        };
        // A converter that answers with a value that is not a number has no answer.
        (found && dst_value.is_finite()).then(|| (ParamId::new(dst_id), dst_value))
    }
}

impl Drop for StateConverter {
    fn drop(&mut self) {
        if let Some(destroy) = self.vtable().destroy {
            // SAFETY: the converter's own `destroy`, once, with no call outstanding.
            unsafe { destroy(self.raw.as_ptr()) };
        }
    }
}
