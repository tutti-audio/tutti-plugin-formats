use std::ffi::CString;
use std::fmt;
use std::marker::PhantomData;

use tutti_vst3_sys::Steinberg::Vst::{IConnectionPoint, IConnectionPointTrait};

use crate::callbacks::{Item, LentMessage};
use crate::error::{Call, Error, ErrorKind};
use crate::plugin::{Main, Parts};
use crate::tresult::only_ok;

/// One value in a message: a number, a text or a block of bytes (`IAttributeList`).
///
/// # Examples
///
/// ```
/// use tutti_vst3::Value;
///
/// let count = Value::from(3i64);
/// assert_eq!(count, Value::Int(3));
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Value {
    /// A 64-bit integer (`setInt`).
    Int(i64),
    /// A number (`setFloat`).
    Float(f64),
    /// Text with no NUL (`setString`).
    String(String),
    /// Bytes (`setBinary`).
    Binary(Vec<u8>),
}

impl Value {
    /// Returns the integer of an [`Int`](Self::Int), `None` for another kind.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::Value;
    ///
    /// assert_eq!(Value::from(3i64).as_int(), Some(3));
    /// assert_eq!(Value::from(3.0).as_int(), None);
    /// ```
    #[must_use]
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }

    /// Returns the number of a [`Float`](Self::Float), `None` for another kind.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::Value;
    ///
    /// assert_eq!(Value::from(0.5).as_float(), Some(0.5));
    /// assert_eq!(Value::from("0.5").as_float(), None);
    /// ```
    #[must_use]
    pub fn as_float(&self) -> Option<f64> {
        match self {
            Self::Float(value) => Some(*value),
            _ => None,
        }
    }

    /// Returns the text of a [`String`](Self::String), `None` for another kind.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::Value;
    ///
    /// assert_eq!(Value::from("saw").as_str(), Some("saw"));
    /// assert_eq!(Value::from(1i64).as_str(), None);
    /// ```
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    /// Returns the bytes of a [`Binary`](Self::Binary), `None` for another kind.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::Value;
    ///
    /// assert_eq!(Value::from(vec![1, 2]).as_binary(), Some(&[1, 2][..]));
    /// assert_eq!(Value::from("12").as_binary(), None);
    /// ```
    #[must_use]
    pub fn as_binary(&self) -> Option<&[u8]> {
        match self {
            Self::Binary(value) => Some(value),
            _ => None,
        }
    }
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
    Error::new(Call::Message, ErrorKind::InvalidInput, reason)
}

/// A name the C interface takes as a NUL-terminated string: not empty, no NUL.
fn name(text: &str, reason: &'static str) -> Result<CString, Error> {
    if text.is_empty() {
        return Err(invalid(reason));
    }
    CString::new(text).map_err(|_| invalid(reason))
}

/// The named values of a message (`IAttributeList`).
///
/// There is at most one value for each key, in the order the keys were first set.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{Attributes, Value};
///
/// let mut list = Attributes::new();
/// list.set("voices", 8_i64)?;
/// list.set("voices", 16_i64)?; // replaces
/// assert_eq!(list.get("voices"), Some(&Value::Int(16)));
/// assert_eq!(list.len(), 1);
/// # Ok::<(), tutti_vst3::Error>(())
/// ```
///
/// # Features
///
/// With the `serde` feature it is a sequence of `(key, value)` pairs. A list that is read back is
/// checked as [`set`](Self::set) checks, and a key twice keeps the last value.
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
    /// Creates an empty list.
    ///
    /// See [`Attributes`] for an example.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `key` to `value`, replacing the value it had.
    ///
    /// Read it with [`get`](Self::get) first if you want to keep it. A float goes as it is, NaN and
    /// infinities included (`setFloat` takes any `double`); a serde format that cannot write one
    /// fails on it.
    ///
    /// # Errors
    ///
    /// With "build a message", [`ErrorKind::InvalidInput`] when `key` is empty or has a NUL, or a
    /// [`Value::String`] has a NUL: the C interface cannot take them.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{Attributes, ErrorKind};
    ///
    /// let mut list = Attributes::new();
    /// assert_eq!(list.set("", 1_i64).unwrap_err().kind(), ErrorKind::InvalidInput);
    /// assert!(list.set("name", "a\0b").is_err());
    /// assert!(list.is_empty());
    /// ```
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

    /// Returns the value of `key`.
    ///
    /// See [`Attributes`] for an example.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.items.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// Removes `key` and returns the value it had.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{Attributes, Value};
    ///
    /// let mut list = Attributes::new();
    /// list.set("who", "host")?;
    /// assert_eq!(list.remove("who"), Some(Value::from("host")));
    /// assert_eq!(list.remove("who"), None);
    /// # Ok::<(), tutti_vst3::Error>(())
    /// ```
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let at = self.items.iter().position(|(k, _)| k == key)?;
        Some(self.items.remove(at).1)
    }

    /// Returns an iterator over the keys and values, in the order the keys were first set.
    pub fn iter(&self) -> AttributeIter<'_> {
        AttributeIter(self.items.iter())
    }

    /// Returns how many values the list has.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Returns whether the list is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

impl<'a> IntoIterator for &'a Attributes {
    type Item = (&'a str, &'a Value);
    type IntoIter = AttributeIter<'a>;

    fn into_iter(self) -> AttributeIter<'a> {
        self.iter()
    }
}

/// An iterator over the keys and values of [`Attributes`], in the order they were first set.
#[derive(Clone, Debug)]
pub struct AttributeIter<'a>(std::slice::Iter<'a, (String, Value)>);

impl<'a> Iterator for AttributeIter<'a> {
    type Item = (&'a str, &'a Value);

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(k, v)| (k.as_str(), v))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl DoubleEndedIterator for AttributeIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.0.next_back().map(|(k, v)| (k.as_str(), v))
    }
}

impl ExactSizeIterator for AttributeIter<'_> {}

impl std::iter::FusedIterator for AttributeIter<'_> {}

/// A message to one half of a plugin: a name and some values (`IMessage`).
///
/// Send one with [`PluginMessaging::send`].
///
/// # Examples
///
/// ```
/// use tutti_vst3::Message;
///
/// let mut message = Message::new("load sample")?;
/// message.attributes_mut().set("path", "/samples/kick.wav")?;
/// assert_eq!(message.id(), "load sample");
/// # Ok::<(), tutti_vst3::Error>(())
/// ```
///
/// # Features
///
/// With the `serde` feature it is `{ id, attributes }`, and a message that is read back is checked
/// as [`new`](Self::new) checks.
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
    /// Creates a message called `id`, with no attributes.
    ///
    /// # Errors
    ///
    /// With "build a message", [`ErrorKind::InvalidInput`] when `id` is empty or has a NUL.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{ErrorKind, Message};
    ///
    /// assert_eq!(Message::new("").unwrap_err().kind(), ErrorKind::InvalidInput);
    /// assert!(Message::new("ping").is_ok());
    /// ```
    pub fn new(id: impl Into<String>) -> Result<Self, Error> {
        let id = id.into();
        name(&id, "a message's id is empty or has a NUL")?;
        Ok(Self {
            id,
            attributes: Attributes::new(),
        })
    }

    /// Returns the message's id.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Changes the message's id (`setMessageID`).
    ///
    /// # Errors
    ///
    /// With "build a message", [`ErrorKind::InvalidInput`] when `id` is empty or has a NUL. The old
    /// id is kept.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::Message;
    ///
    /// let mut message = Message::new("ping")?;
    /// assert!(message.set_id("").is_err());
    /// message.set_id("pong")?;
    /// assert_eq!(message.id(), "pong");
    /// # Ok::<(), tutti_vst3::Error>(())
    /// ```
    pub fn set_id(&mut self, id: impl Into<String>) -> Result<(), Error> {
        let id = id.into();
        name(&id, "a message's id is empty or has a NUL")?;
        self.id = id;
        Ok(())
    }

    /// Returns the message's attributes.
    #[must_use]
    pub fn attributes(&self) -> &Attributes {
        &self.attributes
    }

    /// Returns the message's attributes, to set them.
    pub fn attributes_mut(&mut self) -> &mut Attributes {
        &mut self.attributes
    }

    /// The plugin-facing object of the message, lent for one call.
    fn lend(
        &self,
        host_state: &std::sync::Arc<crate::host_state::HostState>,
    ) -> Result<LentMessage, Error> {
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
        Ok(LentMessage::new(host_state, id, items))
    }
}

/// Which half of a plugin a message goes to: the one that makes sound, or the one with the knobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Side {
    /// The audio component.
    Component,
    /// The edit controller. A single-component plugin has one object: both sides name it.
    Controller,
}

/// A way to send a plugin a command of its own, for a plugin that takes them.
///
/// A VST 3 plugin has two halves: the audio *component* and the *edit controller* behind its knobs.
/// They talk to each other with messages, and a host can send one too. Ask with
/// [`Plugin::messaging`](crate::Plugin::messaging).
///
/// The messages mean what the plugin says they mean: you need to know its names.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{Message, Side};
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// // `plugin` came from `Factory::create_plugin`.
/// let mut message = Message::new("ping")?;
/// message.attributes_mut().set("count", 3_i64)?;
/// plugin.messaging().send(Side::Controller, &message)?;
/// # Ok(())
/// # }
/// ```
///
/// # The halves
///
/// [`Factory::create_plugin`](crate::Factory::create_plugin) connects the two halves through a
/// proxy of the binding on each side, as the SDK's host does. A half may answer from inside its own
/// `connect` or `notify`. The app does not see what the halves say to each other.
///
/// A plugin makes its messages with the host, which answers on the main thread only. A request from
/// another thread, such as the audio thread, is refused. So is a `notify` from another thread,
/// whose message is discarded. Both are counted in
/// [`Counts::wrong_thread_calls`](crate::Counts::wrong_thread_calls).
///
/// A half may answer from inside its own `connect` or `notify`: the proxy is free during the call,
/// so the reply gets through.
///
/// A [`Message`] is plain data: an id and an [`Attributes`] list of [`Value`]s. It becomes the
/// plugin's `IMessage` when you [`send`](Self::send) it, and that object is lent for the one call.
///
/// A failed call says "build a message" or "send a message".
///
/// # Specification
///
/// `IConnectionPoint`, `IMessage` and `IAttributeList` (`ivstmessage.h`, `ivstattributes.h`). Every
/// call is `[UI-thread & Connected]`, and the view is `!Send`. Every state of the plugin offers it.
pub struct PluginMessaging<'a, C> {
    parts: Parts<'a>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginMessaging<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginMessaging")
            .field("plugin", &self.parts.host_state.id)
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
    /// The plugin is lent the message for the call only; a plugin that wants it later copies it.
    /// Once `send` returns, a plugin that kept a pointer reads refusals (a null id, a null
    /// attribute list).
    ///
    /// A plugin that touches the message's reference count may hold on to it and use it from a
    /// thread of its own. The binding therefore parks the small object instead of freeing it, and
    /// takes it back for the next message only when the plugin has let it go (see
    /// [`Counts::parked_objects`](crate::Counts::parked_objects)).
    ///
    /// # Errors
    ///
    /// With "send a message":
    ///
    /// - [`ErrorKind::Unsupported`]: the half has no `IConnectionPoint`, or there is no such half
    ///   (a plugin with no controller).
    /// - [`ErrorKind::Refused`], or the kind the answer names, when the plugin does not answer
    ///   `kResultOk` ([`ErrorKind::WrongState`] for `kNotInitialized`, [`ErrorKind::OutOfMemory`]
    ///   for `kOutOfMemory`, [`ErrorKind::Malformed`] for a code no header defines).
    /// - [`ErrorKind::InvalidInput`]: the message cannot become an `IMessage`. A message built by
    ///   [`Message::new`] and the setters cannot fail here.
    ///
    /// See [`PluginMessaging`] for an example.
    pub fn send(&mut self, to: Side, message: &Message) -> Result<(), Error> {
        let op = Call::SendMessage;
        let unsupported = || {
            Error::new(
                op,
                ErrorKind::Unsupported,
                "that half of the plugin has no IConnectionPoint",
            )
        };
        let point = match (to, self.parts.controller) {
            (Side::Controller, Some(controller)) => controller.cast::<IConnectionPoint>(),
            (Side::Controller, None) => return Err(unsupported()),
            _ => self.parts.component.cast::<IConnectionPoint>(),
        }
        .ok_or_else(unsupported)?;
        let lent = message.lend(self.parts.host_state)?;
        // SAFETY: `[UI-thread & Connected]`, on the main thread; the message is live for the call, and a plugin
        // that releases it too often or keeps it cannot free it: it is pinned, and inert once `lent` drops.
        let r = unsafe { point.notify(lent.as_ptr()) };
        only_ok(op, r, "the plugin did not accept the message")
    }
}
