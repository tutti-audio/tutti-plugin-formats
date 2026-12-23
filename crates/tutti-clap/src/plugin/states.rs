//! The states a [`Plugin`](super::Plugin) is in, as types.

pub(super) mod sealed {
    pub trait Sealed {}
}

/// A state a [`Plugin`](crate::Plugin) is in: [`Inactive`] or [`Active`], and with the `unstable-drafts` feature
/// `Activating` and `Deactivating`.
pub trait State: sealed::Sealed {}

/// A state a [`Plugin`](crate::Plugin) has on the main thread with its calls available: [`Inactive`] or [`Active`].
pub trait Main: State {}

/// The state of a plugin that is not activated: CLAP's `[main-thread & !active]` calls exist here.
#[derive(Debug)]
pub struct Inactive;

/// The state of an activated plugin: CLAP's `[main-thread & active]` calls exist here.
#[derive(Debug)]
pub struct Active;

/// The audio-thread context of an extension view: the type parameter of the views that exist on the audio
/// thread (a view's methods exist for the contexts CLAP's thread annotations allow).
#[derive(Debug)]
pub struct Audio;

impl sealed::Sealed for Inactive {}

impl sealed::Sealed for Active {}

impl State for Inactive {}

impl State for Active {}

impl Main for Inactive {}

impl Main for Active {}
