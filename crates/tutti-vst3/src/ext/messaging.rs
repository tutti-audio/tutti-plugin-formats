use std::ffi::CString;
use std::fmt;
use std::marker::PhantomData;

use tutti_vst3_sys::Steinberg::Vst::{IConnectionPoint, IConnectionPointTrait};

use crate::callbacks::{Item, LentMessage};
use crate::error::{Call, Error, ErrorKind};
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

impl Value {
    /// The integer of an [`Int`](Self::Int), `None` for another kind.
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

    /// The number of a [`Float`](Self::Float), `None` for another kind.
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

    /// The text of a [`String`](Self::String), `None` for another kind.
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

    /// The bytes of a [`Binary`](Self::Binary), `None` for another kind.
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
    /// With "build a message", [`ErrorKind::InvalidInput`] when `key` is empty or has a NUL, or a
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
    pub fn iter(&self) -> AttributeIter<'_> {
        AttributeIter(self.items.iter())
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

impl<'a> IntoIterator for &'a Attributes {
    type Item = (&'a str, &'a Value);
    type IntoIter = AttributeIter<'a>;

    fn into_iter(self) -> AttributeIter<'a> {
        self.iter()
    }
}

/// The keys and values of [`Attributes`], in the order they were first set.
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
    /// With "build a message", [`ErrorKind::InvalidInput`] when `id` is empty or has a NUL.
    pub fn new(id: impl Into<String>) -> Result<Self, Error> {
        let id = id.into();
        name(&id, "a message's id is empty or has a NUL")?;
        Ok(Self {
            id,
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
    /// With "build a message", [`ErrorKind::InvalidInput`] when `id` is empty or has a NUL; the id is kept.
    pub fn set_id(&mut self, id: impl Into<String>) -> Result<(), Error> {
        let id = id.into();
        name(&id, "a message's id is empty or has a NUL")?;
        self.id = id;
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
/// [`Plugin::messaging`](crate::Plugin::messaging) gives. The module docs are the guide.
///
/// Every call is `[UI-thread & Connected]`, and the view is `!Send`.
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
    /// The plugin is lent the message for the call, as the header's `notify` is (a message the plugin wants
    /// later is copied out of it). The message is inert once `send` returns: a plugin that kept a pointer reads
    /// refusals (a null id, a null attribute list). A plugin that touches the message's reference count
    /// (`addRef`, `queryInterface`, or a `release` it does not own) may hold it, and a thread of the plugin may
    /// call it at any time, so the binding parks the small object instead of freeing it (the next message takes
    /// it back when the plugin's count is at the owner's and never when the plugin still holds it; see
    /// [`Counts::parked_objects`](crate::Counts::parked_objects)).
    ///
    /// # Errors
    ///
    /// With "send a message", [`ErrorKind::Unsupported`] when the half has no `IConnectionPoint`, or no
    /// such half exists (a plugin with no controller); [`ErrorKind::Refused`] (or the kind the answer names,
    /// see the module docs) when it does not answer `kResultOk`; [`ErrorKind::InvalidInput`] when the message
    /// cannot be turned into an `IMessage` (a message built by `Message::new` and the setters cannot fail
    /// here).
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
