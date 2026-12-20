//! `ivstmessage.h` and `ivstattributes.h`: the messages a plugin's two halves send each other, and the
//! host's part in the connection.
//!
//! A two-component plugin has an audio component and an edit controller that talk through
//! `IConnectionPoint::notify`, passing an `IMessage`: an id and an `IAttributeList`. They never talk to each
//! other directly: [`Factory::create_plugin`](crate::factory::Factory::create_plugin) connects them through
//! a proxy of the binding on each side (the SDK host does the same), so a message reaches the other half only
//! when it is sent on the main thread (a message from the audio thread is discarded and counted in
//! [`Plugin::misthreaded`](crate::plugin::Plugin::misthreaded)). A half may answer from inside its own
//! `connect` or `notify`: the proxy is free during the call, so the reply goes through.
//!
//! A plugin makes its messages with the host's `IHostApplication::createInstance`, which the binding answers.
//! The app does not see what the halves say to each other. What it can do is [`send`](PluginMessaging::send)
//! a [`Message`] of its own to either half, for a plugin that takes commands that way.
//!
//! A [`Message`] is plain data: an id and an [`Attributes`] list of [`Value`]s (`setInt`, `setFloat`,
//! `setString`, `setBinary`). It is turned into the plugin's `IMessage` when it is sent.
//!
//! # Examples
//!
//! ```no_run
//! use tutti_vst3::ext::messaging::{Message, Side};
//! use tutti_vst3::plugin::{Inactive, Plugin};
//!
//! fn ping(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_vst3::Error> {
//!     let mut message = Message::new("ping")?;
//!     message.attributes_mut().set("count", 3_i64)?;
//!     message.attributes_mut().set("who", "host")?;
//!     plugin.messaging().send(Side::Controller, &message)
//! }
//! # let _ = ping;
//! ```

use std::ffi::CString;
use std::fmt;
use std::marker::PhantomData;

use tutti_vst3_sys::ComWrapper;
use tutti_vst3_sys::Steinberg::Vst::{IConnectionPoint, IConnectionPointTrait, IMessage};

use crate::callbacks::{Item, Message as ComMessage, Own};
use crate::error::{Error, ErrorKind, Operation};
use crate::plugin::{Main, Parts};
use crate::tresult::only_ok;

/// An attribute's value (`IAttributeList`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Value {
    /// `setInt` (a 64-bit integer).
    Int(i64),
    /// `setFloat`.
    Float(f64),
    /// `setString`: text, with no NUL.
    String(String),
    /// `setBinary`.
    Binary(Vec<u8>),
}

impl From<i64> for Value {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<Vec<u8>> for Value {
    fn from(value: Vec<u8>) -> Self {
        Self::Binary(value)
    }
}

fn invalid(reason: &'static str) -> Error {
    Error::new(Operation::Message, ErrorKind::InvalidInput, reason)
}

/// A name the C interface takes as a NUL-terminated string: not empty, no NUL.
fn name(text: &str, reason: &'static str) -> Result<CString, Error> {
    if text.is_empty() {
        return Err(invalid(reason));
    }
    CString::new(text).map_err(|_| invalid(reason))
}

/// A keyed bag of values (`IAttributeList`): at most one value per key, in the order the keys were first set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Attributes {
    items: Vec<(String, Value)>,
}

impl Attributes {
    /// An empty list.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `key` to `value`; the value it replaced, if any.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when `key` is empty or has a NUL, a [`Value::Float`] is not finite or a
    /// [`Value::String`] has a NUL: the C interface cannot carry them.
    pub fn set(&mut self, key: &str, value: impl Into<Value>) -> Result<Option<Value>, Error> {
        name(key, "an attribute's key is empty or has a NUL")?;
        let value = value.into();
        match &value {
            Value::Float(f) if !f.is_finite() => {
                return Err(invalid("an attribute's float is not finite"));
            }
            Value::String(s) if s.contains('\0') => {
                return Err(invalid("an attribute's string has a NUL"));
            }
            _ => {}
        }
        for (k, v) in &mut self.items {
            if k == key {
                return Ok(Some(std::mem::replace(v, value)));
            }
        }
        self.items.push((key.to_owned(), value));
        Ok(None)
    }

    /// The value of `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.items.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// Removes `key`; the value it had.
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let at = self.items.iter().position(|(k, _)| k == key)?;
        Some(self.items.remove(at).1)
    }

    /// The keys and values, in the order the keys were first set.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &Value)> + '_ {
        self.items.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// How many values the list holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the list is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// A message (`IMessage`): an id and its attributes.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    id: String,
    attributes: Attributes,
}

impl Message {
    /// A message called `id` with no attributes.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when `id` is empty or has a NUL.
    pub fn new(id: &str) -> Result<Self, Error> {
        name(id, "a message's id is empty or has a NUL")?;
        Ok(Self {
            id: id.to_owned(),
            attributes: Attributes::new(),
        })
    }

    /// The message's id.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The message's attributes.
    #[must_use]
    pub fn attributes(&self) -> &Attributes {
        &self.attributes
    }

    /// The message's attributes, to set.
    pub fn attributes_mut(&mut self) -> &mut Attributes {
        &mut self.attributes
    }

    /// The plugin-facing object of the message.
    fn to_object(&self, own: Own) -> Result<ComWrapper<ComMessage>, Error> {
        let object = ComWrapper::new(ComMessage::new(own));
        let id = name(&self.id, "a message's id is empty or has a NUL")?;
        let mut items = Vec::with_capacity(self.attributes.len());
        for (key, value) in self.attributes.iter() {
            let key = name(key, "an attribute's key is empty or has a NUL")?;
            items.push((
                key,
                match value {
                    Value::Int(i) => Item::Int(*i),
                    Value::Float(f) => Item::Float(*f),
                    Value::String(s) => Item::Text(s.encode_utf16().collect()),
                    Value::Binary(b) => Item::Binary(b.clone()),
                },
            ));
        }
        object.fill(id, items);
        Ok(object)
    }
}

/// Which half of a plugin a message goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Side {
    /// The audio component.
    Component,
    /// The edit controller. A single-component plugin has one object: both sides name it.
    Controller,
}

/// The connection to a plugin's two halves (`IConnectionPoint`): the view
/// [`Plugin::messaging`](crate::plugin::Plugin::messaging) gives. The module docs are the guide.
///
/// Every call is `[UI-thread & Connected]`, and the view is `!Send`.
pub struct PluginMessaging<'a, C> {
    parts: Parts<'a>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginMessaging<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginMessaging").finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginMessaging<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Self {
        Self {
            parts,
            _context: PhantomData,
        }
    }

    /// Sends `message` to the half `to` (`IConnectionPoint::notify`). The plugin may keep the message; it
    /// owns what it keeps.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`] when the half has no `IConnectionPoint`, or no such half exists (a plugin
    /// with no controller); [`ErrorKind::Refused`] when it does not answer `kResultOk`.
    pub fn send(&mut self, to: Side, message: &Message) -> Result<(), Error> {
        let op = Operation::SendMessage;
        let unsupported = || {
            Error::new(
                op,
                ErrorKind::Unsupported,
                "that half of the plugin has no IConnectionPoint",
            )
        };
        let point = match (to, self.parts.controller) {
            (Side::Controller, Some(controller)) if !self.parts.single => {
                controller.cast::<IConnectionPoint>()
            }
            (Side::Controller, None) => return Err(unsupported()),
            _ => self.parts.component.cast::<IConnectionPoint>(),
        }
        .ok_or_else(unsupported)?;
        let object = message.to_object(Own::of(self.parts.shared))?;
        let raw = object.as_com_ref::<IMessage>().ok_or_else(unsupported)?;
        // SAFETY: `[UI-thread & Connected]`, on the main thread; `raw` is a live message for the call.
        let r = unsafe { point.notify(raw.as_ptr()) };
        only_ok(op, r, "the plugin did not accept the message")
    }
}
