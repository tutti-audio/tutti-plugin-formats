//! The states a [`Plugin`](crate::Plugin) is in, as types.

mod sealed {
    pub trait Sealed {}
}

/// A state of a [`Plugin`](crate::Plugin): [`Inactive`], [`SetUp`] or [`Active`]. Sealed, so no
/// other type implements it.
pub trait State: sealed::Sealed {}

/// A state of a plugin on the main thread. Sealed.
pub trait Main: State {}

/// A state before activation, in which buses can be changed. Sealed.
pub trait PreActive: Main {}

/// The state of a new plugin: initialized and connected, not yet set up.
///
/// [`setup_processing`](crate::Plugin::setup_processing) must run before the plugin is activated.
/// A [`SetUp`] plugin returned by [`Plugin::into_inactive`](crate::Plugin::into_inactive) is
/// `Inactive` again: VST 3 lets a host call `setupProcessing` again before activation.
#[derive(Debug)]
pub struct Inactive;
/// The state after `setupProcessing` ("Setup Done"): the plugin can be activated.
#[derive(Debug)]
pub struct SetUp;
/// The state after `setActive(true)` ("Activated").
#[derive(Debug)]
pub struct Active;
/// The context of a view used on the audio thread, while that thread has the role.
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
