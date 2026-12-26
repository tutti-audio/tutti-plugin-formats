mod audio_modification;
mod audio_source;
mod musical_context;
mod playback_region;
mod region_sequence;

use std::hash::Hash;

use tutti_ara_sys as sys;

use crate::controller::{Edit, callback};
use crate::controller_state::{ControllerState, Tables, to_raw};
use crate::error::{Error, ErrorKind};
use crate::factory::Companion;
use crate::properties::DocumentProperties;
use crate::table::{Handle, ObjectTable};
use crate::value::{ChannelArrangement, TimeRange};

pub(crate) use audio_source::set_access;

fn not_found(call: &'static str, what: &str, id: u64) -> Error {
    Error::in_call(
        ErrorKind::NotFound,
        call,
        format_args!("the controller holds no {what} {id}"),
    )
}

fn busy(call: &'static str, what: &str, count: u32, dependents: &str) -> Error {
    Error::in_call(
        ErrorKind::Busy,
        call,
        format_args!("{count} {dependents} still refer to the {what}"),
    )
}

/// The range of a content change as the pointer the plug-in reads, after the header's rule for it.
pub(crate) fn range_raw<D>(
    call: &'static str,
    range: Option<TimeRange<D>>,
) -> Result<Option<sys::ARAContentTimeRange>, Error> {
    range
        .map(|range| {
            if range.is_valid() {
                Ok(sys::ARAContentTimeRange {
                    start: range.start().get(),
                    duration: range.duration().get(),
                })
            } else {
                Err(Error::invalid(
                    call,
                    "a range's start is finite and its duration is finite and not negative",
                ))
            }
        })
        .transpose()
}

pub(crate) fn range_ptr(
    range: &Option<sys::ARAContentTimeRange>,
) -> *const sys::ARAContentTimeRange {
    range.as_ref().map_or(std::ptr::null(), std::ptr::from_ref)
}

/// "Host shall use the data type associated with the companion API that was used to create the
/// respective document controller."
fn check_arrangement(
    call: &'static str,
    companion: Companion,
    arrangement: &ChannelArrangement,
) -> Result<(), Error> {
    let ok = match arrangement {
        ChannelArrangement::Undefined => true,
        ChannelArrangement::Vst3(_) => companion == Companion::Vst3,
        ChannelArrangement::CoreAudio(_) => companion == Companion::Au,
        ChannelArrangement::ClapMap(_) | ChannelArrangement::ClapAmbisonic(_) => {
            companion == Companion::Clap
        }
    };
    if ok {
        Ok(())
    } else {
        Err(Error::invalid(
            call,
            format_args!(
                "the channel arrangement is not the data type of the controller's companion API ({companion:?})"
            ),
        ))
    }
}

/// A plug-in ref that is neither null nor `-1`.
fn valid_ref<T>(pointer: *mut T) -> bool {
    !pointer.is_null() && pointer.addr() != usize::MAX
}

/// Ends the reservation of a failed create, or commits its plug-in ref.
fn settle<I: Copy + Eq + Hash, M>(
    state: &ControllerState,
    call: &'static str,
    select: fn(&mut Tables) -> &mut ObjectTable<I, M>,
    handle: Handle,
    created: Result<Result<usize, Error>, Error>,
    what: &str,
) -> Result<usize, Error> {
    let mut tables = state.tables.lock();
    let table = select(&mut tables);
    match created.and_then(|inner| inner) {
        Ok(0) => {
            table.remove(handle);
            Err(Error::malformed(
                call,
                format_args!("the plug-in returned a null or -1 ref for the {what}"),
            ))
        }
        Ok(plugin_ref) => {
            table.commit(handle, plugin_ref);
            Ok(plugin_ref)
        }
        Err(error) => {
            table.remove(handle);
            Err(error)
        }
    }
}

/// The ref as the table keeps it; 0 stands for a null or `-1` ref, which `settle` refuses.
fn ref_result<T>(pointer: *mut T) -> usize {
    if valid_ref(pointer) {
        to_raw(pointer)
    } else {
        0
    }
}

impl Edit<'_> {
    fn state(&self) -> &ControllerState {
        &self.controller.state
    }

    /// Changes the document's properties (`updateDocumentProperties`).
    ///
    /// # Errors
    ///
    /// Returns [`InvalidInput`](ErrorKind::InvalidInput) for a name with a NUL.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::DocumentProperties;
    ///
    /// # let main = main_thread();
    /// let mut controller = empty(main);
    /// let mut edit = controller.edit()?;
    /// edit.update_document(&DocumentProperties::new().with_name("demo song (final)"))?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
    #[must_use = "the call can be refused before it reaches the plug-in"]
    pub fn update_document(&mut self, properties: &DocumentProperties<'_>) -> Result<(), Error> {
        const CALL: &str = "update the document";
        let state = self.state();
        let (controller, update) = callback!(state, CALL, updateDocumentProperties)?;
        properties.with_raw(CALL, |raw| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function with its own controller ref; `raw` is valid for the call.
                unsafe { update(controller, raw) }
            })
        })?
    }
}

/// What the destroy of one kind of model object differs in.
struct ObjectKind<I, M> {
    /// The kind as an error names it.
    name: &'static str,
    /// The table its objects are in.
    table: fn(&mut Tables) -> &mut ObjectTable<I, M>,
    /// What still refers to an object, and how many: the destroy is refused while there is any.
    referrers: fn(&M) -> Option<(u32, &'static str)>,
    /// Takes a destroyed object out of what it referred to.
    unlink: fn(&mut Tables, &M),
}

/// The destroy of one object: refuse with referrers before the plug-in is reached, mark the entry
/// `Destroying` for the duration of the call (the plug-in may call back while it tears down), then
/// free the slot.
fn destroy_object<I: Copy + Eq + Hash + Into<u64>, M>(
    state: &ControllerState,
    call: &'static str,
    kind: &ObjectKind<I, M>,
    id: I,
    plugin: impl FnOnce(Handle, usize) -> Result<(), Error>,
) -> Result<(), Error> {
    let (handle, plugin_ref) = {
        let mut tables = state.tables.lock();
        let table = (kind.table)(&mut tables);
        let Some((handle, entry)) = table.live(id) else {
            return Err(not_found(call, kind.name, id.into()));
        };
        if let Some((count, referrers)) = (kind.referrers)(&entry.meta) {
            return Err(busy(call, kind.name, count, referrers));
        }
        let entry = table.get_mut(handle).expect("the entry was just found");
        entry.state = crate::table::State::Destroying;
        (handle, entry.plugin_ref)
    };
    let called = plugin(handle, plugin_ref);
    let mut tables = state.tables.lock();
    if let Some(entry) = (kind.table)(&mut tables).remove(handle) {
        (kind.unlink)(&mut tables, &entry.meta);
    }
    called
}
