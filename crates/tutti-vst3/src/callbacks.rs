//! Private: the COM objects the host gives a plugin: the context passed to `initialize`, the
//! component handler, the connection proxies, and the messages and attribute lists `createInstance`
//! makes.
//!
//! Each is a `ComWrapper` of a payload that is `Send + Sync`: a plugin may call or release any of
//! them from any thread, and the last `release` drops the payload on its thread. A `!Send` part
//! lives in a [`MainCell`](crate::main_cell::MainCell), reachable only on the main thread. Every
//! method runs its body under the instance's panic guard.

mod attributes;
mod context;
mod handler;
mod proxy;
mod raised;

pub(crate) use attributes::{Attributes, Item, LentList, LentMessage, Own};
pub(crate) use context::{ContextObject, Faces, FactoryContext, HostContext, Plain, WithExchange};
pub(crate) use handler::{Handler, MainState};
pub(crate) use proxy::ConnectionProxy;
