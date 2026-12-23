//! The states a [`Plugin`](super::Plugin) is in, as types.

mod sealed {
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

/// The state of a plugin whose activation runs on a background thread
/// ([`Plugin::activate_in_background`](crate::Plugin::activate_in_background)): none of the calls that need it inactive or active exist.
#[cfg(feature = "unstable-drafts")]
#[derive(Debug)]
pub struct Activating;

/// The state of an active plugin whose deactivation runs on a background thread
/// ([`Plugin::deactivate_in_background`](crate::Plugin::deactivate_in_background)).
#[cfg(feature = "unstable-drafts")]
#[derive(Debug)]
pub struct Deactivating;

impl sealed::Sealed for Inactive {}

impl sealed::Sealed for Active {}

impl State for Inactive {}

impl State for Active {}

impl Main for Inactive {}

impl Main for Active {}

#[cfg(feature = "unstable-drafts")]
impl sealed::Sealed for Activating {}

#[cfg(feature = "unstable-drafts")]
impl sealed::Sealed for Deactivating {}

#[cfg(feature = "unstable-drafts")]
impl State for Activating {}

#[cfg(feature = "unstable-drafts")]
impl State for Deactivating {}

/// A [`Plugin`](crate::Plugin) state that is the transition of a background job: [`Activating`] or [`Deactivating`].
#[cfg(feature = "unstable-drafts")]
pub trait Transition: State {}

#[cfg(feature = "unstable-drafts")]
impl Transition for Activating {}

#[cfg(feature = "unstable-drafts")]
impl Transition for Deactivating {}
