//! `IInfoListener` (`ivstchannelcontextinfo.h`): the host tells a plugin where it sits: the mixer channel's name,
//! color and number.
//!
//! A plugin that implements the interface wants to know, for example, that it is on the channel "Lead Vocal" so
//! that it can show it in its title. The host calls [`PluginChannelContext::set`] for every change of the
//! channel (a new name, a new color, a new index), and gives the whole context each time: a field that is `None`
//! is not in the list.
//!
//! The list is an `IAttributeList` the binding builds and lends for the call: it is parked, never freed while
//! the module lives, and a plugin that keeps it past the call reads nothing but refusals from then on.
//!
//! # Examples
//!
//! ```no_run
//! use tutti_vst3::ext::channel_context::ChannelContext;
//! use tutti_vst3::plugin::{Inactive, Plugin};
//!
//! fn name_the_channel(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_vst3::Error> {
//!     if let Some(mut context) = plugin.channel_context() {
//!         context.set(&ChannelContext::new().with_name("Lead Vocal"))?;
//!     }
//!     Ok(())
//! }
//! # let _ = name_the_channel;
//! ```
//!
//! # Errors
//!
//! [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput), without calling the plugin, for a text with a NUL;
//! [`ErrorKind::Refused`](crate::ErrorKind::Refused) for an answer other than `kResultOk`. Every error is
//! [`Operation::ChannelContext`](crate::Operation::ChannelContext).

use std::ffi::CString;
use std::fmt;
use std::marker::PhantomData;
use std::num::NonZeroU32;
use std::sync::Arc;

use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::ChannelContext::{IInfoListener, IInfoListenerTrait};

use crate::callbacks::{Item, LentList};
use crate::error::{Error, ErrorKind, Operation};
use crate::plugin::{Main, Parts};
use crate::shared::Shared;
use crate::tresult::only_ok;

/// A color (`ColorSpec`): alpha, red, green and blue, 8 bits each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Argb(u32);

impl Argb {
    /// The color with these components.
    #[must_use]
    pub const fn new(alpha: u8, red: u8, green: u8, blue: u8) -> Self {
        Self((alpha as u32) << 24 | (red as u32) << 16 | (green as u32) << 8 | blue as u32)
    }

    /// The color as `0xAARRGGBB`.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }

    /// The alpha component.
    #[must_use]
    pub const fn alpha(self) -> u8 {
        (self.0 >> 24) as u8
    }

    /// The red component.
    #[must_use]
    pub const fn red(self) -> u8 {
        (self.0 >> 16) as u8
    }

    /// The green component.
    #[must_use]
    pub const fn green(self) -> u8 {
        (self.0 >> 8) as u8
    }

    /// The blue component.
    #[must_use]
    pub const fn blue(self) -> u8 {
        self.0 as u8
    }
}

impl From<u32> for Argb {
    fn from(argb: u32) -> Self {
        Self(argb)
    }
}

/// Where in the channel the plugin sits (`ChannelPluginLocation`).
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

/// What the host says about the channel a plugin sits on. Every field is optional.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ChannelContext {
    /// A unique id of the channel (`kChannelUIDKey`).
    pub uid: Option<String>,
    /// An id of the channel that may change when the project is loaded again (`kChannelRuntimeIDKey`).
    pub runtime_id: Option<i64>,
    /// The channel's name as the mixer shows it (`kChannelNameKey`).
    pub name: Option<String>,
    /// The channel's color (`kChannelColorKey`).
    pub color: Option<Argb>,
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
    /// A context with nothing in it.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The context with the channel name `name`.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// The context with the channel id `uid`.
    #[must_use]
    pub fn with_uid(mut self, uid: impl Into<String>) -> Self {
        self.uid = Some(uid.into());
        self
    }

    /// The context with the runtime id `runtime_id`.
    #[must_use]
    pub fn with_runtime_id(mut self, runtime_id: i64) -> Self {
        self.runtime_id = Some(runtime_id);
        self
    }

    /// The context with the channel color `color`.
    #[must_use]
    pub fn with_color(mut self, color: Argb) -> Self {
        self.color = Some(color);
        self
    }

    /// The context with the channel index `index` in the namespace `namespace`, whose order is `order`.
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

    /// The context with the PNG image `image`.
    #[must_use]
    pub fn with_image(mut self, image: Vec<u8>) -> Self {
        self.image = Some(image);
        self
    }

    /// The context with the plugin at `location`.
    #[must_use]
    pub fn with_location(mut self, location: ChannelPluginLocation) -> Self {
        self.location = Some(location);
        self
    }

    /// The attributes: a text with its length (in UTF-16 units, as the header's `... length` keys count it).
    fn items(&self) -> Result<Vec<(CString, Item)>, Error> {
        let mut items = Vec::new();
        let mut put = |key: &str, item: Item| {
            items.push((CString::new(key).expect("a key without a NUL"), item));
        };
        let text = |put: &mut dyn FnMut(&str, Item), key: &str, length: &str, value: &String| {
            if value.contains('\0') {
                return Err(Error::new(
                    Operation::ChannelContext,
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
            put("channel color", Item::Int(i64::from(v.get())));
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

/// The plugin's channel context (`IInfoListener`): the view
/// [`Plugin::channel_context`](crate::plugin::Plugin::channel_context) gives. The module docs are the guide.
///
/// The call is `[UI-thread & (Initialized | Connected | Setup Done | Activated | Processing)]`, and the view is
/// `!Send`.
pub struct PluginChannelContext<'a, C> {
    listener: ComPtr<IInfoListener>,
    shared: &'a Arc<Shared>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginChannelContext<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginChannelContext")
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginChannelContext<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            listener: parts.controller?.cast::<IInfoListener>()?,
            shared: parts.shared,
            _context: PhantomData,
        })
    }

    /// Gives the plugin the channel context `context` (`setChannelContextInfos`), all of it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, for a text with a NUL;
    /// [`ErrorKind::Refused`] when the plugin answers other than `kResultOk`.
    pub fn set(&mut self, context: &ChannelContext) -> Result<(), Error> {
        let list = LentList::new(self.shared, context.items()?);
        // SAFETY: `[UI-thread & (Initialized | Connected | Setup Done | Activated | Processing)]`, on the
        // main thread; `list` is a live attribute list for the length of the call and parked after it.
        let r = unsafe { self.listener.setChannelContextInfos(list.as_ptr()) };
        only_ok(
            Operation::ChannelContext,
            r,
            "the plugin refused the channel context",
        )
    }
}
