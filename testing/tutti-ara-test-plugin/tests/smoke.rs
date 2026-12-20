//! Drives the C plug-in through `tutti-ara-sys` only, as a host would, so the plug-in itself is proven:
//! what it declares, what it logs, how it honours a `structSize`, and what it sends back to a host.
//!
//! The plug-in's state is global, so each test takes `LOCK` and resets the plug-in first.
#![allow(
    unsafe_code,
    clippy::missing_safety_doc,
    clippy::field_reassign_with_default,
    clippy::manual_dangling_ptr
)]

use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::{Mutex, MutexGuard};

use tutti_ara_sys::{
    ARAAudioAccessControllerInterface, ARAAudioModificationProperties, ARAAudioSourceProperties,
    ARAColor, ARAContentTimeRange, ARADocumentControllerHostInstance,
    ARADocumentControllerInstance, ARADocumentControllerInterface, ARADocumentProperties,
    ARAFactory, ARAInterfaceConfiguration, ARAModelUpdateControllerInterface,
    ARAMusicalContextProperties, ARAPlaybackRegionProperties, ARARegionSequenceProperties,
    implemented_size, read_field,
};
use tutti_ara_test_plugin::*;

static LOCK: Mutex<()> = Mutex::new(());
/// What the test host's model-update table received.
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Takes the plug-in for the test and puts it in its pristine state.
fn plug_in() -> MutexGuard<'static, ()> {
    let guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // SAFETY: the guard serialises every call into the plug-in's globals.
    unsafe { ara_test_reset() };
    NOTES.lock().unwrap_or_else(|p| p.into_inner()).clear();
    guard
}

fn c(text: &str) -> CString {
    CString::new(text).unwrap()
}

fn log() -> Vec<String> {
    // SAFETY: the plug-in's lines are NUL-terminated and valid for the call.
    unsafe {
        (0..ara_test_log_len())
            .map(|i| {
                CStr::from_ptr(ara_test_log_line(i))
                    .to_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }
}

fn notes() -> Vec<String> {
    NOTES.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

fn note(text: String) {
    NOTES.lock().unwrap_or_else(|p| p.into_inner()).push(text);
}

fn range_text(range: *const ARAContentTimeRange) -> String {
    if range.is_null() {
        return "NULL".into();
    }
    // SAFETY: the plug-in passes a valid range or NULL.
    let range = unsafe { *range };
    format!("{},{}", { range.start }, { range.duration })
}

unsafe extern "C" fn on_analysis(
    cref: *mut tutti_ara_sys::ARAModelUpdateControllerHostRefMarkupType,
    source: *mut tutti_ara_sys::ARAAudioSourceHostRefMarkupType,
    state: i32,
    value: f32,
) {
    note(format!(
        "analysis cref={:#x} source={:#x} state={state} value={value}",
        cref as usize, source as usize
    ));
}
unsafe extern "C" fn on_source(
    cref: *mut tutti_ara_sys::ARAModelUpdateControllerHostRefMarkupType,
    source: *mut tutti_ara_sys::ARAAudioSourceHostRefMarkupType,
    range: *const ARAContentTimeRange,
    flags: i32,
) {
    note(format!(
        "source cref={:#x} ref={:#x} range={} flags={flags}",
        cref as usize,
        source as usize,
        range_text(range)
    ));
}
unsafe extern "C" fn on_document(
    cref: *mut tutti_ara_sys::ARAModelUpdateControllerHostRefMarkupType,
) {
    note(format!("document cref={:#x}", cref as usize));
}

const MODEL_REF: usize = 0x4d00;

fn model_update_table() -> ARAModelUpdateControllerInterface {
    let mut table = ARAModelUpdateControllerInterface::default();
    table.structSize =
        implemented_size::<ARAModelUpdateControllerInterface>("notifyDocumentDataChanged");
    table.notifyAudioSourceAnalysisProgress = Some(on_analysis);
    table.notifyAudioSourceContentChanged = Some(on_source);
    table.notifyDocumentDataChanged = Some(on_document);
    table
}

fn host_instance(
    model_update: &ARAModelUpdateControllerInterface,
) -> ARADocumentControllerHostInstance {
    let mut host = ARADocumentControllerHostInstance::default();
    host.structSize =
        implemented_size::<ARADocumentControllerHostInstance>("playbackControllerInterface");
    host.modelUpdateControllerHostRef = MODEL_REF as *mut _;
    host.modelUpdateControllerInterface = model_update;
    host.audioAccessControllerHostRef = 0xa0d10 as *mut _;
    host
}

/// Creates the plug-in's document controller as a host does and returns its interface and ref.
unsafe fn create_controller(
    host: &ARADocumentControllerHostInstance,
) -> (
    ARADocumentControllerInterface,
    tutti_ara_sys::ARADocumentControllerRef,
) {
    let name = c("Song");
    let mut properties = ARADocumentProperties::default();
    properties.structSize = implemented_size::<ARADocumentProperties>("name");
    properties.name = name.as_ptr();
    // SAFETY: the factory is the plug-in's static struct, and it is called with valid arguments.
    let instance = unsafe {
        let factory = ara_test_factory();
        let create = read_field!(*factory, createDocumentControllerWithDocument).unwrap();
        create(host, &properties)
    };
    assert!(!instance.is_null());
    // SAFETY: the instance and its interface are the plug-in's statics.
    unsafe {
        let instance: ARADocumentControllerInstance = *instance;
        (
            *read_field!(instance, documentControllerInterface),
            read_field!(instance, documentControllerRef),
        )
    }
}

fn text(ptr: *const c_char) -> String {
    // SAFETY: the factory's strings are NUL-terminated statics.
    unsafe { CStr::from_ptr(ptr).to_str().unwrap().to_owned() }
}

#[test]
fn the_factory_declares_what_the_configuration_says() {
    let _guard = plug_in();
    // SAFETY: the guard serialises calls; the factory is a static struct of the plug-in.
    unsafe {
        let factory: ARAFactory = *ara_test_factory();
        assert_eq!({ factory.structSize }, size_of::<ARAFactory>());
        assert_eq!(
            text({ factory.factoryID }),
            "org.example.ara-test.factory.v1"
        );
        assert_eq!(text({ factory.plugInName }), "Test Plug-In");
        assert_eq!(text({ factory.manufacturerName }), "Example Maker");
        assert_eq!(text({ factory.informationURL }), "https://example.invalid/");
        assert_eq!(text({ factory.version }), "1.2.3");
        assert_eq!(
            text({ factory.documentArchiveID }),
            "org.example.ara-test.archive.v2"
        );
        assert_eq!({ factory.compatibleDocumentArchiveIDsCount }, 2);
        assert_eq!(
            text(*{ factory.compatibleDocumentArchiveIDs }),
            "org.example.ara-test.archive.v1"
        );
        assert_eq!(
            text(*{ factory.compatibleDocumentArchiveIDs }.add(1)),
            "org.example.ara-test.archive.v0"
        );
        assert_eq!({ factory.analyzeableContentTypesCount }, 2);
        assert_eq!(
            *{ factory.analyzeableContentTypes },
            tutti_ara_sys::kARAContentTypeNotes
        );
        assert_eq!(
            *{ factory.analyzeableContentTypes }.add(1),
            tutti_ara_sys::kARAContentTypeTempoEntries
        );
        assert_eq!(
            { factory.lowestSupportedApiGeneration },
            tutti_ara_sys::kARAAPIGeneration_2_0_Final
        );
        assert_eq!(
            { factory.highestSupportedApiGeneration },
            tutti_ara_sys::kARAAPIGeneration_2_3_Final
        );
        assert_eq!(
            { factory.supportedPlaybackTransformationFlags },
            tutti_ara_sys::kARAPlaybackTransformationTimestretch
                | tutti_ara_sys::kARAPlaybackTransformationTimestretchReflectingTempo
                | tutti_ara_sys::kARAPlaybackTransformationContentBasedFades
        );
        assert_eq!(
            { factory.supportsStoringAudioFileChunks },
            tutti_ara_sys::kARATrue
        );

        ara_test_set_generation_range(3, 4);
        ara_test_set_transformation_flags(1);
        ara_test_set_factory_struct_size(40);
        let factory: ARAFactory = *ara_test_factory();
        assert_eq!(
            ({ factory.lowestSupportedApiGeneration }, {
                factory.highestSupportedApiGeneration
            }),
            (3, 4)
        );
        assert_eq!({ factory.supportedPlaybackTransformationFlags }, 1);
        assert_eq!({ factory.structSize }, 40);

        ara_test_reset();
        let factory: ARAFactory = *ara_test_factory();
        assert_eq!({ factory.structSize }, size_of::<ARAFactory>());
        assert_eq!(
            { factory.highestSupportedApiGeneration },
            tutti_ara_sys::kARAAPIGeneration_2_3_Final
        );
    }
}

static CELL_HITS: Mutex<Vec<(i32, bool, String)>> = Mutex::new(Vec::new());
unsafe extern "C" fn host_assert(category: i32, argument: *const c_void, diagnosis: *const c_char) {
    CELL_HITS
        .lock()
        .unwrap()
        .push((category, !argument.is_null(), text(diagnosis)));
}
unsafe extern "C" fn plug_in_assert(_: i32, _: *const c_void, _: *const c_char) {}

#[test]
fn initialize_counts_and_the_assert_cell_is_shared() {
    let _guard = plug_in();
    CELL_HITS.lock().unwrap().clear();
    let mut cell: tutti_ara_sys::ARAAssertFunction = Some(host_assert);
    let mut config = ARAInterfaceConfiguration::default();
    config.structSize = implemented_size::<ARAInterfaceConfiguration>("assertFunctionAddress");
    config.desiredApiGeneration = tutti_ara_sys::kARAAPIGeneration_2_3_Final;
    config.assertFunctionAddress = &mut cell;
    // SAFETY: the guard serialises calls; `config` and `cell` outlive them.
    unsafe {
        let factory = ara_test_factory();
        read_field!(*factory, initializeARAWithConfiguration).unwrap()(&config);
        assert_eq!(ara_test_init_count(), 1);
        assert_eq!(ara_test_uninit_count(), 0);
        assert_eq!(ara_test_seen_config_size(), { config.structSize });
        assert_eq!(
            ara_test_seen_generation(),
            tutti_ara_sys::kARAAPIGeneration_2_3_Final
        );
        assert_eq!(ara_test_seen_assert_cell(), &raw const cell as usize);
        assert_eq!(
            ara_test_read_assert_cell(),
            host_assert as *const () as usize
        );

        ara_test_raise_assert(-2, c"bad state".as_ptr());
        assert_eq!(
            *CELL_HITS.lock().unwrap(),
            vec![(-2, true, "bad state".to_owned())]
        );

        ara_test_write_assert_cell(plug_in_assert as *const () as usize);
        assert_eq!(
            cell.map(|f| f as *const () as usize),
            Some(plug_in_assert as *const () as usize)
        );
        assert_eq!(
            ara_test_read_assert_cell(),
            plug_in_assert as *const () as usize
        );
        ara_test_raise_assert(-1, c"ignored".as_ptr());
        assert_eq!(CELL_HITS.lock().unwrap().len(), 1);

        read_field!(*factory, uninitializeARA).unwrap()();
        assert_eq!(ara_test_uninit_count(), 1);
    }
    assert_eq!(
        log(),
        vec![
            format!("initialize gen=6 struct_size={}", { config.structSize }),
            "uninitialize".to_owned()
        ]
    );
}

#[test]
fn a_configuration_that_ends_before_a_field_has_no_such_field() {
    let _guard = plug_in();
    let mut config = ARAInterfaceConfiguration::default();
    config.structSize = implemented_size::<ARAInterfaceConfiguration>("structSize");
    config.desiredApiGeneration = 6;
    // SAFETY: the guard serialises calls; the plug-in reads `config` only as far as its structSize.
    unsafe {
        read_field!(*ara_test_factory(), initializeARAWithConfiguration).unwrap()(&config);
        assert_eq!(ara_test_seen_generation(), 0);
        assert_eq!(ara_test_seen_assert_cell(), 0);
        assert_eq!(ara_test_read_assert_cell(), 0);
    }
    assert_eq!(
        log(),
        vec![format!(
            "initialize gen=n/a struct_size={}",
            implemented_size::<ARAInterfaceConfiguration>("structSize")
        )]
    );
}

#[test]
fn a_model_round_logs_the_exact_lines() {
    let _guard = plug_in();
    let model = model_update_table();
    let host = host_instance(&model);
    let name = c("Ctx");
    let color = ARAColor {
        r: 0.25,
        g: 0.5,
        b: 1.0,
    };
    // SAFETY: the guard serialises calls; every pointer handed over outlives the calls.
    unsafe {
        let (dc, cref) = create_controller(&host);
        assert_eq!(
            log(),
            vec![format!(
                "createDocumentController name=Song host_struct_size={} props_struct_size={}",
                { host.structSize },
                implemented_size::<ARADocumentProperties>("name")
            )]
        );
        ara_test_log_clear();

        read_field!(dc, beginEditing).unwrap()(cref);
        let mut context = ARAMusicalContextProperties::default();
        context.structSize = implemented_size::<ARAMusicalContextProperties>("color");
        context.name = name.as_ptr();
        context.orderIndex = 7;
        context.color = &color;
        let mc = read_field!(dc, createMusicalContext).unwrap()(cref, 0x1001 as *mut _, &context);
        assert_eq!(mc as usize, 0x1_0001);
        read_field!(dc, updateMusicalContextProperties).unwrap()(cref, mc, &context);
        let range = ARAContentTimeRange {
            start: 1.5,
            duration: 2.25,
        };
        read_field!(dc, updateMusicalContextContent).unwrap()(cref, mc, &range, 3);
        read_field!(dc, updateMusicalContextContent).unwrap()(cref, mc, std::ptr::null(), 0);

        let mut sequence = ARARegionSequenceProperties::default();
        sequence.structSize = implemented_size::<ARARegionSequenceProperties>("color");
        sequence.name = name.as_ptr();
        sequence.orderIndex = 2;
        sequence.musicalContextRef = mc;
        let rs = read_field!(dc, createRegionSequence).unwrap()(cref, 0x2001 as *mut _, &sequence);
        assert_eq!(rs as usize, 0x2_0001);
        read_field!(dc, updateRegionSequenceProperties).unwrap()(cref, rs, &sequence);

        let id = c("src-id");
        let mut source = ARAAudioSourceProperties::default();
        source.structSize = implemented_size::<ARAAudioSourceProperties>("channelArrangement");
        source.name = name.as_ptr();
        source.persistentID = id.as_ptr();
        source.sampleCount = 48_000;
        source.sampleRate = 44_100.0;
        source.channelCount = 2;
        source.merits64BitSamples = 1;
        let a_s = read_field!(dc, createAudioSource).unwrap()(cref, 0x3001 as *mut _, &source);
        assert_eq!(a_s as usize, 0x3_0001);
        read_field!(dc, updateAudioSourceProperties).unwrap()(cref, a_s, &source);
        read_field!(dc, updateAudioSourceContent).unwrap()(cref, a_s, &range, 5);
        read_field!(dc, enableAudioSourceSamplesAccess).unwrap()(cref, a_s, 1);
        read_field!(dc, deactivateAudioSourceForUndoHistory).unwrap()(cref, a_s, 0);

        let mut modification = ARAAudioModificationProperties::default();
        modification.structSize =
            implemented_size::<ARAAudioModificationProperties>("persistentID");
        modification.name = name.as_ptr();
        modification.persistentID = id.as_ptr();
        let am = read_field!(dc, createAudioModification).unwrap()(
            cref,
            a_s,
            0x4001 as *mut _,
            &modification,
        );
        assert_eq!(am as usize, 0x4_0001);
        let clone = read_field!(dc, cloneAudioModification).unwrap()(
            cref,
            am,
            0x4002 as *mut _,
            &modification,
        );
        assert_eq!(clone as usize, 0x4_0002);
        read_field!(dc, updateAudioModificationProperties).unwrap()(cref, clone, &modification);
        read_field!(dc, deactivateAudioModificationForUndoHistory).unwrap()(cref, am, 1);

        let mut region = ARAPlaybackRegionProperties::default();
        region.structSize = implemented_size::<ARAPlaybackRegionProperties>("color");
        region.transformationFlags = 3;
        region.startInModificationTime = 1.0;
        region.durationInModificationTime = 2.0;
        region.startInPlaybackTime = 10.0;
        region.durationInPlaybackTime = 4.5;
        region.musicalContextRef = mc;
        region.regionSequenceRef = rs;
        region.name = name.as_ptr();
        let pr =
            read_field!(dc, createPlaybackRegion).unwrap()(cref, am, 0x5001 as *mut _, &region);
        assert_eq!(pr as usize, 0x5_0001);
        read_field!(dc, updatePlaybackRegionProperties).unwrap()(cref, pr, &region);

        read_field!(dc, destroyPlaybackRegion).unwrap()(cref, pr);
        read_field!(dc, destroyAudioModification).unwrap()(cref, clone);
        read_field!(dc, destroyAudioSource).unwrap()(cref, a_s);
        read_field!(dc, destroyRegionSequence).unwrap()(cref, rs);
        read_field!(dc, destroyMusicalContext).unwrap()(cref, mc);
        read_field!(dc, endEditing).unwrap()(cref);
        read_field!(dc, notifyModelUpdates).unwrap()(cref);
        read_field!(dc, destroyDocumentController).unwrap()(cref);

        let mut head = 9.0;
        let mut tail = 9.0;
        read_field!(dc, getPlaybackRegionHeadAndTailTime).unwrap()(cref, pr, &mut head, &mut tail);
        assert_eq!((head, tail), (0.0, 0.0));
        // It logs nothing (a render thread may call it): it only counts.
        assert_eq!(ara_test_head_tail_calls(), 1);
        assert_eq!(
            read_field!(dc, isAudioSourceContentAvailable).unwrap()(cref, a_s, 10),
            0
        );

        assert_eq!(ara_test_host_ref(c"musical_context".as_ptr(), 1), 0x1001);
        assert_eq!(ara_test_host_ref(c"region_sequence".as_ptr(), 1), 0x2001);
        assert_eq!(ara_test_host_ref(c"audio_source".as_ptr(), 1), 0x3001);
        assert_eq!(ara_test_host_ref(c"audio_modification".as_ptr(), 1), 0x4001);
        assert_eq!(ara_test_host_ref(c"audio_modification".as_ptr(), 2), 0x4002);
        assert_eq!(ara_test_host_ref(c"playback_region".as_ptr(), 1), 0x5001);
        assert_eq!(ara_test_host_ref(c"playback_region".as_ptr(), 2), 0);
        assert_eq!(
            ara_test_controller_host_ref(c"model_update".as_ptr()),
            MODEL_REF
        );
        assert_eq!(ara_test_controller_host_ref(c"audio".as_ptr()), 0xa0d10);
        assert_eq!(ara_test_controller_host_ref(c"content".as_ptr()), 0);
    }
    let ms = implemented_size::<ARAMusicalContextProperties>("color");
    let rss = implemented_size::<ARARegionSequenceProperties>("color");
    let ass = implemented_size::<ARAAudioSourceProperties>("channelArrangement");
    let ams = implemented_size::<ARAAudioModificationProperties>("persistentID");
    let prs = implemented_size::<ARAPlaybackRegionProperties>("color");
    let expected = vec![
        "beginEditing".to_owned(),
        format!(
            "createMusicalContext ref=0x1001 name=Ctx order=7 color=0.25,0.5,1 struct_size={ms}"
        ),
        format!(
            "updateMusicalContextProperties ref=0x10001 name=Ctx order=7 color=0.25,0.5,1 struct_size={ms}"
        ),
        "updateMusicalContextContent ref=0x10001 range=1.5,2.25 flags=3".to_owned(),
        "updateMusicalContextContent ref=0x10001 range=NULL flags=0".to_owned(),
        format!(
            "createRegionSequence ref=0x2001 context=0x10001 name=Ctx order=2 color=none struct_size={rss}"
        ),
        format!(
            "updateRegionSequenceProperties ref=0x20001 context=0x10001 name=Ctx order=2 color=none struct_size={rss}"
        ),
        format!(
            "createAudioSource ref=0x3001 name=Ctx persistentID=src-id sampleCount=48000 sampleRate=44100 channels=2 merits64=1 arrangementType=0 arrangementNull=1 struct_size={ass}"
        ),
        format!(
            "updateAudioSourceProperties ref=0x30001 name=Ctx persistentID=src-id sampleCount=48000 sampleRate=44100 channels=2 merits64=1 arrangementType=0 arrangementNull=1 struct_size={ass}"
        ),
        "updateAudioSourceContent ref=0x30001 range=1.5,2.25 flags=5".to_owned(),
        "enableAudioSourceSamplesAccess ref=0x30001 enable=1".to_owned(),
        "deactivateAudioSourceForUndoHistory ref=0x30001 deactivate=0".to_owned(),
        format!(
            "createAudioModification ref=0x4001 source=0x30001 name=Ctx persistentID=src-id struct_size={ams}"
        ),
        "cloneAudioModification ref=0x4002 from=0x40001 name=Ctx persistentID=src-id".to_owned(),
        "updateAudioModificationProperties ref=0x40002 name=Ctx persistentID=src-id".to_owned(),
        "deactivateAudioModificationForUndoHistory ref=0x40001 deactivate=1".to_owned(),
        format!(
            "createPlaybackRegion ref=0x5001 modification=0x40001 sequence=0x20001 musicalContext=0x10001 flags=3 mod=1,2 play=10,4.5 name=Ctx color=none struct_size={prs}"
        ),
        format!(
            "updatePlaybackRegionProperties ref=0x50001 modification=n/a sequence=0x20001 musicalContext=0x10001 flags=3 mod=1,2 play=10,4.5 name=Ctx color=none struct_size={prs}"
        ),
        "destroyPlaybackRegion ref=0x50001".to_owned(),
        "destroyAudioModification ref=0x40002".to_owned(),
        "destroyAudioSource ref=0x30001".to_owned(),
        "destroyRegionSequence ref=0x20001".to_owned(),
        "destroyMusicalContext ref=0x10001".to_owned(),
        "endEditing".to_owned(),
        "notifyModelUpdates".to_owned(),
        "destroyDocumentController".to_owned(),
        "isAudioSourceContentAvailable ref=0x30001 type=10".to_owned(),
    ];
    assert_eq!(log(), expected);
}

#[test]
fn a_properties_struct_is_read_only_as_far_as_its_struct_size() {
    let _guard = plug_in();
    let model = model_update_table();
    let host = host_instance(&model);
    let name = c("Cut");
    let color = ARAColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
    };
    // SAFETY: the guard serialises calls; the plug-in never reads past the structSize given, and the
    // fields beyond it are left holding values that would show if they were read.
    unsafe {
        let (dc, cref) = create_controller(&host);
        ara_test_log_clear();
        let mut context = ARAMusicalContextProperties::default();
        context.name = name.as_ptr();
        context.orderIndex = 9;
        context.color = &color;

        context.structSize = implemented_size::<ARAMusicalContextProperties>("orderIndex");
        read_field!(dc, createMusicalContext).unwrap()(cref, 0x1 as *mut _, &context);
        // The order field is cut in half: it is not there.
        context.structSize =
            tutti_ara_sys::field::<ARAMusicalContextProperties>("orderIndex").offset + 2;
        read_field!(dc, createMusicalContext).unwrap()(cref, 0x2 as *mut _, &context);
        context.structSize = implemented_size::<ARAMusicalContextProperties>("structSize");
        read_field!(dc, createMusicalContext).unwrap()(cref, 0x3 as *mut _, &context);
    }
    assert_eq!(
        log(),
        vec![
            format!(
                "createMusicalContext ref=0x1 name=Cut order=9 color=n/a struct_size={}",
                implemented_size::<ARAMusicalContextProperties>("orderIndex")
            ),
            format!(
                "createMusicalContext ref=0x2 name=Cut order=n/a color=n/a struct_size={}",
                tutti_ara_sys::field::<ARAMusicalContextProperties>("orderIndex").offset + 2
            ),
            format!(
                "createMusicalContext ref=0x3 name=n/a order=n/a color=n/a struct_size={}",
                implemented_size::<ARAMusicalContextProperties>("structSize")
            ),
        ]
    );
}

static ARCHIVE: Mutex<Vec<u8>> = Mutex::new(Vec::new());
const ARCHIVING_REF: usize = 0xa4c;

unsafe extern "C" fn host_archive_size(
    _: *mut tutti_ara_sys::ARAArchivingControllerHostRefMarkupType,
    _: *mut tutti_ara_sys::ARAArchiveReaderHostRefMarkupType,
) -> usize {
    ARCHIVE.lock().unwrap().len()
}
unsafe extern "C" fn host_archive_read(
    _: *mut tutti_ara_sys::ARAArchivingControllerHostRefMarkupType,
    _: *mut tutti_ara_sys::ARAArchiveReaderHostRefMarkupType,
    position: usize,
    length: usize,
    buffer: *mut u8,
) -> i32 {
    let archive = ARCHIVE.lock().unwrap();
    // SAFETY: the plug-in passes room for `length` bytes.
    unsafe { buffer.copy_from_nonoverlapping(archive[position..].as_ptr(), length) };
    1
}
unsafe extern "C" fn host_archive_id(
    _: *mut tutti_ara_sys::ARAArchivingControllerHostRefMarkupType,
    _: *mut tutti_ara_sys::ARAArchiveReaderHostRefMarkupType,
) -> *const c_char {
    c"archive-id".as_ptr()
}

fn archive_bytes(script: &str) -> Vec<u8> {
    let mut bytes = format!("TARA1 {}\n", script.len()).into_bytes();
    bytes.resize(32, 0);
    bytes.extend_from_slice(script.as_bytes());
    bytes
}

#[test]
fn a_restored_archive_queues_notifications_that_fire_inside_notify_model_updates() {
    let _guard = plug_in();
    let model = model_update_table();
    let mut archiving = tutti_ara_sys::ARAArchivingControllerInterface::default();
    archiving.structSize =
        implemented_size::<tutti_ara_sys::ARAArchivingControllerInterface>("getDocumentArchiveID");
    archiving.getArchiveSize = Some(host_archive_size);
    archiving.readBytesFromArchive = Some(host_archive_read);
    archiving.getDocumentArchiveID = Some(host_archive_id);
    let mut host = host_instance(&model);
    host.archivingControllerHostRef = ARCHIVING_REF as *mut _;
    host.archivingControllerInterface = &archiving;
    *ARCHIVE.lock().unwrap() = archive_bytes(
        "notify source 1 1 1.5 2 4\nnotify analysis 1 1 0.5\nnotify document_data\nnotify source 2 0 0 0 0\n",
    );
    // SAFETY: the guard serialises calls; the host table and refs outlive them.
    unsafe {
        let (dc, cref) = create_controller(&host);
        let mut properties = ARAAudioSourceProperties::default();
        properties.structSize = implemented_size::<ARAAudioSourceProperties>("persistentID");
        for host_ref in [0x3001, 0x3002] {
            read_field!(dc, createAudioSource).unwrap()(cref, host_ref as *mut _, &properties);
        }
        ara_test_log_clear();
        assert_eq!(
            read_field!(dc, restoreObjectsFromArchive).unwrap()(
                cref,
                0x44 as *mut _,
                std::ptr::null()
            ),
            1
        );
        assert!(
            notes().is_empty(),
            "restoring only queues: nothing fires before the host calls notifyModelUpdates"
        );
        read_field!(dc, notifyModelUpdates).unwrap()(cref);
        assert_eq!(
            notes(),
            vec![
                format!("source cref={MODEL_REF:#x} ref=0x3001 range=1.5,2 flags=4"),
                format!("analysis cref={MODEL_REF:#x} source=0x3001 state=1 value=0.5"),
                format!("document cref={MODEL_REF:#x}"),
                format!("source cref={MODEL_REF:#x} ref=0x3002 range=NULL flags=0"),
            ]
        );
        // The queue is drained: a second call fires nothing.
        read_field!(dc, notifyModelUpdates).unwrap()(cref);
        assert_eq!(notes().len(), 4);
        // A direct call with a forged controller ref passes that ref through verbatim.
        ara_test_notify_document_data(0xbad);
        assert_eq!(notes().last().unwrap(), "document cref=0xbad");
    }
    assert_eq!(
        log(),
        vec![
            "restoreObjectsFromArchive filter=none archive_id=archive-id size=127".to_owned(),
            "notifyModelUpdates".to_owned(),
            "notifyModelUpdates".to_owned(),
        ]
    );
}

#[test]
fn a_truncated_or_unreadable_archive_makes_restore_answer_false() {
    let _guard = plug_in();
    let model = model_update_table();
    let mut archiving = tutti_ara_sys::ARAArchivingControllerInterface::default();
    archiving.structSize =
        implemented_size::<tutti_ara_sys::ARAArchivingControllerInterface>("getDocumentArchiveID");
    archiving.getArchiveSize = Some(host_archive_size);
    archiving.readBytesFromArchive = Some(host_archive_read);
    archiving.getDocumentArchiveID = Some(host_archive_id);
    let mut host = host_instance(&model);
    host.archivingControllerHostRef = ARCHIVING_REF as *mut _;
    host.archivingControllerInterface = &archiving;
    // SAFETY: as above.
    unsafe {
        let (dc, cref) = create_controller(&host);
        let restore = read_field!(dc, restoreObjectsFromArchive).unwrap();
        let mut bytes = archive_bytes("hold_readers 1\n");
        bytes.truncate(40);
        *ARCHIVE.lock().unwrap() = bytes;
        assert_eq!(
            restore(cref, 0x44 as *mut _, std::ptr::null()),
            0,
            "the body is shorter than the header says"
        );
        *ARCHIVE.lock().unwrap() = b"not an archive".to_vec();
        assert_eq!(
            restore(cref, 0x44 as *mut _, std::ptr::null()),
            0,
            "no header"
        );
        *ARCHIVE.lock().unwrap() = Vec::new();
        assert_eq!(
            restore(cref, 0x44 as *mut _, std::ptr::null()),
            0,
            "an empty archive"
        );
    }
    let lines = log();
    assert!(
        lines.iter().any(|line| line.contains("decode=failed")),
        "{lines:?}"
    );
}

#[test]
fn configuration_changes_what_the_controller_does() {
    let _guard = plug_in();
    let model = model_update_table();
    let host = host_instance(&model);
    // SAFETY: the guard serialises calls; every pointer handed over outlives the calls.
    unsafe {
        ara_test_set_missing(c"createAudioSource".as_ptr());
        ara_test_set_missing(c"endEditing".as_ptr());
        ara_test_set_create_result(c"musical_context".as_ptr(), 1);
        ara_test_set_create_result(c"region_sequence".as_ptr(), 2);
        ara_test_set_dc_struct_size(100);
        let (dc, cref) = create_controller(&host);
        assert!(read_field!(dc, createAudioSource).is_none());
        assert!(read_field!(dc, endEditing).is_none());
        assert!(read_field!(dc, beginEditing).is_some());
        assert_eq!({ dc.structSize }, 100);

        let mut context = ARAMusicalContextProperties::default();
        context.structSize = 8;
        let mc = read_field!(dc, createMusicalContext).unwrap()(cref, 0x1 as *mut _, &context);
        assert!(mc.is_null());
        let mut sequence = ARARegionSequenceProperties::default();
        sequence.structSize = implemented_size::<ARARegionSequenceProperties>("musicalContextRef");
        let rs = read_field!(dc, createRegionSequence).unwrap()(cref, 0x2 as *mut _, &sequence);
        assert_eq!(rs as usize, usize::MAX);
        // The serial counts every create, so the host ref of the refused one is still recorded.
        assert_eq!(ara_test_host_ref(c"musical_context".as_ptr(), 1), 0x1);

        ara_test_set_create_result(c"controller".as_ptr(), 1);
        let name = c("x");
        let mut properties = ARADocumentProperties::default();
        properties.structSize = 16;
        properties.name = name.as_ptr();
        let factory = ara_test_factory();
        let none = read_field!(*factory, createDocumentControllerWithDocument).unwrap()(
            &host,
            &properties,
        );
        assert!(none.is_null());
    }
}

#[test]
fn the_host_tables_are_inspectable_up_to_their_struct_size() {
    let _guard = plug_in();
    let model = model_update_table();
    let mut host = host_instance(&model);
    host.structSize =
        implemented_size::<ARADocumentControllerHostInstance>("modelUpdateControllerInterface");
    // SAFETY: the guard serialises calls; the host struct is read by the plug-in only up to its size.
    unsafe {
        assert_eq!(
            ara_test_host_implements(c"instance".as_ptr(), c"structSize".as_ptr()),
            0
        );
        let _ = create_controller(&host);
        let instance = c"instance".as_ptr();
        assert_eq!(ara_test_host_struct_size(instance), { host.structSize });
        assert_eq!(ara_test_host_struct_size(c"model_update".as_ptr()), {
            model.structSize
        });
        assert_eq!(ara_test_host_struct_size(c"audio".as_ptr()), 0);
        assert_eq!(
            ara_test_host_implements(instance, c"modelUpdateControllerInterface".as_ptr()),
            1
        );
        assert_eq!(
            ara_test_host_implements(instance, c"playbackControllerHostRef".as_ptr()),
            0
        );
        assert_eq!(
            ara_test_host_implements(
                c"model_update".as_ptr(),
                c"notifyDocumentDataChanged".as_ptr()
            ),
            1
        );
        assert_eq!(
            ara_test_host_implements(c"audio".as_ptr(), c"readAudioSamples".as_ptr()),
            0
        );
        assert_eq!(
            ara_test_host_implements(c"playback".as_ptr(), c"nope".as_ptr()),
            -1
        );
        assert_eq!(
            ara_test_host_implements(c"nowhere".as_ptr(), c"structSize".as_ptr()),
            -1
        );
        assert_eq!(ara_test_content_present(), 0);
        assert_eq!(ara_test_playback_present(), 0);
    }
}

static READS: Mutex<Vec<String>> = Mutex::new(Vec::new());
unsafe extern "C" fn host_create_reader(
    cref: *mut tutti_ara_sys::ARAAudioAccessControllerHostRefMarkupType,
    source: *mut tutti_ara_sys::ARAAudioSourceHostRefMarkupType,
    use64: i32,
) -> *mut tutti_ara_sys::ARAAudioReaderHostRefMarkupType {
    READS.lock().unwrap().push(format!(
        "create cref={:#x} source={:#x} use64={use64}",
        cref as usize, source as usize
    ));
    0x7e4 as *mut _
}
unsafe extern "C" fn host_read(
    cref: *mut tutti_ara_sys::ARAAudioAccessControllerHostRefMarkupType,
    reader: *mut tutti_ara_sys::ARAAudioReaderHostRefMarkupType,
    position: i64,
    count: i64,
    buffers: *const *mut c_void,
) -> i32 {
    READS.lock().unwrap().push(format!(
        "read cref={:#x} reader={:#x} position={position} count={count}",
        cref as usize, reader as usize
    ));
    for channel in 0..2 {
        // SAFETY: the plug-in passes `channels` valid pointers, each to `count` f32s.
        let channel_buffer = unsafe {
            std::slice::from_raw_parts_mut((*buffers.add(channel)).cast::<f32>(), count as usize)
        };
        channel_buffer.fill(channel as f32 + 1.0);
    }
    1
}

#[test]
fn calls_into_the_host_reach_its_table_with_the_given_or_the_real_ref() {
    let _guard = plug_in();
    READS.lock().unwrap().clear();
    let model = model_update_table();
    let mut audio = ARAAudioAccessControllerInterface::default();
    audio.structSize = implemented_size::<ARAAudioAccessControllerInterface>("readAudioSamples");
    audio.createAudioReaderForSource = Some(host_create_reader);
    audio.readAudioSamples = Some(host_read);
    let mut host = host_instance(&model);
    host.audioAccessControllerInterface = &audio;
    // SAFETY: the guard serialises calls; `out` holds 2 channels of 3 f32s and the tables outlive them.
    unsafe {
        let _ = create_controller(&host);
        assert_eq!(ara_test_audio_create_reader(0, 0x51, 1), 0x7e4);
        let mut out = [-7.0_f32; 6];
        assert_eq!(
            ara_test_audio_read(
                0x99,
                0x7e4,
                1_234_567_890_123,
                3,
                2,
                0,
                out.as_mut_ptr().cast()
            ),
            1
        );
        assert_eq!(out, [1.0, 1.0, 1.0, 2.0, 2.0, 2.0]);
        // The destroy slot is beyond the table's structSize: nothing to call, nothing happens.
        ara_test_audio_destroy_reader(0, 0x7e4);
        // The archiving table is absent: a harmless answer.
        assert_eq!(ara_test_archive_size(0, 1), 0);
        assert_eq!(ara_test_archive_read(0, 1, 0, 1, std::ptr::null_mut()), -99);
        assert!(ara_test_archive_document_id(0, 1).is_null());
    }
    assert_eq!(
        *READS.lock().unwrap(),
        vec![
            "create cref=0xa0d10 source=0x51 use64=1".to_owned(),
            "read cref=0x99 reader=0x7e4 position=1234567890123 count=3".to_owned(),
        ]
    );
}

/// What `ara_test_bind` made: the interfaces the header's rule gives for the roles, the refs of the
/// instance, and the lines its interface calls log.
#[test]
fn a_bind_gives_the_interfaces_the_roles_allow_and_its_calls_log() {
    use tutti_ara_sys::{
        ARAPlugInExtensionInstance, kARAEditorRendererRole, kARAEditorViewRole,
        kARAPlaybackRendererRole,
    };
    let _guard = plug_in();
    let controller = 0xD0C as tutti_ara_sys::ARADocumentControllerRef;
    let all = kARAPlaybackRendererRole | kARAEditorRendererRole | kARAEditorViewRole;
    // SAFETY: the plug-in returns a pointer into its own static table, valid until the next reset.
    let bind = |known, assigned| unsafe {
        let p = ara_test_bind(controller, known, assigned);
        (!p.is_null()).then(|| *(p as *const ARAPlugInExtensionInstance))
    };
    // Known and assigned: the interface exists. Known and unassigned: it does not. Unknown: it does, as the
    // header's rule leaves a role the host never named enabled.
    let one = bind(all, kARAPlaybackRendererRole).unwrap();
    assert!(!{ one.playbackRendererInterface }.is_null());
    assert!({ one.editorRendererInterface }.is_null());
    assert!({ one.editorViewInterface }.is_null());
    let two = bind(kARAEditorViewRole, kARAEditorViewRole).unwrap();
    assert!(!{ two.playbackRendererInterface }.is_null());
    assert!(!{ two.editorViewInterface }.is_null());
    assert_eq!({ one.playbackRendererRef } as usize, 0xA0011);
    assert_eq!({ two.editorViewRef } as usize, 0xA0023);
    // SAFETY: the doors take the refs the plug-in made.
    unsafe {
        let pb = *one.playbackRendererInterface;
        (read_field!(pb, addPlaybackRegion).unwrap())(
            one.playbackRendererRef,
            0x5_0001 as tutti_ara_sys::ARAPlaybackRegionRef,
        );
        assert_eq!(ara_test_instance_count(), 2);
        ara_test_set_bind_mode(1);
        assert!(bind(all, all).is_none());
        ara_test_set_bind_mode(4);
        assert_eq!({ bind(all, all).unwrap().structSize }, 8);
    }
    assert_eq!(
        log(),
        [
            "bind controller=0xd0c known=7 assigned=1",
            "bind controller=0xd0c known=4 assigned=4",
            "playbackRenderer.addPlaybackRegion instance=1 region=0x50001",
            "bind controller=0xd0c known=7 assigned=7",
            "bind controller=0xd0c known=7 assigned=7",
        ]
    );
}
