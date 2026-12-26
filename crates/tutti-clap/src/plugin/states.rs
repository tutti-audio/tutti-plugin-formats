//! The states a [`Plugin`](super::Plugin) is in, as types.

pub(super) mod sealed {
    pub trait Sealed {}
}

/// A state a [`Plugin`](crate::Plugin) can be in.
///
/// The states are [`Inactive`] and [`Active`], and with the `unstable-drafts` feature `Activating`
/// and `Deactivating`.
///
/// `State` and [`Main`] are sealed: they name the states and cannot be implemented elsewhere. In
/// the two states of a background job, only the calls that cannot race the job exist.
pub trait State: sealed::Sealed {}

/// A state whose calls are available on the main thread: [`Inactive`] or [`Active`].
pub trait Main: State {}

/// The state of a plugin that is not activated: CLAP's `[main-thread & !active]` calls exist here.
#[derive(Debug)]
pub struct Inactive;

/// The state of an activated plugin: CLAP's `[main-thread & active]` calls exist here.
#[derive(Debug)]
pub struct Active;

/// The audio-thread context of an extension view: the type parameter of the views that exist on the
/// audio thread (a view's methods exist for the contexts CLAP's thread annotations allow).
#[derive(Debug)]
pub struct Audio;

impl sealed::Sealed for Inactive {}

impl sealed::Sealed for Active {}

impl State for Inactive {}

impl State for Active {}

impl Main for Inactive {}

impl Main for Active {}
