//! The commands and edits a plugin gave the component handler, until they are taken.

use std::collections::{HashMap, VecDeque};

use tutti_param::ParamId;
use tutti_units::Losses;

use crate::host::HostEvent;
use crate::host_state::HostState;

/// Something the plugin starts and later ends, by a command each.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Span {
    /// `beginEdit` to `endEdit` of a parameter.
    Gesture(ParamId),
    /// `startGroupEdit` to `finishGroupEdit`.
    Group,
    /// `IProgress::start` to `finish`.
    Progress(u64),
}

/// Which side of a [`Span`] a command is.
enum Side {
    Start(Span),
    End(Span),
    /// A command on its own.
    Neither,
}

fn side(event: &HostEvent) -> Side {
    match *event {
        HostEvent::BeginEdit(id) => Side::Start(Span::Gesture(id)),
        HostEvent::EndEdit { id, .. } => Side::End(Span::Gesture(id)),
        HostEvent::StartGroupEdit => Side::Start(Span::Group),
        HostEvent::FinishGroupEdit => Side::End(Span::Group),
        HostEvent::ProgressStart { id, .. } => Side::Start(Span::Progress(id)),
        HostEvent::ProgressFinish { id } => Side::End(Span::Progress(id)),
        _ => Side::Neither,
    }
}

/// An edited value not yet taken.
#[derive(Clone, Copy)]
struct Edited {
    value: f64,
    /// What [`Host::with_edit_stamp`](crate::Host::with_edit_stamp)'s function returned for it.
    stamp: Option<u64>,
    /// The take gives it once [`Raised::reads`] has reached this. An edit from another thread of
    /// the plugin's waits for one more read, so the commands before it can have been read.
    after: u64,
}

/// The commands and edits a plugin gave the component handler, from any thread, until they are
/// taken.
pub(crate) struct Raised {
    commands: VecDeque<HostEvent>,
    /// The commands the queue takes: a command past it is lost (`0` loses every one), but for the
    /// end of a span whose start it took.
    command_limit: usize,
    /// The spans started and not ended, and whether the queue took the start.
    open: HashMap<Span, bool>,
    /// The edit carrier: the latest value per parameter id the table has a slot for.
    edit_ids: Vec<u32>,
    edit_values: Vec<Option<Edited>>,
    edit_limit: usize,
    /// The ids whose slot holds a value, each once: what a take visits. It has room for
    /// `edit_limit` of them.
    edited: Vec<u32>,
    /// How often the app has read commands or edits.
    reads: u64,
}

impl Raised {
    /// Room for `commands`, and for the edits of `slack` parameters until
    /// [`reset_edit_ids`](Self::reset_edit_ids).
    pub(super) fn new(commands: usize, slack: usize) -> Self {
        Self {
            commands: VecDeque::with_capacity(commands),
            command_limit: commands,
            open: HashMap::new(),
            edit_ids: Vec::with_capacity(slack),
            edit_values: Vec::with_capacity(slack),
            edit_limit: slack,
            edited: Vec::with_capacity(slack),
            reads: 0,
        }
    }

    /// Replaces the edit carrier's table with `ids`, sorted, and `slack` spare slots.
    pub(crate) fn reset_edit_ids(&mut self, host_state: &HostState, ids: &[u32], slack: usize) {
        let limit = ids.len() + slack;
        let mut table = Vec::with_capacity(limit);
        table.extend_from_slice(ids);
        let mut values = Vec::with_capacity(limit);
        values.resize(table.len(), None);
        self.edit_ids = table;
        self.edit_values = values;
        self.edit_limit = limit;
        self.edited = Vec::with_capacity(limit);
        self.flag(host_state);
    }

    /// Records whether anything is queued, after a change.
    pub(super) fn flag(&self, host_state: &HostState) {
        host_state
            .notices
            .set_queued(!self.commands.is_empty() || !self.edited.is_empty());
    }

    /// Queues `event`, or counts it lost. The end of a span goes the way of its start: taken past
    /// the limit when the queue took the start, lost when it lost it.
    pub(super) fn push(&mut self, host_state: &HostState, event: HostEvent) {
        let room = self.commands.len() < self.command_limit;
        let takes = match side(&event) {
            Side::Start(span) => {
                let taken = self.open.entry(span).or_default();
                *taken |= room;
                room
            }
            Side::End(span) => self.open.remove(&span).unwrap_or(room),
            Side::Neither => room,
        };
        if takes {
            self.commands.push_back(event);
            self.flag(host_state);
        } else {
            host_state.lost.commands.add(Losses::lost(1));
        }
    }

    /// Records an edit of `id`; `false`, counted, for a value out of range or an id the carrier has
    /// no slot for.
    pub(super) fn edit(&mut self, host_state: &HostState, id: u32, value: f64) -> bool {
        let in_range = (0.0..=1.0).contains(&value);
        let edited = Some(Edited {
            value,
            stamp: host_state.edit_stamp(),
            after: self.reads + u64::from(!host_state.threads.main.is_current()),
        });
        let first = match self.edit_ids.binary_search(&id) {
            Ok(at) if in_range => std::mem::replace(&mut self.edit_values[at], edited).is_none(),
            Err(at) if in_range && self.edit_ids.len() < self.edit_limit => {
                self.edit_ids.insert(at, id);
                self.edit_values.insert(at, edited);
                true
            }
            _ => {
                host_state.lost.edits.add(Losses::refused(1));
                return false;
            }
        };
        if first {
            self.edited.push(id);
            self.flag(host_state);
        }
        true
    }

    /// The value of `id` not yet taken.
    pub(super) fn last(&self, id: u32) -> Option<f64> {
        let at = self.edit_ids.binary_search(&id).ok()?;
        self.edit_values[at].map(|edited| edited.value)
    }

    /// The oldest queued command, removed from the queue.
    pub(crate) fn pop_command(&mut self, host_state: &HostState) -> Option<HostEvent> {
        self.reads += 1;
        let command = self.commands.pop_front();
        self.flag(host_state);
        command
    }

    /// The ready edits since the last take, as `(id, value, stamp)` in id order, cleared. The others wait
    /// for the commands before them, which the next [`pop_command`](Self::pop_command) gives.
    pub(crate) fn take_edits(&mut self, host_state: &HostState) -> Vec<(u32, f64, Option<u64>)> {
        let mut out = Vec::with_capacity(self.edited.len());
        self.edited.sort_unstable();
        self.edited.retain(|&id| {
            let Ok(at) = self.edit_ids.binary_search(&id) else {
                return false;
            };
            match self.edit_values[at].take_if(|edited| edited.after <= self.reads) {
                Some(edited) => {
                    out.push((id, edited.value, edited.stamp));
                    false
                }
                None => true,
            }
        });
        self.reads += 1;
        self.flag(host_state);
        out
    }
}
