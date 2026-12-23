//! The `clap_host_resource_directory` the binding gives a plugin (`ext/draft`).

use clap_sys::ext::draft::resource_directory::clap_host_resource_directory;
use clap_sys::host::clap_host;

use super::{HostBlock, block, queue_command};
use crate::ext::resource_directory::DirectoryAccess;
use crate::host::HostEvent;

pub(super) static RESOURCE_DIRECTORY: clap_host_resource_directory = clap_host_resource_directory {
    request_directory: Some(request_directory),
    release_directory: Some(release_directory),
};

fn served(block: &HostBlock, access: DirectoryAccess) -> bool {
    block.facts.resource_directories.contains(access.flag())
}

/// True when the request was queued: the app serves that access and the queue took it. An access the app
/// does not serve is answered false and is no loss: it was never offered.
unsafe extern "C" fn request_directory(host: *const clap_host, is_shared: bool) -> bool {
    // SAFETY: the plugin passes the `clap_host` it was given.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    let access = DirectoryAccess::from_shared(is_shared);
    served(block, access) && queue_command(block, || Some(HostEvent::RequestDirectory { access }))
}

unsafe extern "C" fn release_directory(host: *const clap_host, is_shared: bool) {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    let access = DirectoryAccess::from_shared(is_shared);
    if served(block, access) {
        queue_command(block, || Some(HostEvent::ReleaseDirectory { access }));
    }
}
