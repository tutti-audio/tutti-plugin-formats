//! The states a [`Plugin`](crate::Plugin) is in, as types.

mod sealed {
    pub trait Sealed {}
}

/// A state of a [`Plugin`](crate::Plugin): [`Inactive`], [`SetUp`], [`Active`]. Sealed.
pub trait State: sealed::Sealed {}

/// A state of a plugin on the main thread. Sealed.
pub trait Main: State {}

/// The states before activation: bus queries are allowed. Sealed.
pub trait PreActive: Main {}

/// The state before a (re)configuration: initialized and connected, not active. `setupProcessing` must run
/// ([`setup_processing`](crate::Plugin::setup_processing)) before the plugin is activated.
///
/// A new plugin is `Inactive`, and so is a [`SetUp`] plugin handed back by
/// [`Plugin::into_inactive`](crate::Plugin::into_inactive): VST 3 lets a host call `setupProcessing` again
/// before activation, so every call of this state is valid after a setup too.
#[derive(Debug)]
pub struct Inactive;
/// The state after `setupProcessing` (Setup Done): the plugin can be activated.
#[derive(Debug)]
pub struct SetUp;
/// The state after `setActive(true)`.
#[derive(Debug)]
pub struct Active;
/// The audio-thread context of a view of the plugin (the audio thread holds the role).
#[derive(Debug)]
pub struct Audio;

impl sealed::Sealed for Inactive {}
impl sealed::Sealed for SetUp {}
impl sealed::Sealed for Active {}
impl sealed::Sealed for Audio {}
impl State for Inactive {}
impl State for SetUp {}
impl State for Active {}
impl State for Audio {}
impl Main for Inactive {}
impl Main for SetUp {}
impl Main for Active {}
impl PreActive for Inactive {}
impl PreActive for SetUp {}
