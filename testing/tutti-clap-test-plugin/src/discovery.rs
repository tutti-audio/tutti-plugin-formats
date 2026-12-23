//! The plugin's preset discovery factory: four providers, and the metadata of a few preset files.
//!
//! - provider 0, `tutti.test.presets`, declares valid filetypes, a location of each kind and a soundpack in
//!   `init`, and answers metadata by the location it is asked about (see `get_metadata`);
//! - provider 1, `tutti.test.invalid`, declares what the host cannot represent next to what it can, and records
//!   each answer as a [`kind::DISCOVERY_DECLARE`] record;
//! - provider 2, `tutti.test.refuses`, returns false from `init`;
//! - descriptors 3 to 5 have no provider: a name that is not UTF-8, no id, no name; the count is 7 and
//!   descriptor 6 is null.
//!
//! [`tutti_test_set_discovery`] chooses which factory ids `get_factory` answers and which rules the provider breaks.

use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

use clap_sys::factory::preset_discovery::{
    CLAP_PRESET_DISCOVERY_IS_DEMO_CONTENT, CLAP_PRESET_DISCOVERY_IS_FACTORY_CONTENT,
    CLAP_PRESET_DISCOVERY_IS_FAVORITE, CLAP_PRESET_DISCOVERY_IS_USER_CONTENT,
    CLAP_PRESET_DISCOVERY_LOCATION_FILE, CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN,
    clap_preset_discovery_factory, clap_preset_discovery_filetype, clap_preset_discovery_indexer,
    clap_preset_discovery_location, clap_preset_discovery_metadata_receiver,
    clap_preset_discovery_provider, clap_preset_discovery_provider_descriptor,
    clap_preset_discovery_soundpack,
};
use clap_sys::universal_plugin_id::clap_universal_plugin_id;
use clap_sys::version::CLAP_VERSION;

use super::{INSTRUMENT_ID, kind, pack, rec, record};

/// The id [`tutti_test_set_discovery`]'s `ids` bit 0 offers.
pub const FACTORY_STABLE: u32 = 1;
/// The `_COMPAT` id, `ids` bit 1.
pub const FACTORY_COMPAT: u32 = 2;

/// Bits of [`tutti_test_set_discovery`]'s `faults`.
pub mod fault {
    /// A provider that is told to stop (`begin_preset` answered false) goes on calling the receiver.
    pub const IGNORE_STOP: u32 = 1;
    /// `get_metadata` of `.tbank` sends a creator that is not UTF-8.
    pub const BAD_UTF8_CREATOR: u32 = 2;
    /// A provider has no `init`.
    pub const MISSING_INIT: u32 = 4;
    /// A provider has no `destroy` (and is leaked).
    pub const MISSING_DESTROY: u32 = 8;
    /// A provider has no `get_metadata`.
    pub const MISSING_METADATA: u32 = 16;
    /// A provider has no `get_extension`.
    pub const MISSING_EXTENSION: u32 = 32;
    /// `create` declares a filetype through the indexer (the header forbids it).
    pub const DECLARE_IN_CREATE: u32 = 64;
}

/// The providers' ids.
pub const PROVIDER: &CStr = c"tutti.test.presets";
pub const PROVIDER_INVALID: &CStr = c"tutti.test.invalid";
pub const PROVIDER_REFUSES: &CStr = c"tutti.test.refuses";
/// The extension id the providers answer.
pub const PROVIDER_EXTENSION: &CStr = c"tutti.test.provider-extension";

static IDS: AtomicU32 = AtomicU32::new(FACTORY_STABLE);
static FAULTS: AtomicU32 = AtomicU32::new(0);

/// Chooses which preset discovery factory ids `get_factory` answers (`FACTORY_*` bits) and which rules the
/// provider breaks (`fault` bits).
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_discovery(ids: u32, faults: u32) {
    IDS.store(ids, Ordering::SeqCst);
    FAULTS.store(faults, Ordering::SeqCst);
}

fn faulty(bit: u32) -> bool {
    FAULTS.load(Ordering::SeqCst) & bit != 0
}

/// Whether the plugin answers a preset discovery factory id (`FACTORY_*`).
pub(crate) fn answers(which: u32) -> bool {
    IDS.load(Ordering::SeqCst) & which != 0
}

/// Bytes that are not UTF-8, NUL-terminated.
static BAD_TEXT: [u8; 3] = [0xff, 0xfe, 0];

fn bad_text() -> *const c_char {
    BAD_TEXT.as_ptr().cast()
}

static BAD_NAME_DESCRIPTOR: [u8; 3] = [0xfe, 0xff, 0];

/// How many descriptors the factory counts: the six it holds and one more, whose index answers null.
pub const DESCRIPTOR_COUNT: usize = 7;

static DESCRIPTORS: [clap_preset_discovery_provider_descriptor; 6] = [
    clap_preset_discovery_provider_descriptor {
        clap_version: CLAP_VERSION,
        id: PROVIDER.as_ptr(),
        name: c"Test presets".as_ptr(),
        vendor: c"tutti".as_ptr(),
    },
    clap_preset_discovery_provider_descriptor {
        clap_version: CLAP_VERSION,
        id: PROVIDER_INVALID.as_ptr(),
        name: c"Invalid declarations".as_ptr(),
        vendor: ptr::null(),
    },
    clap_preset_discovery_provider_descriptor {
        clap_version: CLAP_VERSION,
        id: PROVIDER_REFUSES.as_ptr(),
        name: c"Refuses init".as_ptr(),
        vendor: ptr::null(),
    },
    clap_preset_discovery_provider_descriptor {
        clap_version: CLAP_VERSION,
        id: c"tutti.test.bad-name".as_ptr(),
        name: BAD_NAME_DESCRIPTOR.as_ptr().cast(),
        vendor: ptr::null(),
    },
    clap_preset_discovery_provider_descriptor {
        clap_version: CLAP_VERSION,
        id: ptr::null(),
        name: c"Null id".as_ptr(),
        vendor: ptr::null(),
    },
    clap_preset_discovery_provider_descriptor {
        clap_version: CLAP_VERSION,
        id: c"tutti.test.null-name".as_ptr(),
        name: ptr::null(),
        vendor: ptr::null(),
    },
];

pub(crate) static FACTORY: clap_preset_discovery_factory = clap_preset_discovery_factory {
    count: Some(factory_count),
    get_descriptor: Some(factory_descriptor),
    create: Some(factory_create),
};

unsafe extern "C" fn factory_count(_: *const clap_preset_discovery_factory) -> u32 {
    // One more than there are descriptors: the last index answers null.
    crate::counted(DESCRIPTOR_COUNT as u32)
}

unsafe extern "C" fn factory_descriptor(
    _: *const clap_preset_discovery_factory,
    index: u32,
) -> *const clap_preset_discovery_provider_descriptor {
    DESCRIPTORS
        .get(index as usize)
        .map_or(ptr::null(), |d| d as *const _)
}

#[repr(C)]
struct Provider {
    clap: clap_preset_discovery_provider,
    indexer: *const clap_preset_discovery_indexer,
    index: u32,
    /// Set while `init` runs.
    initializing: bool,
}

unsafe extern "C" fn factory_create(
    _: *const clap_preset_discovery_factory,
    indexer: *const clap_preset_discovery_indexer,
    id: *const c_char,
) -> *const clap_preset_discovery_provider {
    let id = unsafe { CStr::from_ptr(id) };
    let Some(index) = DESCRIPTORS
        .iter()
        .take(3)
        .position(|d| unsafe { CStr::from_ptr(d.id) } == id)
    else {
        let mut r = rec(kind::DISCOVERY_CREATE, 0);
        r.i[0] = -1;
        record(r);
        return ptr::null();
    };
    let ix = unsafe { &*indexer };
    let mut r = rec(kind::DISCOVERY_CREATE, 0);
    r.i = [
        index as i64,
        i64::from(ix.clap_version.major),
        i64::from(ix.clap_version.minor),
        i64::from(ix.clap_version.revision),
        pack(unsafe { CStr::from_ptr(ix.name) }.to_bytes()),
        i64::from(!ix.vendor.is_null()),
        i64::from(!ix.url.is_null()),
        i64::from(!ix.version.is_null()),
        0,
        0,
    ];
    record(r);
    let provider = Box::new(Provider {
        clap: clap_preset_discovery_provider {
            desc: &DESCRIPTORS[index],
            provider_data: ptr::null_mut(),
            init: (!faulty(fault::MISSING_INIT)).then_some(provider_init),
            destroy: (!faulty(fault::MISSING_DESTROY)).then_some(provider_destroy),
            get_metadata: (!faulty(fault::MISSING_METADATA)).then_some(provider_get_metadata),
            get_extension: (!faulty(fault::MISSING_EXTENSION)).then_some(provider_get_extension),
        },
        indexer,
        index: index as u32,
        initializing: false,
    });
    if faulty(fault::DECLARE_IN_CREATE) {
        // SAFETY: the indexer is the host's, valid for the call.
        unsafe {
            filetype(
                &provider,
                c"In create".as_ptr(),
                ptr::null(),
                ptr::null(),
                PHASE_CREATE,
            )
        };
    }
    Box::into_raw(provider).cast_const().cast()
}

unsafe fn provider<'a>(p: *const clap_preset_discovery_provider) -> &'a mut Provider {
    unsafe { &mut *p.cast::<Provider>().cast_mut() }
}

/// A flag bit CLAP does not define.
pub const UNKNOWN_FLAG: u32 = 1 << 9;

const FACTORY_FLAGS: u32 = CLAP_PRESET_DISCOVERY_IS_FACTORY_CONTENT;
const USER_FAVORITE: u32 =
    CLAP_PRESET_DISCOVERY_IS_USER_CONTENT | CLAP_PRESET_DISCOVERY_IS_FAVORITE;
const FACTORY_DEMO: u32 =
    CLAP_PRESET_DISCOVERY_IS_FACTORY_CONTENT | CLAP_PRESET_DISCOVERY_IS_DEMO_CONTENT;

const PHASE_INIT: i64 = 0;
const PHASE_LATE: i64 = 1;
const PHASE_CREATE: i64 = 2;

/// Records the answer of one `declare_*` call, made in `phase`.
fn declared(me: &Provider, what: i64, answer: bool, phase: i64) {
    let mut r = rec(kind::DISCOVERY_DECLARE, 0);
    r.i[0] = i64::from(me.index);
    r.i[1] = what;
    r.i[2] = i64::from(answer);
    r.i[3] = phase;
    record(r);
}

unsafe fn filetype(
    me: &Provider,
    name: *const c_char,
    description: *const c_char,
    extension: *const c_char,
    phase: i64,
) {
    let ft = clap_preset_discovery_filetype {
        name,
        description,
        file_extension: extension,
    };
    let ix = unsafe { &*me.indexer };
    let answer = unsafe { (ix.declare_filetype.unwrap())(me.indexer, &ft) };
    declared(me, 0, answer, phase);
}

unsafe fn location(
    me: &Provider,
    flags: u32,
    name: *const c_char,
    kind: u32,
    location: *const c_char,
) {
    let loc = clap_preset_discovery_location {
        flags,
        name,
        kind,
        location,
    };
    let ix = unsafe { &*me.indexer };
    let answer = unsafe { (ix.declare_location.unwrap())(me.indexer, &loc) };
    declared(me, 1, answer, PHASE_INIT);
}

unsafe fn soundpack(me: &Provider, pack: &clap_preset_discovery_soundpack) {
    let ix = unsafe { &*me.indexer };
    let answer = unsafe { (ix.declare_soundpack.unwrap())(me.indexer, pack) };
    declared(me, 2, answer, PHASE_INIT);
}

unsafe extern "C" fn provider_init(p: *const clap_preset_discovery_provider) -> bool {
    let me = unsafe { provider(p) };
    me.initializing = true;
    let ix = unsafe { &*me.indexer };
    let ext = unsafe { (ix.get_extension.unwrap())(me.indexer, PROVIDER_EXTENSION.as_ptr()) };
    let mut r = rec(kind::DISCOVERY_INIT, 0);
    r.i[0] = i64::from(me.index);
    r.i[1] = i64::from(ext.is_null());
    r.i[2] = i64::from(ix.clap_version.major);
    record(r);
    unsafe {
        match me.index {
            0 => {
                filetype(
                    me,
                    c"Test preset".as_ptr(),
                    c"A test preset file".as_ptr(),
                    c"tpreset".as_ptr(),
                    PHASE_INIT,
                );
                filetype(
                    me,
                    c"Any file".as_ptr(),
                    ptr::null(),
                    ptr::null(),
                    PHASE_INIT,
                );
                filetype(
                    me,
                    c"Bank".as_ptr(),
                    ptr::null(),
                    c"tbank".as_ptr(),
                    PHASE_INIT,
                );
                location(
                    me,
                    FACTORY_FLAGS,
                    c"Factory".as_ptr(),
                    CLAP_PRESET_DISCOVERY_LOCATION_FILE,
                    c"/presets/factory".as_ptr(),
                );
                location(
                    me,
                    USER_FAVORITE,
                    c"User".as_ptr(),
                    CLAP_PRESET_DISCOVERY_LOCATION_FILE,
                    c"/presets/user.tbank".as_ptr(),
                );
                location(
                    me,
                    FACTORY_DEMO,
                    c"Built in".as_ptr(),
                    CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN,
                    ptr::null(),
                );
                soundpack(
                    me,
                    &clap_preset_discovery_soundpack {
                        flags: FACTORY_FLAGS,
                        id: c"tutti.pack.one".as_ptr(),
                        name: c"Pack One".as_ptr(),
                        description: c"First".as_ptr(),
                        homepage_url: c"https://example.com/pack".as_ptr(),
                        vendor: c"tutti".as_ptr(),
                        image_path: c"/img/pack.png".as_ptr(),
                        release_timestamp: 1_700_000_000,
                    },
                );
            }
            1 => {
                filetype(me, bad_text(), ptr::null(), ptr::null(), PHASE_INIT);
                filetype(
                    me,
                    c"Valid".as_ptr(),
                    ptr::null(),
                    c"ok".as_ptr(),
                    PHASE_INIT,
                );
                filetype(me, ptr::null(), ptr::null(), ptr::null(), PHASE_INIT);
                location(
                    me,
                    0,
                    c"No path".as_ptr(),
                    CLAP_PRESET_DISCOVERY_LOCATION_FILE,
                    ptr::null(),
                );
                location(
                    me,
                    0,
                    c"Plugin with path".as_ptr(),
                    CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN,
                    c"/not/null".as_ptr(),
                );
                location(
                    me,
                    CLAP_PRESET_DISCOVERY_IS_USER_CONTENT | UNKNOWN_FLAG,
                    c"Valid".as_ptr(),
                    CLAP_PRESET_DISCOVERY_LOCATION_FILE,
                    c"/valid".as_ptr(),
                );
                location(
                    me,
                    0,
                    bad_text(),
                    CLAP_PRESET_DISCOVERY_LOCATION_FILE,
                    c"/x".as_ptr(),
                );
                location(me, 0, c"Unknown kind".as_ptr(), 7, c"/x".as_ptr());
                soundpack(
                    me,
                    &clap_preset_discovery_soundpack {
                        flags: 0,
                        id: bad_text(),
                        name: c"Bad id".as_ptr(),
                        description: ptr::null(),
                        homepage_url: ptr::null(),
                        vendor: ptr::null(),
                        image_path: ptr::null(),
                        release_timestamp: 0,
                    },
                );
                soundpack(
                    me,
                    &clap_preset_discovery_soundpack {
                        flags: 0,
                        id: c"p".as_ptr(),
                        name: c"P".as_ptr(),
                        description: ptr::null(),
                        homepage_url: ptr::null(),
                        vendor: ptr::null(),
                        image_path: ptr::null(),
                        release_timestamp: 0,
                    },
                );
            }
            _ => {
                filetype(
                    me,
                    c"Declared before refusing".as_ptr(),
                    ptr::null(),
                    ptr::null(),
                    PHASE_INIT,
                );
            }
        }
    }
    me.initializing = false;
    me.index != 2
}

unsafe extern "C" fn provider_destroy(p: *const clap_preset_discovery_provider) {
    let me = unsafe { Box::from_raw(p.cast::<Provider>().cast_mut()) };
    let mut r = rec(kind::DISCOVERY_DESTROY, 0);
    r.i[0] = i64::from(me.index);
    record(r);
}

unsafe extern "C" fn provider_get_extension(
    p: *const clap_preset_discovery_provider,
    id: *const c_char,
) -> *const c_void {
    static EXTENSION: AtomicU32 = AtomicU32::new(0);
    let me = unsafe { provider(p) };
    let id = unsafe { CStr::from_ptr(id) };
    let answer: *const c_void = if id == PROVIDER_EXTENSION {
        (&raw const EXTENSION).cast()
    } else {
        ptr::null()
    };
    let mut r = rec(kind::DISCOVERY_EXTENSION, 0);
    r.i[0] = i64::from(me.index);
    r.i[1] = pack(id.to_bytes());
    r.i[2] = i64::from(!answer.is_null());
    record(r);
    answer
}

/// What the provider did with the receiver.
struct Sent<'a> {
    receiver: &'a clap_preset_discovery_metadata_receiver,
    /// Bit n: the n-th `begin_preset` answered true.
    answers: i64,
    begins: i64,
    /// A `begin_preset` answered false.
    stopped: bool,
}

impl Sent<'_> {
    /// Calls `begin_preset`; false means the provider must stop (unless it is told to ignore that).
    unsafe fn begin(&mut self, name: *const c_char, key: *const c_char) -> bool {
        let answer = unsafe { (self.receiver.begin_preset.unwrap())(self.receiver, name, key) };
        if answer {
            self.answers |= 1 << self.begins;
        } else {
            self.stopped = true;
        }
        self.begins += 1;
        answer || faulty(fault::IGNORE_STOP)
    }

    unsafe fn feature(&self, text: &CStr) {
        unsafe { (self.receiver.add_feature.unwrap())(self.receiver, text.as_ptr()) };
    }
}

unsafe extern "C" fn provider_get_metadata(
    p: *const clap_preset_discovery_provider,
    location_kind: u32,
    location: *const c_char,
    receiver: *const clap_preset_discovery_metadata_receiver,
) -> bool {
    let me = unsafe { provider(p) };
    let rx = unsafe { &*receiver };
    let mut sent = Sent {
        receiver: rx,
        answers: 0,
        begins: 0,
        stopped: false,
    };
    let path = if location.is_null() {
        None
    } else {
        Some(unsafe { CStr::from_ptr(location) }.to_bytes())
    };
    if me.index == 1 {
        // A declaration outside `init`: the host answers false.
        me.initializing = false;
        unsafe { filetype(me, c"Late".as_ptr(), ptr::null(), ptr::null(), PHASE_LATE) };
        let ix = unsafe { &*me.indexer };
        let ext = unsafe { (ix.get_extension.unwrap())(me.indexer, PROVIDER_EXTENSION.as_ptr()) };
        let mut r = rec(kind::DISCOVERY_INDEXER_EXTENSION, 0);
        r.i[0] = i64::from(ext.is_null());
        record(r);
    }
    let ok = unsafe { send_metadata(rx, &mut sent, location_kind, path) };
    let mut r = rec(kind::DISCOVERY_METADATA, 0);
    r.i[0] = i64::from(me.index);
    r.i[1] = i64::from(location_kind);
    r.i[2] = i64::from(!location.is_null());
    r.i[3] = path.map_or(0, pack);
    r.i[4] = sent.answers;
    r.i[5] = sent.begins;
    r.i[6] = i64::from(ok);
    record(r);
    ok
}

unsafe fn send_metadata(
    rx: &clap_preset_discovery_metadata_receiver,
    sent: &mut Sent<'_>,
    location_kind: u32,
    path: Option<&[u8]>,
) -> bool {
    unsafe {
        if location_kind == CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN {
            if !sent.begin(c"Built In".as_ptr(), ptr::null()) {
                return false;
            }
            (rx.set_flags.unwrap())(rx, FACTORY_DEMO);
            let id = clap_universal_plugin_id {
                abi: c"clap".as_ptr(),
                id: INSTRUMENT_ID.as_ptr(),
            };
            (rx.add_plugin_id.unwrap())(rx, &id);
            sent.feature(c"instrument");
            return true;
        }
        let path = path.unwrap_or_default();
        if path.ends_with(b".tbank") {
            if !sent.begin(c"Bright Pad".as_ptr(), c"pad/bright".as_ptr()) {
                return false;
            }
            let clap = clap_universal_plugin_id {
                abi: c"clap".as_ptr(),
                id: INSTRUMENT_ID.as_ptr(),
            };
            let vst3 = clap_universal_plugin_id {
                abi: c"vst3".as_ptr(),
                id: c"123e4567-e89b-12d3-a456-426614174000".as_ptr(),
            };
            (rx.add_plugin_id.unwrap())(rx, &clap);
            (rx.add_plugin_id.unwrap())(rx, &vst3);
            (rx.set_soundpack_id.unwrap())(rx, c"tutti.pack.one".as_ptr());
            (rx.set_flags.unwrap())(rx, USER_FAVORITE);
            (rx.add_creator.unwrap())(rx, c"Ada".as_ptr());
            if faulty(fault::BAD_UTF8_CREATOR) {
                (rx.add_creator.unwrap())(rx, bad_text());
            }
            (rx.add_creator.unwrap())(rx, c"Bob".as_ptr());
            (rx.set_description.unwrap())(rx, c"A bright pad".as_ptr());
            (rx.set_timestamps.unwrap())(rx, 1_600_000_000, 0);
            sent.feature(c"pad");
            sent.feature(c"bright");
            (rx.add_extra_info.unwrap())(rx, c"bank".as_ptr(), c"1".as_ptr());
            (rx.add_extra_info.unwrap())(rx, c"slot".as_ptr(), c"7".as_ptr());
            if !sent.begin(c"Dark Bass".as_ptr(), c"bass/dark".as_ptr()) {
                return false;
            }
            sent.feature(c"bass");
            true
        } else if path.ends_with(b".tpreset") {
            if !sent.begin(ptr::null(), ptr::null()) {
                return false;
            }
            sent.feature(c"lead");
            true
        } else if path.ends_with(b".missing") {
            (rx.on_error.unwrap())(rx, 2, c"no such file".as_ptr());
            false
        } else if path.ends_with(b".stop") {
            for (name, key, feature) in [
                (c"One", c"1", c"a"),
                (c"Two", c"2", c"b"),
                (c"Three", c"3", c"c"),
            ] {
                if !sent.begin(name.as_ptr(), key.as_ptr()) {
                    return false;
                }
                sent.feature(feature);
            }
            true
        } else if path.ends_with(b".early") {
            // Metadata before any `begin_preset`: a header violation the host drops.
            (rx.add_creator.unwrap())(rx, c"early".as_ptr());
            if !sent.begin(c"Late".as_ptr(), ptr::null()) {
                return false;
            }
            sent.feature(c"kept");
            true
        } else if path.ends_with(b".flags") {
            if !sent.begin(c"Flagged".as_ptr(), ptr::null()) {
                return false;
            }
            (rx.set_flags.unwrap())(rx, 0x8000_0000 | FACTORY_FLAGS);
            true
        } else if path.ends_with(b".nulls") {
            if !sent.begin(c"Nulls".as_ptr(), ptr::null()) {
                return false;
            }
            (rx.add_plugin_id.unwrap())(rx, ptr::null());
            let no_abi = clap_universal_plugin_id {
                abi: ptr::null(),
                id: c"x".as_ptr(),
            };
            (rx.add_plugin_id.unwrap())(rx, &no_abi);
            (rx.add_extra_info.unwrap())(rx, ptr::null(), c"v".as_ptr());
            (rx.add_extra_info.unwrap())(rx, c"k".as_ptr(), ptr::null());
            sent.feature(c"after nulls");
            true
        } else if path.ends_with(b".thread") {
            // The receiver is not thread-safe: a call from another thread is refused.
            let address = ptr::from_ref(rx) as usize;
            let answer = std::thread::spawn(move || {
                let rx = &*(address as *const clap_preset_discovery_metadata_receiver);
                let answer = (rx.begin_preset.unwrap())(rx, c"From a thread".as_ptr(), ptr::null());
                (rx.add_feature.unwrap())(rx, c"from a thread".as_ptr());
                answer
            })
            .join()
            .unwrap();
            let mut r = rec(kind::DISCOVERY_THREAD, 0);
            r.i[0] = i64::from(answer);
            record(r);
            if !sent.begin(c"Main".as_ptr(), ptr::null()) {
                return false;
            }
            sent.feature(c"main");
            true
        } else if path.ends_with(b".badname") {
            sent.begin(bad_text(), ptr::null())
        } else {
            false
        }
    }
}
