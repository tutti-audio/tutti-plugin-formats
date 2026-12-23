//! The audio ports a plugin declares, as an activation reads them.

use crate::ext::MAX_ITEMS;
use crate::ext::audio_ports::Direction;
use clap_sys::ext::audio_ports::{
    CLAP_AUDIO_PORT_SUPPORTS_64BITS, CLAP_EXT_AUDIO_PORTS, clap_audio_port_info,
    clap_plugin_audio_ports,
};
use clap_sys::id::CLAP_INVALID_ID;
use clap_sys::plugin::clap_plugin;
use std::ptr;

/// One declared audio port.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PortDecl {
    pub(crate) id: u32,
    pub(crate) channels: u32,
    pub(crate) supports_64: bool,
    pub(crate) pair: u32,
    /// Where the port's channel pointers start in the scratch table.
    pub(crate) offset: usize,
}

/// The audio ports a plugin declared when it was activated.
#[derive(Debug, Default)]
pub(crate) struct PortLayout {
    pub(crate) inputs: Vec<PortDecl>,
    pub(crate) outputs: Vec<PortDecl>,
}

impl PortLayout {
    pub(crate) fn ports(&self, direction: Direction) -> &[PortDecl] {
        if direction.is_input() {
            &self.inputs
        } else {
            &self.outputs
        }
    }
}

pub(super) fn read_layout(plugin: &clap_plugin) -> Result<PortLayout, &'static str> {
    let Some(get_extension) = plugin.get_extension else {
        return Ok(PortLayout::default());
    };
    let plugin_ptr: *const clap_plugin = plugin;
    // SAFETY: `get_extension` is the plugin's, called with its own pointer and a NUL-terminated id.
    let ext = unsafe { get_extension(plugin_ptr, CLAP_EXT_AUDIO_PORTS.as_ptr()) }
        .cast::<clap_plugin_audio_ports>();
    // SAFETY: a non-null extension pointer is a `clap_plugin_audio_ports` the plugin keeps.
    let Some(ports) = (unsafe { ext.as_ref() }) else {
        return Ok(PortLayout::default());
    };
    let (Some(count), Some(get)) = (ports.count, ports.get) else {
        return Err("the plugin's audio-ports extension is incomplete");
    };
    let mut offset = 0usize;
    let mut read = |is_input: bool| -> Result<Vec<PortDecl>, &'static str> {
        // SAFETY: the plugin's own function, called as CLAP's audio-ports.h says.
        let n = unsafe { count(plugin_ptr, is_input) };
        if n > MAX_ITEMS {
            return Err("the plugin declares more audio ports than a host lists");
        }
        let mut decls = Vec::new();
        decls
            .try_reserve_exact(n as usize)
            .map_err(|_| "the plugin declares more audio ports than memory holds")?;
        for index in 0..n {
            let mut info = clap_audio_port_info {
                id: 0,
                name: [0; 256],
                flags: 0,
                channel_count: 0,
                port_type: ptr::null(),
                in_place_pair: CLAP_INVALID_ID,
            };
            // SAFETY: as above; `info` is a writable `clap_audio_port_info`.
            if !unsafe { get(plugin_ptr, index, is_input, &raw mut info) } {
                return Err("the plugin refused to describe a port it counted");
            }
            if tutti_buffers::ChannelCount::try_from(info.channel_count).is_err() {
                return Err("a port declares more channels than a buffer holds");
            }
            decls.push(PortDecl {
                id: info.id,
                channels: info.channel_count,
                supports_64: info.flags & CLAP_AUDIO_PORT_SUPPORTS_64BITS != 0,
                pair: info.in_place_pair,
                offset,
            });
            offset = offset
                .checked_add(info.channel_count as usize)
                .ok_or("the ports declare too many channels")?;
        }
        Ok(decls)
    };
    // Outputs first: their tables come first in the scratch.
    let outputs = read(false)?;
    let inputs = read(true)?;
    Ok(PortLayout { inputs, outputs })
}
