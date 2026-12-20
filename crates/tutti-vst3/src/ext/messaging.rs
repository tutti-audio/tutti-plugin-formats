//! `ivstmessage.h` and `ivstattributes.h`: the messages a plugin's two halves send each other, and the
//! host's part in the connection.
//!
//! A two-component plugin has an audio component and an edit controller that talk through
//! `IConnectionPoint::notify`, passing an `IMessage`: an id and an `IAttributeList`. They never talk to each
//! other directly: [`Factory::create_plugin`](crate::factory::Factory::create_plugin) connects them through
//! a proxy of the binding on each side (the SDK host does the same). A half may answer from inside its own
//! `connect` or `notify`: the proxy is free during the call, so the reply goes through.
//!
//! A plugin makes its messages with the host's `IHostApplication::createInstance`, which the binding answers on
//! the main thread only: a request from another thread (the audio thread, say) is refused and counted in
//! [`Counts::wrong_thread_calls`](crate::plugin::Counts::wrong_thread_calls). A half that calls its peer's `notify` (the
//! proxy) from another thread is answered `kResultFalse`, its message is discarded and the call is counted there
//! too. The app does not see what the halves say to
//! each other. What it can do is [`send`](PluginMessaging::send)
//! a [`Message`] of its own to either half, for a plugin that takes commands that way.
//!
//! A [`Message`] is plain data: an id and an [`Attributes`] list of [`Value`]s (`setInt`, `setFloat`,
//! `setString`, `setBinary`). It is turned into the plugin's `IMessage` when it is sent, and that object is
//! lent for the one call: it is inert afterwards and parked, never freed, while the module lives (see
//! [`Counts::parked`](crate::plugin::Counts::parked)).
//!
//! # Errors
//!
//! Building a message or an attribute list fails with [`Operation::Message`] and [`ErrorKind::InvalidInput`]
//! (an empty or NUL-holding id or key, a string with a NUL). [`send`](PluginMessaging::send) fails with
//! [`Operation::SendMessage`]: [`ErrorKind::Unsupported`] when the half has no `IConnectionPoint`, and the kind
//! the plugin's answer names when it does not answer `kResultOk` ([`ErrorKind::Refused`] for `kResultFalse`,
//! `kInvalidArgument` and `kInternalError`; [`ErrorKind::WrongState`] for `kNotInitialized`;
//! [`ErrorKind::OutOfMemory`] for `kOutOfMemory`; [`ErrorKind::Malformed`] for a code no header defines).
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
//!
//! [`Operation::Message`]: crate::Operation::Message
//! [`Operation::SendMessage`]: crate::Operation::SendMessage
//! [`ErrorKind::InvalidInput`]: crate::ErrorKind::InvalidInput
//! [`ErrorKind::Unsupported`]: crate::ErrorKind::Unsupported
//! [`ErrorKind::Refused`]: crate::ErrorKind::Refused
//! [`ErrorKind::WrongState`]: crate::ErrorKind::WrongState
//! [`ErrorKind::OutOfMemory`]: crate::ErrorKind::OutOfMemory
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed

use std::ffi::CString;
use std::fmt;
use std::marker::PhantomData;

use tutti_vst3_sys::Steinberg::Vst::{IConnectionPoint, IConnectionPointTrait};

use crate::callbacks::{Item, LentMessage};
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
///
/// With the `serde` feature it is a sequence of `(key, value)` pairs, and a deserialized list is checked as
/// [`set`](Self::set) checks (a key twice keeps the last value).
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(try_from = "Vec<(String, Value)>", into = "Vec<(String, Value)>")
)]
pub struct Attributes {
    items: Vec<(String, Value)>,
}

impl From<Attributes> for Vec<(String, Value)> {
    fn from(attributes: Attributes) -> Self {
        attributes.items
    }
}

impl TryFrom<Vec<(String, Value)>> for Attributes {
    type Error = Error;

    fn try_from(items: Vec<(String, Value)>) -> Result<Self, Error> {
        let mut attributes = Attributes::new();
        for (key, value) in items {
            attributes.set(&key, value)?;
        }
        Ok(attributes)
    }
}

impl Attributes {
    /// An empty list.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `key` to `value`, replacing the value it had (read it with [`get`](Self::get) first to keep it).
    ///
    /// # Errors
    ///
    /// With [`Operation::Message`], [`ErrorKind::InvalidInput`] when `key` is empty or has a NUL, or a
    /// [`Value::String`] has a NUL: the C interface cannot carry them. A float is carried as it is, NaN and
    /// infinities included (`setFloat` takes
    /// any `double`); a serde format that cannot write one fails on it.
    pub fn set(&mut self, key: &str, value: impl Into<Value>) -> Result<(), Error> {
        name(key, "an attribute's key is empty or has a NUL")?;
        let value = value.into();
        if matches!(&value, Value::String(s) if s.contains('\0')) {
            return Err(invalid("an attribute's string has a NUL"));
        }
        for (k, v) in &mut self.items {
            if k == key {
                *v = value;
                return Ok(());
            }
        }
        self.items.push((key.to_owned(), value));
        Ok(())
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
///
/// With the `serde` feature it is `{ id, attributes }`, and a deserialized message is checked as
/// [`new`](Self::new) checks.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(try_from = "MessageData", into = "MessageData")
)]
pub struct Message {
    id: String,
    attributes: Attributes,
}

/// The wire form of a [`Message`].
#[cfg(feature = "serde")]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg(feature = "serde")]
struct MessageData {
    id: String,
    attributes: Attributes,
}

#[cfg(feature = "serde")]
impl From<Message> for MessageData {
    fn from(message: Message) -> Self {
        Self {
            id: message.id,
            attributes: message.attributes,
        }
    }
}

#[cfg(feature = "serde")]
impl TryFrom<MessageData> for Message {
    type Error = Error;

    fn try_from(data: MessageData) -> Result<Self, Error> {
        let mut message = Message::new(&data.id)?;
        message.attributes = data.attributes;
        Ok(message)
    }
}

impl Message {
    /// A message called `id` with no attributes.
    ///
    /// # Errors
    ///
    /// With [`Operation::Message`], [`ErrorKind::InvalidInput`] when `id` is empty or has a NUL.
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

    /// Changes the message's id (`setMessageID`).
    ///
    /// # Errors
    ///
    /// With [`Operation::Message`], [`ErrorKind::InvalidInput`] when `id` is empty or has a NUL; the id is kept.
    pub fn set_id(&mut self, id: &str) -> Result<(), Error> {
        name(id, "a message's id is empty or has a NUL")?;
        id.clone_into(&mut self.id);
        Ok(())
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

    /// The plugin-facing object of the message, lent for one call.
    fn lend(&self, shared: &std::sync::Arc<crate::shared::Shared>) -> Result<LentMessage, Error> {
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
        Ok(LentMessage::new(shared, id, items))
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
        f.debug_struct("PluginMessaging")
            .field("plugin", &self.parts.shared.id)
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginMessaging<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Self {
        Self {
            parts,
            _context: PhantomData,
        }
    }

    /// Sends `message` to the half `to` (`IConnectionPoint::notify`).
    ///
    /// The plugin is lent the message for the call, as the header's `notify` is (a message the plugin wants
    /// later is copied out of it). The message is inert once `send` returns: a plugin that kept a pointer reads
    /// refusals (a null id, a null attribute list). A plugin that touches the message's reference count
    /// (`addRef`, `queryInterface`, or a `release` it does not own) may hold it, and a thread of the plugin may
    /// call it at any time, so the binding parks the small object instead of freeing it (the next message takes
    /// it back when the plugin's count is at the owner's and never when the plugin still holds it; see
    /// [`Counts::parked`](crate::plugin::Counts::parked)).
    ///
    /// # Errors
    ///
    /// With [`Operation::SendMessage`], [`ErrorKind::Unsupported`] when the half has no `IConnectionPoint`, or no
    /// such half exists (a plugin with no controller); [`ErrorKind::Refused`] (or the kind the answer names,
    /// see the module docs) when it does not answer `kResultOk`; [`ErrorKind::InvalidInput`] when the message
    /// cannot be turned into an `IMessage` (a message built by `Message::new` and the setters cannot fail
    /// here).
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
        let lent = message.lend(self.parts.shared)?;
        // SAFETY: `[UI-thread & Connected]`, on the main thread; the message is live for the call, and a plugin
        // that releases it too often or keeps it cannot free it: it is pinned, and inert once `lent` drops.
        let r = unsafe { point.notify(lent.as_ptr()) };
        only_ok(op, r, "the plugin did not accept the message")
    }
}
