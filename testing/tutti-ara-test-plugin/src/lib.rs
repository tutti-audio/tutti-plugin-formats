//! An independent ARA 2.3 plug-in in C99, the document controller side only: it has no companion API
//! and no CLAP or VST3 shell.
//!
//! The plug-in is written from the SDK's headers and compiled by `build.rs` with the platform's C
//! compiler (`c/ara_test_plugin.c`). It RECORDS what its host sent, in order, before it orders,
//! validates or repairs anything: every callback of its `ARADocumentControllerInterface` appends one
//! line to a log and returns, and it never refuses a call. It honours the `structSize` of every
//! struct the host hands it: a field is read only when `offset + size <= structSize`, otherwise the
//! log prints `n/a` for it.
//!
//! Before a controller exists it is configured through the `ara_test_set_*` functions declared here
//! (the factory, struct sizes, what a create answers, missing slots): an archive needs a controller. After
//! that, what it does is configured only by the archive the host restores into it: a script of lines (see
//! `c/ara_test_plugin.c`), which `store` writes back. Its global state is single-threaded for
//! configuration and the log; the doors that call into the host (`ara_test_audio_read` and the like) read
//! only what the controller's creation recorded and may be called from several threads.
//! [`ara_test_reset`] first.
//!
//! The functions are the plug-in's test door, not an API: every one is `unsafe` to call (a raw
//! pointer or a host ref goes in, the plug-in's globals are shared), and the C comments in
//! `c/ara_test_plugin.c` and the module list in `tests/smoke.rs` say what each does.

use core::ffi::{c_char, c_void};

use tutti_ara_sys::{
    ARAAPIGeneration, ARAAssertCategory, ARADocumentControllerRef, ARAFactory,
    ARAPlaybackTransformationFlags, ARAPlugInExtensionInstance, ARAPlugInInstanceRoleFlags,
    ARASize,
};

// SAFETY: every declaration matches `c/ara_test_plugin.c`, which is compiled in by `build.rs`.
unsafe extern "C" {
    // ---- configuration ----
    /// Returns the plug-in to its pristine state: configuration, log, counters, recorded host refs.
    pub unsafe fn ara_test_reset();
    /// The plug-in's factory, built from the current configuration on each call.
    pub unsafe fn ara_test_factory() -> *const ARAFactory;
    /// The generation range the factory declares.
    pub unsafe fn ara_test_set_generation_range(low: ARAAPIGeneration, high: ARAAPIGeneration);
    /// The `supportedPlaybackTransformationFlags` the factory declares.
    pub unsafe fn ara_test_set_transformation_flags(flags: ARAPlaybackTransformationFlags);
    /// The `structSize` the factory writes (0 is `sizeof`).
    pub unsafe fn ara_test_set_factory_struct_size(size: ARASize);
    /// What the controller's `getFactory` answers: 0 the factory, 1 NULL, 2 another factory.
    pub unsafe fn ara_test_set_get_factory(mode: i32);
    /// Whether the factory says `supportsStoringAudioFileChunks` (default: it does).
    pub unsafe fn ara_test_set_supports_chunks(supported: i32);
    /// How many readers the plug-in holds now.
    pub unsafe fn ara_test_held_readers() -> i32;
    /// The `structSize` of the `ARADocumentControllerInterface` (0 is `sizeof`).
    pub unsafe fn ara_test_set_dc_struct_size(size: ARASize);
    /// What a create call answers: `what` is `controller`, `musical_context`, `region_sequence`,
    /// `audio_source`, `audio_modification` or `playback_region`; mode 0 normal, 1 NULL, 2 `-1`.
    pub unsafe fn ara_test_set_create_result(what: *const c_char, mode: i32);
    /// Leaves the interface slot of that member name NULL; calls accumulate.
    pub unsafe fn ara_test_set_missing(callback: *const c_char);

    // ---- the log ----
    /// The number of lines logged.
    pub unsafe fn ara_test_log_len() -> usize;
    /// Line `i`, NUL-terminated, or NULL past the end.
    pub unsafe fn ara_test_log_line(i: usize) -> *const c_char;
    /// Empties the log.
    pub unsafe fn ara_test_log_clear();
    /// The lines dropped for want of room (4096 lines are kept).
    pub unsafe fn ara_test_log_lost() -> usize;

    // ---- what the plug-in saw ----
    /// How many times `initializeARAWithConfiguration` ran.
    pub unsafe fn ara_test_init_count() -> u32;
    /// How many times `uninitializeARA` ran.
    pub unsafe fn ara_test_uninit_count() -> u32;
    /// The `structSize` of the last configuration.
    pub unsafe fn ara_test_seen_config_size() -> ARASize;
    /// The `desiredApiGeneration` of the last configuration (0 when absent).
    pub unsafe fn ara_test_seen_generation() -> ARAAPIGeneration;
    /// The `assertFunctionAddress` the host passed (0 when absent or NULL).
    pub unsafe fn ara_test_seen_assert_cell() -> usize;
    /// What that cell holds now, as an integer (0 when there is no cell).
    pub unsafe fn ara_test_read_assert_cell() -> usize;
    /// Writes that cell, as a plug-in installing its own debug code would.
    pub unsafe fn ara_test_write_assert_cell(value: usize);
    /// Calls the function the cell holds, if any, with a non-NULL argument pointer.
    pub unsafe fn ara_test_raise_assert(category: ARAAssertCategory, text: *const c_char);

    // ---- host refs and tables ----
    /// The host ref the host sent in the create call with that `serial` (from 1), 0 if none; `kind` is
    /// `musical_context`, `region_sequence`, `audio_source`, `audio_modification` or `playback_region`.
    pub unsafe fn ara_test_host_ref(kind: *const c_char, serial: u32) -> usize;
    /// A controller host ref of the host instance: `audio`, `archiving`, `content`, `model_update`
    /// or `playback` (0 when the instance does not carry it).
    pub unsafe fn ara_test_controller_host_ref(which: *const c_char) -> usize;
    /// The `structSize` the host wrote in `instance`, `audio`, `archiving`, `content`, `model_update`
    /// or `playback` (0 for a table the host did not give).
    pub unsafe fn ara_test_host_struct_size(which: *const c_char) -> ARASize;
    /// Whether the table's pointer is non-NULL and its `structSize` covers all of `field`; -1 for an
    /// unknown table or field.
    pub unsafe fn ara_test_host_implements(table: *const c_char, field: *const c_char) -> i32;

    // ---- calls into the host (`cref` 0 is the real controller host ref of that interface) ----
    /// `createAudioReaderForSource`.
    pub unsafe fn ara_test_audio_create_reader(
        cref: usize,
        source_host_ref: usize,
        use64: i32,
    ) -> usize;
    /// `readAudioSamples` into `out`, planar, channel `c` at `out + c * count * element_size`.
    pub unsafe fn ara_test_audio_read(
        cref: usize,
        reader: usize,
        position: i64,
        count: i64,
        channels: u32,
        use64: i32,
        out: *mut c_void,
    ) -> i32;
    /// `destroyAudioReader`.
    pub unsafe fn ara_test_audio_destroy_reader(cref: usize, reader: usize);
    /// `getArchiveSize`.
    pub unsafe fn ara_test_archive_size(cref: usize, archive_reader: usize) -> ARASize;
    /// `readBytesFromArchive`.
    pub unsafe fn ara_test_archive_read(
        cref: usize,
        archive_reader: usize,
        position: ARASize,
        length: ARASize,
        buffer: *mut c_void,
    ) -> i32;
    /// `writeBytesToArchive`.
    pub unsafe fn ara_test_archive_write(
        cref: usize,
        archive_writer: usize,
        position: ARASize,
        length: ARASize,
        buffer: *const c_void,
    ) -> i32;
    /// `notifyDocumentArchivingProgress` (or the unarchiving one when `unarchiving` is non-zero).
    pub unsafe fn ara_test_archive_progress(cref: usize, value: f32, unarchiving: i32);
    /// `getDocumentArchiveID`.
    pub unsafe fn ara_test_archive_document_id(cref: usize, archive_reader: usize)
    -> *const c_char;
    /// `notifyAudioSourceAnalysisProgress`.
    pub unsafe fn ara_test_notify_analysis(
        cref: usize,
        source_host_ref: usize,
        state: i32,
        value: f32,
    );
    /// `notifyAudioSourceContentChanged` (`has_range` 0 passes a NULL range).
    pub unsafe fn ara_test_notify_source_content(
        cref: usize,
        host_ref: usize,
        has_range: i32,
        start: f64,
        duration: f64,
        flags: i32,
    );
    /// `notifyAudioModificationContentChanged`.
    pub unsafe fn ara_test_notify_modification_content(
        cref: usize,
        host_ref: usize,
        has_range: i32,
        start: f64,
        duration: f64,
        flags: i32,
    );
    /// `notifyPlaybackRegionContentChanged`.
    pub unsafe fn ara_test_notify_region_content(
        cref: usize,
        host_ref: usize,
        has_range: i32,
        start: f64,
        duration: f64,
        flags: i32,
    );
    /// `notifyDocumentDataChanged`.
    pub unsafe fn ara_test_notify_document_data(cref: usize);
    /// The reader ref the plug-in holds in slot `index` (0 when none): the one it created through the host when
    /// access was enabled while its archive said `hold_readers 1`.
    pub unsafe fn ara_test_held_reader(index: i32) -> usize;
    /// The archive ref the plug-in saw in its last `store` or `restore` (0 before one): a late call uses it.
    pub unsafe fn ara_test_stashed_archive_ref() -> usize;
    /// `isAudioSourceContentAvailable` of the host's content access, from the caller's thread and outside any
    /// call (`-99` when the host gave no content access).
    pub unsafe fn ara_test_host_content_available(cref: usize, subject: usize, content: i32)
    -> i32;
    /// A playback request to the host (`which`: 0 start, 1 stop, 2 position `a`, 3 cycle range `a` and `b`, 4
    /// enable cycle when `a` is non-zero), with the real playback controller ref when `cref` is 0.
    pub unsafe fn ara_test_playback(cref: usize, which: i32, a: f64, b: f64);
    /// Whether the host gave a content access controller.
    pub unsafe fn ara_test_content_present() -> i32;
    /// Whether the host gave a playback controller.
    pub unsafe fn ara_test_playback_present() -> i32;

    // ---- the companion shells' side: the plug-in extension, head and tail time ----
    /// What a companion shell's `bind` answers: logs `bind`, makes an instance and returns its
    /// `ARAPlugInExtensionInstance` (NULL for bind mode 1).
    pub unsafe fn ara_test_bind(
        controller: ARADocumentControllerRef,
        known: ARAPlugInInstanceRoleFlags,
        assigned: ARAPlugInInstanceRoleFlags,
    ) -> *const ARAPlugInExtensionInstance;
    /// How the next binds answer: 0 normal, 1 NULL, 2 an interface for a known, unassigned role, 3 no playback
    /// renderer interface though assigned, 4 a `structSize` below the first revision's, 5 a `structSize` that ends
    /// before the roles.
    pub unsafe fn ara_test_set_bind_mode(mode: i32);
    /// How many binds made an instance.
    pub unsafe fn ara_test_instance_count() -> u32;
    /// Logs `note <text>`: a shell marks its own events (its plug-in's destroy) in the plug-in's log.
    pub unsafe fn ara_test_note(text: *const c_char);
    /// What `getPlaybackRegionHeadAndTailTime` answers.
    pub unsafe fn ara_test_set_head_tail(head: f64, tail: f64);
    /// How many times `getPlaybackRegionHeadAndTailTime` ran (it logs nothing: a render thread may call it).
    pub unsafe fn ara_test_head_tail_calls() -> core::ffi::c_long;
    /// While set, every `getPlaybackRegionHeadAndTailTime` call waits inside the plug-in until it is cleared.
    pub unsafe fn ara_test_head_tail_hold(hold: i32);
    /// How many `getPlaybackRegionHeadAndTailTime` calls are inside the plug-in now.
    pub unsafe fn ara_test_head_tail_inside() -> core::ffi::c_long;
}
