use std::ffi::CString;
use std::fmt;
use std::marker::PhantomData;
use std::num::NonZeroU32;
use std::sync::Arc;

use rgb::RGBA8;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::ChannelContext::{IInfoListener, IInfoListenerTrait};

use crate::callbacks::{Item, LentList};
use crate::error::{Call, Error, ErrorKind};
use crate::host_state::HostState;
use crate::plugin::{Main, Parts};
use crate::tresult::only_ok;

/// The color as the `0xAARRGGBB` the header stores in an `int64` (`ColorSpec`: `GetAlpha`,
/// `GetRed`, ...).
fn argb(color: RGBA8) -> i64 {
    i64::from(u32::from_be_bytes([color.a, color.r, color.g, color.b]))
}

/// Where in a mixer channel the plugin is (`ChannelPluginLocation`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ChannelPluginLocation {
    /// Before the channel's volume fader (`kPreVolumeFader`).
    PreFader,
    /// After the channel's volume fader (`kPostVolumeFader`).
    PostFader,
    /// As the channel's panner (`kUsedAsPanner`).
    Panner,
}

/// The facts about a mixer channel that a plugin can show: its name, color and number.
///
/// Every field is optional. Give one to [`PluginChannelContext::set`].
///
/// # Examples
///
/// ```
/// use std::num::NonZeroU32;
/// use tutti_vst3::{ChannelContext, ChannelPluginLocation};
/// use tutti_vst3::rgb::RGBA8;
///
/// let third = NonZeroU32::new(3).unwrap();
/// let context = ChannelContext::new()
///     .with_uid("track-7f3a")
///     .with_runtime_id(3)
///     .with_name("Lead Vocal")
///     .with_color(RGBA8::new(230, 80, 40, 255))
///     .with_index(third, "Channel", NonZeroU32::MIN)
///     .with_location(ChannelPluginLocation::PreFader);
/// assert_eq!(context.index, Some(third));
/// assert_eq!(context.image, None);
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ChannelContext {
    /// A unique id of the channel (`kChannelUIDKey`).
    pub uid: Option<String>,
    /// An id of the channel that may change when the project is loaded again
    /// (`kChannelRuntimeIDKey`).
    pub runtime_id: Option<i64>,
    /// The channel's name as the mixer shows it (`kChannelNameKey`).
    pub name: Option<String>,
    /// The channel's color (`kChannelColorKey`), the one color type of the bindings
    /// ([`rgb::RGBA8`], as `tutti-clap` has it); the binding writes it as the `0xAARRGGBB` the
    /// header stores.
    pub color: Option<RGBA8>,
    /// The channel's number in its index namespace, starting at 1 (`kChannelIndexKey`).
    pub index: Option<NonZeroU32>,
    /// The order of the index namespace, starting at 1 (`kChannelIndexNamespaceOrderKey`).
    pub namespace_order: Option<NonZeroU32>,
    /// The name of the index namespace ("Input", "Output", "Channel"; `kChannelIndexNamespaceKey`).
    pub namespace: Option<String>,
    /// A PNG image of the channel (`kChannelImageKey`).
    pub image: Option<Vec<u8>>,
    /// Where the plugin sits in the channel (`kChannelPluginLocationKey`).
    pub location: Option<ChannelPluginLocation>,
}

impl ChannelContext {
    /// Creates a context with nothing in it.
    ///
    /// See [`ChannelContext`] for an example.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the name the mixer shows.
    ///
    /// See [`ChannelContext`] for an example.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Sets the channel's unique id.
    ///
    /// See [`ChannelContext`] for an example.
    #[must_use]
    pub fn with_uid(mut self, uid: impl Into<String>) -> Self {
        self.uid = Some(uid.into());
        self
    }

    /// Sets the id that may change when the project is loaded again.
    ///
    /// See [`ChannelContext`] for an example.
    #[must_use]
    pub fn with_runtime_id(mut self, runtime_id: i64) -> Self {
        self.runtime_id = Some(runtime_id);
        self
    }

    /// Sets the channel's color.
    ///
    /// See [`ChannelContext`] for an example.
    #[must_use]
    pub fn with_color(mut self, color: RGBA8) -> Self {
        self.color = Some(color);
        self
    }

    /// Sets the channel's number in the namespace `namespace`, such as "Input 3".
    ///
    /// `order` is the order of the namespace.
    ///
    /// See [`ChannelContext`] for an example.
    #[must_use]
    pub fn with_index(
        mut self,
        index: NonZeroU32,
        namespace: impl Into<String>,
        order: NonZeroU32,
    ) -> Self {
        self.index = Some(index);
        self.namespace = Some(namespace.into());
        self.namespace_order = Some(order);
        self
    }

    /// Sets a PNG image of the channel.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::ChannelContext;
    ///
    /// let png = vec![0x89, b'P', b'N', b'G']; // the bytes of a PNG file
    /// let context = ChannelContext::new().with_image(png.clone());
    /// assert_eq!(context.image, Some(png));
    /// ```
    #[must_use]
    pub fn with_image(mut self, image: Vec<u8>) -> Self {
        self.image = Some(image);
        self
    }

    /// Sets where in the channel the plugin is.
    ///
    /// See [`ChannelContext`] for an example.
    #[must_use]
    pub fn with_location(mut self, location: ChannelPluginLocation) -> Self {
        self.location = Some(location);
        self
    }

    /// The attributes: a text with its length (in UTF-16 units, as the header's `... length` keys
    /// count it).
    fn items(&self) -> Result<Vec<(CString, Item)>, Error> {
        let mut items = Vec::new();
        let mut put = |key: &str, item: Item| {
            items.push((CString::new(key).expect("a key without a NUL"), item));
        };
        let text = |put: &mut dyn FnMut(&str, Item), key: &str, length: &str, value: &String| {
            if value.contains('\0') {
                return Err(Error::new(
                    Call::ChannelContext,
                    ErrorKind::InvalidInput,
                    "a text of the channel context holds a NUL",
                ));
            }
            let units: Vec<u16> = value.encode_utf16().collect();
            put(length, Item::Int(units.len() as i64));
            put(key, Item::Text(units));
            Ok(())
        };
        if let Some(v) = &self.uid {
            text(&mut put, "channel uid", "channel uid length", v)?;
        }
        if let Some(v) = self.runtime_id {
            put("channel runtime id", Item::Int(v));
        }
        if let Some(v) = &self.name {
            text(&mut put, "channel name", "channel name length", v)?;
        }
        if let Some(v) = self.color {
            put("channel color", Item::Int(argb(v)));
        }
        if let Some(v) = self.index {
            put("channel index", Item::Int(i64::from(v.get())));
        }
        if let Some(v) = self.namespace_order {
            put(
                "channel index namespace order",
                Item::Int(i64::from(v.get())),
            );
        }
        if let Some(v) = &self.namespace {
            text(
                &mut put,
                "channel index namespace",
                "channel index namespace length",
                v,
            )?;
        }
        if let Some(v) = &self.image {
            put("channel image", Item::Binary(v.clone()));
        }
        if let Some(v) = self.location {
            let raw = match v {
                ChannelPluginLocation::PreFader => 0,
                ChannelPluginLocation::PostFader => 1,
                ChannelPluginLocation::Panner => 2,
            };
            put("channel plugin location", Item::Int(raw));
        }
        Ok(items)
    }
}

/// A way to tell a plugin which mixer channel it is on, so that its window can show it.
///
/// A user with ten equalizers open can then tell them apart by track name and color. Ask with
/// [`Plugin::channel_context`](crate::Plugin::channel_context), which returns `None` for a plugin
/// that does not listen.
///
/// # Examples
///
/// ```
/// use tutti_vst3::ChannelContext;
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # // The test plugin offers its optional interfaces only when a test asks for them.
/// # // SAFETY: the library is the test plugin of this workspace.
/// # let library = unsafe { libloading::Library::new(&path)? };
/// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
/// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
/// # set(tutti_vst3_test_plugin::extras::extra_ext::INFO_LISTENER);
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// // `plugin` came from `Factory::create_plugin`.
/// let mut channel = plugin.channel_context().ok_or("not listening")?;
/// channel.set(&ChannelContext::new().with_name("Lead Vocal"))?;
/// # Ok(())
/// # }
/// ```
///
/// # Using it
///
/// Call [`set`](Self::set) again for every change of the channel, such as a new name, color or
/// number. Give the whole context each time: a field that is `None` is not sent.
///
/// The plugin gets the facts as an attribute list the binding builds and lends for the call. It
/// owns its data and borrows nothing from your app.
///
/// The header invites a plugin to keep the list ("do not forget to call addRef () if you want to
/// keep this list"). One that does goes on reading what the call gave it. A kept list is never
/// freed, taken back or changed while the module lives.
///
/// A list the plugin lets go is filled again by the next context, so a plugin that keeps nothing
/// costs one list.
///
/// # Specification
///
/// `IInfoListener` (`ivstchannelcontextinfo.h`). The call is
/// `[UI-thread & (Initialized | Connected | Setup Done | Activated | Processing)]`, and the view is
/// `!Send`. Every state of the plugin offers it.
pub struct PluginChannelContext<'a, C> {
    listener: ComPtr<IInfoListener>,
    host_state: &'a Arc<HostState>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginChannelContext<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginChannelContext")
            .field("plugin", &self.host_state.id)
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginChannelContext<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            listener: parts.controller?.cast::<IInfoListener>()?,
            host_state: parts.host_state,
            _context: PhantomData,
        })
    }

    /// Gives the plugin the whole context (`setChannelContextInfos`).
    ///
    /// # Errors
    ///
    /// "give the channel context":
    ///
    /// - [`ErrorKind::InvalidInput`], without calling the plugin: a text has a NUL;
    /// - the kind the plugin's `tresult` names when it does not answer `kResultOk`
    ///   ([`ErrorKind::Refused`] for `kResultFalse`).
    ///
    /// See [`PluginChannelContext`] for an example.
    pub fn set(&mut self, context: &ChannelContext) -> Result<(), Error> {
        let list = LentList::new(self.host_state, context.items()?);
        // SAFETY: `[UI-thread & (Initialized | Connected | Setup Done | Activated | Processing)]`, on the
        // main thread; `list` is a live attribute list for the length of the call and parked after it.
        let r = unsafe { self.listener.setChannelContextInfos(list.as_ptr()) };
        only_ok(
            Call::ChannelContext,
            r,
            "the plugin refused the channel context",
        )
    }
}
