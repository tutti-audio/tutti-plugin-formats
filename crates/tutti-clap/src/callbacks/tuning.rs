//! The `clap_host_tuning` the binding gives a plugin (`ext/draft`).

use clap_sys::ext::draft::tuning::{clap_host_tuning, clap_tuning_info};
use clap_sys::host::clap_host;
use clap_sys::id::clap_id;
use tutti_midi1::MidiChannel;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_units::Samples;

use super::{app_trait, block};
use crate::ext::write_field;
use crate::id::Id;

pub(super) static TUNING: clap_host_tuning = clap_host_tuning {
    get_relative: Some(tuning_get_relative),
    should_play: Some(tuning_should_play),
    get_tuning_count: Some(tuning_count),
    get_info: Some(tuning_info),
};

/// The call's arguments in MIDI's range (the channel `-1` is global, `None`), or `None` for the neutral
/// answer.
fn tuning_key(channel: i32, key: i32) -> Option<(Option<MidiChannel>, NoteNumber)> {
    let channel = match channel {
        -1 => None,
        c => Some(MidiChannel::new(u8::try_from(c).ok()?)?),
    };
    Some((channel, NoteNumber::new(u8::try_from(key).ok()?)?))
}

/// `[audio-thread & in-process]`: the app's answer only inside `process` or a pool task; `0.0` otherwise.
unsafe extern "C" fn tuning_get_relative(
    host: *const clap_host,
    tuning_id: clap_id,
    channel: i32,
    key: i32,
    sample_offset: u32,
) -> f64 {
    // SAFETY: the plugin passes the `clap_host` it was given.
    let Some(block) = (unsafe { block(host) }) else {
        return 0.0;
    };
    block.host_state.guarded(0.0, || {
        let Some(tuning) = &block.facts.tuning else {
            return 0.0;
        };
        let Some((channel, key)) = tuning_key(channel, key) else {
            return 0.0;
        };
        if !crate::call_scope::inside(block.host_state.id) {
            block.host_state.refused.refuse_audio_thread();
            return 0.0;
        }
        tuning.relative(
            Id::new(tuning_id),
            channel,
            key,
            Samples::new(sample_offset as usize),
        )
    })
}

/// `[audio-thread & in-process]`: `true` (play) outside such a call.
unsafe extern "C" fn tuning_should_play(
    host: *const clap_host,
    tuning_id: clap_id,
    channel: i32,
    key: i32,
) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return true;
    };
    block.host_state.guarded(true, || {
        let Some(tuning) = &block.facts.tuning else {
            return true;
        };
        let Some((channel, key)) = tuning_key(channel, key) else {
            return true;
        };
        if !crate::call_scope::inside(block.host_state.id) {
            block.host_state.refused.refuse_audio_thread();
            return true;
        }
        tuning.should_play(Id::new(tuning_id), channel, key)
    })
}

unsafe extern "C" fn tuning_count(host: *const clap_host) -> u32 {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return 0;
    };
    block.host_state.guarded(0, || {
        app_trait(block, &block.tuning_pool, 0, |pool| {
            u32::try_from(pool.tunings().len()).unwrap_or(u32::MAX)
        })
    })
}

unsafe extern "C" fn tuning_info(
    host: *const clap_host,
    index: u32,
    info: *mut clap_tuning_info,
) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    block.host_state.guarded(false, || {
        app_trait(block, &block.tuning_pool, false, |pool| {
            let Some(found) = pool.tunings().get(index as usize) else {
                return false;
            };
            // SAFETY: the plugin passes a writable struct; null is refused.
            let Some(out) = (unsafe { info.as_mut() }) else {
                return false;
            };
            let mut name = [0; clap_sys::string_sizes::CLAP_NAME_SIZE];
            // `TuningInfo::new` checked the name: it fits with its NUL.
            if !write_field(&mut name, found.name()) {
                return false;
            }
            *out = clap_tuning_info {
                tuning_id: found.tuning_id().get(),
                name,
                is_dynamic: found.is_dynamic(),
            };
            true
        })
    })
}
