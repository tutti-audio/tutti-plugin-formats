//! `PresetDiscoveryFactory`, `Provider` and the metadata receiver, against the test plugin's providers.

use std::ffi::CStr;
use std::path::{Path, PathBuf};

use tutti_clap::ErrorKind;
use tutti_clap::entry::Entry;
use tutti_clap::ext::preset_load::{PresetLocation, PresetLocationOwned};
use tutti_clap::factory::preset_discovery::{
    Declarations, IndexerInfo, MetadataReceiver, PresetDiscoveryFactory, PresetFlags, Provider,
    Ready,
};
use tutti_clap::timestamp::Timestamp;
use tutti_clap::universal_plugin_id::UniversalPluginId;
use tutti_clap::version::Version;
use tutti_clap_test_plugin::discovery::{
    DESCRIPTOR_COUNT, FACTORY_COMPAT, FACTORY_STABLE, PROVIDER, PROVIDER_EXTENSION,
    PROVIDER_INVALID, PROVIDER_REFUSES, UNKNOWN_FLAG, fault,
};
use tutti_clap_test_plugin::{INSTRUMENT_ID, Record, kind};

use crate::fixture::Lib;

fn indexer() -> IndexerInfo {
    IndexerInfo::new("my host")
        .with_vendor("tutti")
        .with_version("1.0")
}

fn id(provider: &CStr) -> &str {
    provider.to_str().unwrap()
}

fn ready(entry: &Entry, provider: &CStr) -> (Provider<Ready>, Declarations) {
    entry
        .preset_discovery_factory()
        .expect("a preset discovery factory")
        .create(&indexer(), id(provider))
        .expect("create the provider")
        .init()
        .expect("init the provider")
}

fn pack(bytes: &[u8]) -> i64 {
    let mut word = [0u8; 8];
    for (w, b) in word.iter_mut().zip(bytes) {
        *w = *b;
    }
    i64::from_le_bytes(word)
}

type FiletypeRow = (String, Option<String>, Option<String>);
type LocationRow = (PresetFlags, String, PresetLocationOwned);
type SoundpackRow = (
    PresetFlags,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<PathBuf>,
    Timestamp,
);

fn filetypes(d: &Declarations) -> Vec<FiletypeRow> {
    d.filetypes
        .iter()
        .map(|f| {
            (
                f.name.clone(),
                f.description.clone(),
                f.file_extension.clone(),
            )
        })
        .collect()
}

fn locations(d: &Declarations) -> Vec<LocationRow> {
    d.locations
        .iter()
        .map(|l| (l.flags, l.name.clone(), l.location.clone()))
        .collect()
}

fn soundpacks(d: &Declarations) -> Vec<SoundpackRow> {
    d.soundpacks
        .iter()
        .map(|p| {
            (
                p.flags,
                p.id.clone(),
                p.name.clone(),
                p.description.clone(),
                p.homepage_url.clone(),
                p.vendor.clone(),
                p.image_path.clone(),
                p.release_timestamp,
            )
        })
        .collect()
}

fn text(s: &str) -> Option<String> {
    Some(s.into())
}

/// What a receiver was told, in order.
#[derive(Debug, PartialEq)]
enum Told {
    Error(i32, String),
    Begin(Option<String>, Option<String>),
    PluginId(String, String),
    Soundpack(String),
    Flags(PresetFlags),
    Creator(String),
    Description(String),
    Timestamps(Timestamp, Timestamp),
    Feature(String),
    Extra(String, String),
}

/// Records every call; answers `false` to the `stop_at`-th `begin_preset` (counting from 1), and panics in the
/// `panic_at`-th.
#[derive(Default)]
struct Log {
    told: Vec<Told>,
    begins: usize,
    stop_at: Option<usize>,
    panic_at: Option<usize>,
}

impl MetadataReceiver for Log {
    fn on_error(&mut self, os_error: i32, message: &str) {
        self.told.push(Told::Error(os_error, message.into()));
    }

    fn begin_preset(&mut self, name: Option<&str>, load_key: Option<&str>) -> bool {
        self.begins += 1;
        assert_ne!(self.panic_at, Some(self.begins), "the receiver panics");
        self.told
            .push(Told::Begin(name.map(Into::into), load_key.map(Into::into)));
        self.stop_at != Some(self.begins)
    }

    fn add_plugin_id(&mut self, id: &UniversalPluginId) {
        self.told
            .push(Told::PluginId(id.abi.clone(), id.id.clone()));
    }

    fn set_soundpack_id(&mut self, id: &str) {
        self.told.push(Told::Soundpack(id.into()));
    }

    fn set_flags(&mut self, flags: PresetFlags) {
        self.told.push(Told::Flags(flags));
    }

    fn add_creator(&mut self, creator: &str) {
        self.told.push(Told::Creator(creator.into()));
    }

    fn set_description(&mut self, description: &str) {
        self.told.push(Told::Description(description.into()));
    }

    fn set_timestamps(&mut self, creation: Timestamp, modification: Timestamp) {
        self.told.push(Told::Timestamps(creation, modification));
    }

    fn add_feature(&mut self, feature: &str) {
        self.told.push(Told::Feature(feature.into()));
    }

    fn add_extra_info(&mut self, key: &str, value: &str) {
        self.told.push(Told::Extra(key.into(), value.into()));
    }
}

fn begin(name: &str, key: &str) -> Told {
    Told::Begin(Some(name.into()), Some(key.into()))
}

fn feature(text: &str) -> Told {
    Told::Feature(text.into())
}

fn file(name: &str) -> PathBuf {
    PathBuf::from(format!("/presets/{name}"))
}

/// The `get_factory` asks the plugin recorded: 1 plugin factory, 2 preset discovery, 3 its compat id.
fn asked(lib: &Lib) -> Vec<i64> {
    lib.of_kind(kind::GET_FACTORY)
        .iter()
        .map(|r| r.i[0])
        .collect()
}

fn metadata_records(records: &[Record]) -> Vec<&Record> {
    records
        .iter()
        .filter(|r| r.kind == kind::DISCOVERY_METADATA)
        .collect()
}

#[test]
fn the_stable_factory_id_is_asked_first_and_the_compat_id_only_when_it_answers_nothing() {
    let lib = Lib::plain();
    let entry = lib.entry();
    lib.records();
    assert!(entry.preset_discovery_factory().is_some());
    assert_eq!(asked(&lib), [2], "the stable id answered, so no second ask");

    lib.set_discovery(FACTORY_COMPAT, 0);
    assert!(entry.preset_discovery_factory().is_some());
    assert_eq!(
        asked(&lib),
        [2, 3],
        "the compat id answers when the stable one does not"
    );

    lib.set_discovery(FACTORY_STABLE | FACTORY_COMPAT, 0);
    assert!(entry.preset_discovery_factory().is_some());
    assert_eq!(asked(&lib), [2]);

    lib.set_discovery(0, 0);
    assert!(entry.preset_discovery_factory().is_none());
    assert_eq!(asked(&lib), [2, 3]);
}

#[test]
fn descriptors_are_an_exact_size_fused_iterator_of_owned_copies() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let factory = entry.preset_discovery_factory().unwrap();
    let mut all = factory.descriptors();
    assert_eq!(all.len(), DESCRIPTOR_COUNT);
    let first = all.next().unwrap().unwrap();
    assert_eq!(first.id, "tutti.test.presets");
    assert_eq!(first.name, "Test presets");
    assert_eq!(first.vendor.as_deref(), Some("tutti"));
    assert_eq!(first.clap_version, Version::CURRENT);
    assert_eq!(all.len(), 6);
    assert_eq!(all.next().unwrap().unwrap().vendor, None);
    assert!(all.next().unwrap().is_ok());
    let error = all.next().unwrap().unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::Malformed,
        "never repaired: {error}"
    );
    assert_eq!(
        error.reason(),
        "read a descriptor: a provider descriptor string is not UTF-8"
    );
    for what in ["no id", "no name"] {
        let error = all.next().unwrap().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Malformed, "{what}: {error}");
    }
    let error = all.next().unwrap().unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::Malformed,
        "a null descriptor below the count"
    );
    assert_eq!(all.len(), 0);
    assert!(all.next().is_none());
    assert!(all.next().is_none(), "fused");
}

#[test]
fn init_returns_exactly_what_the_provider_declared_in_order() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (_provider, declared) = ready(&entry, PROVIDER);
    assert_eq!(
        filetypes(&declared),
        [
            (
                "Test preset".into(),
                text("A test preset file"),
                text("tpreset")
            ),
            ("Any file".into(), None, None),
            ("Bank".into(), None, text("tbank")),
        ]
    );
    assert_eq!(
        locations(&declared),
        [
            (
                PresetFlags::IS_FACTORY_CONTENT,
                "Factory".into(),
                PresetLocationOwned::File("/presets/factory".into())
            ),
            (
                PresetFlags::IS_USER_CONTENT | PresetFlags::IS_FAVORITE,
                "User".into(),
                PresetLocationOwned::File("/presets/user.tbank".into())
            ),
            (
                PresetFlags::IS_FACTORY_CONTENT | PresetFlags::IS_DEMO_CONTENT,
                "Built in".into(),
                PresetLocationOwned::Plugin
            ),
        ]
    );
    assert_eq!(
        soundpacks(&declared),
        [(
            PresetFlags::IS_FACTORY_CONTENT,
            "tutti.pack.one".into(),
            "Pack One".into(),
            text("First"),
            text("https://example.com/pack"),
            text("tutti"),
            Some(PathBuf::from("/img/pack.png")),
            Timestamp::new(1_700_000_000)
        )]
    );
    let answers: Vec<i64> = lib
        .of_kind(kind::DISCOVERY_DECLARE)
        .iter()
        .map(|r| r.i[2])
        .collect();
    assert_eq!(answers, [1; 7], "the binding answered true to each");
}

#[test]
fn what_the_binding_cannot_represent_is_answered_false_and_not_collected() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut provider, declared) = ready(&entry, PROVIDER_INVALID);
    // In the order the plugin declared: a filetype not UTF-8, valid, null name; a FILE location with no path,
    // a PLUGIN location with a path, valid, a name not UTF-8, an unknown kind; a soundpack id not UTF-8, valid.
    let answers: Vec<(i64, i64)> = lib
        .of_kind(kind::DISCOVERY_DECLARE)
        .iter()
        .map(|r| (r.i[1], r.i[2]))
        .collect();
    assert_eq!(
        answers,
        [
            (0, 0),
            (0, 1),
            (0, 0),
            (1, 0),
            (1, 0),
            (1, 1),
            (1, 0),
            (1, 0),
            (2, 0),
            (2, 1)
        ]
    );
    assert_eq!(filetypes(&declared), [("Valid".into(), None, text("ok"))]);
    assert_eq!(
        locations(&declared),
        [(
            PresetFlags::IS_USER_CONTENT | PresetFlags::from_bits_retain(UNKNOWN_FLAG),
            "Valid".into(),
            PresetLocationOwned::File("/valid".into())
        )],
        "a bit CLAP does not define is kept"
    );
    assert_eq!(
        soundpacks(&declared),
        [(
            PresetFlags::empty(),
            "p".into(),
            "P".into(),
            None,
            None,
            None,
            None,
            Timestamp::UNKNOWN
        )]
    );
    // A declaration after `init` is refused too.
    let mut log = Log::default();
    let _ = provider.metadata(PresetLocation::File(Path::new("/x.missing")), &mut log);
    let records = lib.records();
    let late: Vec<&Record> = records
        .iter()
        .filter(|r| r.kind == kind::DISCOVERY_DECLARE)
        .collect();
    assert_eq!(late.len(), 1);
    assert_eq!(
        (late[0].i[2], late[0].i[3]),
        (0, 1),
        "false, made outside init"
    );
    let extension: Vec<&Record> = records
        .iter()
        .filter(|r| r.kind == kind::DISCOVERY_INDEXER_EXTENSION)
        .collect();
    assert_eq!(extension.len(), 1);
    assert_eq!(
        extension[0].i[0], 1,
        "the indexer's get_extension answers null after init too"
    );
}

#[test]
fn a_provider_whose_init_returns_false_is_an_error_and_is_destroyed() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let created = entry
        .preset_discovery_factory()
        .unwrap()
        .create(&indexer(), id(PROVIDER_REFUSES))
        .unwrap();
    let error = created.init().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(
        error.reason(),
        "initialize a preset provider: the provider's init returned false"
    );
    let destroyed = lib.of_kind(kind::DISCOVERY_DESTROY);
    assert_eq!(destroyed.len(), 1);
    assert_eq!(destroyed[0].i[0], 2);
}

#[test]
fn the_provider_gets_the_indexer_the_binding_built() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let _ready = ready(&entry, PROVIDER);
    let records = lib.records();
    let created: Vec<&Record> = records
        .iter()
        .filter(|r| r.kind == kind::DISCOVERY_CREATE)
        .collect();
    assert_eq!(created.len(), 1);
    let c = created[0];
    let v = Version::CURRENT;
    assert_eq!(
        (c.i[0], c.i[1], c.i[2], c.i[3]),
        (
            0,
            i64::from(v.major),
            i64::from(v.minor),
            i64::from(v.revision)
        )
    );
    assert_eq!(c.i[4], pack(b"my host"));
    assert_eq!(
        (c.i[5], c.i[6], c.i[7]),
        (1, 0, 1),
        "vendor, no url, version"
    );
    let init: Vec<&Record> = records
        .iter()
        .filter(|r| r.kind == kind::DISCOVERY_INIT)
        .collect();
    assert_eq!(init.len(), 1);
    assert_eq!(
        init[0].i[1], 1,
        "the indexer has no extensions: get_extension answers null"
    );
    assert_eq!(init[0].i[2], i64::from(v.major));
}

#[test]
fn a_nul_in_an_input_is_refused_before_the_plugin_is_called() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let factory = entry.preset_discovery_factory().unwrap();
    lib.records();
    let indexer_nul = "create a preset provider: an indexer string holds a NUL";
    for (info, provider_id, reason) in [
        (
            indexer(),
            "tutti.test\0presets",
            "create a preset provider: the provider id holds a NUL",
        ),
        (
            IndexerInfo::new("my\0host")
                .with_vendor("tutti")
                .with_version("1.0"),
            "tutti.test.presets",
            indexer_nul,
        ),
        (indexer().with_url("\0"), "tutti.test.presets", indexer_nul),
    ] {
        let error = factory.create(&info, provider_id).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
        assert_eq!(error.reason(), reason);
    }
    assert!(lib.of_kind(kind::DISCOVERY_CREATE).is_empty());

    let (mut provider, _) = ready(&entry, PROVIDER);
    lib.records();
    let mut log = Log::default();
    let error = provider
        .metadata(
            PresetLocation::File(Path::new("/presets/a\0.tbank")),
            &mut log,
        )
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(log.told.is_empty());
    assert!(
        lib.of_kind(kind::DISCOVERY_METADATA).is_empty(),
        "get_metadata was not called"
    );
}

#[test]
fn an_unknown_provider_id_is_refused() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let error = entry
        .preset_discovery_factory()
        .unwrap()
        .create(&indexer(), "no.such.provider")
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(lib.of_kind(kind::DISCOVERY_CREATE)[0].i[0], -1);
}

#[test]
fn a_container_file_delivers_every_call_in_order_with_its_load_keys() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut provider, _) = ready(&entry, PROVIDER);
    let mut log = Log::default();
    provider
        .metadata(PresetLocation::File(&file("bank.tbank")), &mut log)
        .unwrap();
    assert_eq!(
        log.told,
        [
            begin("Bright Pad", "pad/bright"),
            Told::PluginId("clap".into(), id(INSTRUMENT_ID).into()),
            Told::PluginId("vst3".into(), "123e4567-e89b-12d3-a456-426614174000".into()),
            Told::Soundpack("tutti.pack.one".into()),
            Told::Flags(PresetFlags::IS_USER_CONTENT | PresetFlags::IS_FAVORITE),
            Told::Creator("Ada".into()),
            Told::Creator("Bob".into()),
            Told::Description("A bright pad".into()),
            Told::Timestamps(Timestamp::new(1_600_000_000), Timestamp::UNKNOWN),
            feature("pad"),
            feature("bright"),
            Told::Extra("bank".into(), "1".into()),
            Told::Extra("slot".into(), "7".into()),
            begin("Dark Bass", "bass/dark"),
            feature("bass"),
        ]
    );
    let records = lib.records();
    let done = metadata_records(&records);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].i[1], 0, "a FILE location");
    assert_eq!(done[0].i[3], pack(b"/presets"), "with its path");
    assert_eq!((done[0].i[4], done[0].i[5], done[0].i[6]), (0b11, 2, 1));
}

#[test]
fn a_single_file_and_the_plugin_location_deliver_their_presets() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut provider, _) = ready(&entry, PROVIDER);
    let mut log = Log::default();
    provider
        .metadata(PresetLocation::File(&file("lead.tpreset")), &mut log)
        .unwrap();
    assert_eq!(log.told, [Told::Begin(None, None), feature("lead")]);

    let mut log = Log::default();
    lib.records();
    provider.metadata(PresetLocation::Plugin, &mut log).unwrap();
    assert_eq!(
        log.told,
        [
            Told::Begin(Some("Built In".into()), None),
            Told::Flags(PresetFlags::IS_FACTORY_CONTENT | PresetFlags::IS_DEMO_CONTENT),
            Told::PluginId("clap".into(), id(INSTRUMENT_ID).into()),
            feature("instrument"),
        ]
    );
    let records = lib.records();
    let done = metadata_records(&records);
    assert_eq!(
        (done[0].i[1], done[0].i[2]),
        (1, 0),
        "a PLUGIN location, and the location is null"
    );
}

#[test]
fn a_provider_that_cannot_read_a_file_reports_the_error_and_the_call_is_refused() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut provider, _) = ready(&entry, PROVIDER);
    let mut log = Log::default();
    let error = provider
        .metadata(PresetLocation::File(&file("gone.missing")), &mut log)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(
        error.reason(),
        "read preset metadata: the provider could not read the metadata"
    );
    assert_eq!(log.told, [Told::Error(2, "no such file".into())]);
}

#[test]
fn begin_preset_false_stops_the_provider_and_is_not_an_error() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut provider, _) = ready(&entry, PROVIDER);
    let mut log = Log {
        stop_at: Some(2),
        ..Log::default()
    };
    provider
        .metadata(PresetLocation::File(&file("three.stop")), &mut log)
        .unwrap();
    assert_eq!(
        log.told,
        [begin("One", "1"), feature("a"), begin("Two", "2")],
        "nothing after the preset that stopped it"
    );
    let records = lib.records();
    let done = metadata_records(&records);
    assert_eq!(
        (done[0].i[4], done[0].i[5], done[0].i[6]),
        (0b1, 2, 0),
        "the provider saw the false and stopped"
    );
}

#[test]
fn a_provider_that_ignores_the_stop_reaches_the_receiver_no_more() {
    let lib = Lib::plain();
    lib.set_discovery(FACTORY_STABLE, fault::IGNORE_STOP);
    let entry = lib.entry();
    let (mut provider, _) = ready(&entry, PROVIDER);
    let mut log = Log {
        stop_at: Some(2),
        ..Log::default()
    };
    provider
        .metadata(PresetLocation::File(&file("three.stop")), &mut log)
        .unwrap();
    assert_eq!(
        log.told,
        [begin("One", "1"), feature("a"), begin("Two", "2")]
    );
    assert_eq!(
        log.begins, 2,
        "the third begin_preset never reached the receiver"
    );
    let records = lib.records();
    let done = metadata_records(&records);
    assert_eq!(
        (done[0].i[4], done[0].i[5]),
        (0b1, 3),
        "the provider kept calling, and every call after the false was answered false"
    );
}

#[test]
fn metadata_before_the_first_begin_preset_is_dropped() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut provider, _) = ready(&entry, PROVIDER);
    let mut log = Log::default();
    provider
        .metadata(PresetLocation::File(&file("x.early")), &mut log)
        .unwrap();
    assert_eq!(
        log.told,
        [Told::Begin(Some("Late".into()), None), feature("kept")]
    );
}

#[test]
fn a_string_that_is_not_utf8_is_dropped_never_repaired_and_the_call_ends_in_an_error() {
    let lib = Lib::plain();
    lib.set_discovery(FACTORY_STABLE, fault::BAD_UTF8_CREATOR);
    let entry = lib.entry();
    let (mut provider, _) = ready(&entry, PROVIDER);
    let mut log = Log::default();
    let error = provider
        .metadata(PresetLocation::File(&file("bank.tbank")), &mut log)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert_eq!(
        error.reason(),
        "read preset metadata: the provider sent a string that is not UTF-8"
    );
    let creators: Vec<&Told> = log
        .told
        .iter()
        .filter(|t| matches!(t, Told::Creator(_)))
        .collect();
    assert_eq!(
        creators,
        [&Told::Creator("Ada".into()), &Told::Creator("Bob".into())]
    );
    assert_eq!(
        log.told.last(),
        Some(&feature("bass")),
        "the rest was delivered"
    );

    // A name that is not UTF-8 answers false to the provider, which stops.
    let mut log = Log::default();
    let error = provider
        .metadata(PresetLocation::File(&file("x.badname")), &mut log)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert!(log.told.is_empty());
    assert_eq!(log.begins, 0);
}

#[test]
fn a_receiver_that_panics_gets_no_more_calls_and_the_call_reports_it() {
    std::panic::set_hook(Box::new(|_| {}));
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut provider, _) = ready(&entry, PROVIDER);
    let mut log = Log {
        panic_at: Some(1),
        ..Log::default()
    };
    let error = provider
        .metadata(PresetLocation::File(&file("bank.tbank")), &mut log)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Panicked);
    assert!(log.told.is_empty(), "nothing after the panic");
    let source = std::error::Error::source(&error)
        .expect("the panic's message")
        .to_string();
    assert!(source.contains("the receiver panics"), "{source}");
    // The provider is usable for another call, with a receiver that does not panic.
    let mut log = Log::default();
    provider
        .metadata(PresetLocation::File(&file("lead.tpreset")), &mut log)
        .unwrap();
    assert_eq!(log.told.len(), 2);
}

#[test]
fn the_extension_lookup_answers_after_init() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut provider, _) = ready(&entry, PROVIDER);
    lib.records();
    assert!(provider.raw_extension(PROVIDER_EXTENSION).is_some());
    assert!(provider.raw_extension(c"no.such.extension").is_none());
    let asked: Vec<(i64, i64)> = lib
        .of_kind(kind::DISCOVERY_EXTENSION)
        .iter()
        .map(|r| (r.i[1], r.i[2]))
        .collect();
    assert_eq!(asked, [(pack(b"tutti.te"), 1), (pack(b"no.such."), 0)]);
}

#[test]
fn the_provider_outlives_a_dropped_entry_and_destroy_runs_on_its_drop() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut provider, _) = ready(&entry, PROVIDER);
    drop(entry);
    assert_eq!(
        lib.counts(),
        (1, 0),
        "the provider keeps the library initialized"
    );
    assert!(lib.of_kind(kind::DISCOVERY_DESTROY).is_empty());
    let mut log = Log::default();
    provider
        .metadata(PresetLocation::File(&file("lead.tpreset")), &mut log)
        .expect("the provider still works");
    drop(provider);
    assert_eq!(lib.counts(), (1, 1), "deinit ran with the last holder");
    let order: Vec<u32> = lib
        .records()
        .iter()
        .map(|r| r.kind)
        .filter(|k| *k == kind::DISCOVERY_DESTROY || *k == kind::ENTRY_DEINIT)
        .collect();
    assert_eq!(
        order,
        [kind::DISCOVERY_DESTROY, kind::ENTRY_DEINIT],
        "destroy, then deinit"
    );
}

#[test]
fn a_created_provider_is_destroyed_when_dropped_without_init() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let created = entry
        .preset_discovery_factory()
        .unwrap()
        .create(&indexer(), id(PROVIDER))
        .unwrap();
    drop(created);
    assert_eq!(lib.of_kind(kind::DISCOVERY_DESTROY).len(), 1);
}

#[test]
fn a_provider_moves_to_another_thread() {
    fn is_send<T: Send>(_: &T) {}
    let lib = Lib::plain();
    let entry = lib.entry();
    let (provider, _) = ready(&entry, PROVIDER);
    is_send(&provider);
    drop(entry);
    let told = std::thread::spawn(move || {
        let mut provider = provider;
        let mut log = Log::default();
        provider
            .metadata(PresetLocation::File(&file("lead.tpreset")), &mut log)
            .unwrap();
        log.told
    })
    .join()
    .unwrap();
    assert_eq!(told, [Told::Begin(None, None), feature("lead")]);
    assert_eq!(
        lib.counts(),
        (1, 1),
        "the thread's drop of the provider ran deinit"
    );
}

#[test]
fn a_declaration_during_create_is_refused_and_not_collected() {
    let lib = Lib::plain();
    lib.set_discovery(FACTORY_STABLE, fault::DECLARE_IN_CREATE);
    let entry = lib.entry();
    let (_provider, declared) = ready(&entry, PROVIDER);
    let declares = lib.of_kind(kind::DISCOVERY_DECLARE);
    assert_eq!(
        (declares[0].i[2], declares[0].i[3]),
        (0, 2),
        "false, made in create"
    );
    assert_eq!(filetypes(&declared).len(), 3, "only what `init` declared");
    assert!(filetypes(&declared).iter().all(|f| f.0 != "In create"));
}

#[test]
fn a_provider_without_init_or_get_metadata_is_destroyed_and_refused_at_create() {
    for missing in [fault::MISSING_INIT, fault::MISSING_METADATA] {
        let lib = Lib::plain();
        lib.set_discovery(FACTORY_STABLE, missing);
        let entry = lib.entry();
        let error = entry
            .preset_discovery_factory()
            .unwrap()
            .create(&indexer(), id(PROVIDER))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Malformed);
        assert_eq!(
            error.reason(),
            "create a preset provider: the provider lacks init, destroy or get_metadata"
        );
        assert_eq!(
            lib.of_kind(kind::DISCOVERY_DESTROY).len(),
            1,
            "its destroy ran, once (fault {missing})"
        );
    }
}

#[test]
fn a_provider_without_destroy_is_refused_at_create_and_left_alone() {
    let lib = Lib::plain();
    lib.set_discovery(FACTORY_STABLE, fault::MISSING_DESTROY);
    let entry = lib.entry();
    let error = entry
        .preset_discovery_factory()
        .unwrap()
        .create(&indexer(), id(PROVIDER))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert!(
        lib.of_kind(kind::DISCOVERY_DESTROY).is_empty(),
        "there was nothing to call"
    );
    drop(entry);
    assert_eq!(
        lib.counts(),
        (1, 1),
        "the library is not held by a refused provider"
    );
}

#[test]
fn a_provider_without_get_extension_has_no_extensions() {
    let lib = Lib::plain();
    lib.set_discovery(FACTORY_STABLE, fault::MISSING_EXTENSION);
    let entry = lib.entry();
    let (mut provider, _) = ready(&entry, PROVIDER);
    assert!(provider.raw_extension(PROVIDER_EXTENSION).is_none());
}

#[test]
fn a_receiver_call_from_another_thread_is_refused_and_the_receiver_untouched() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut provider, _) = ready(&entry, PROVIDER);
    let mut log = Log::default();
    provider
        .metadata(PresetLocation::File(&file("x.thread")), &mut log)
        .unwrap();
    assert_eq!(
        log.told,
        [Told::Begin(Some("Main".into()), None), feature("main")],
        "nothing of the other thread's calls"
    );
    assert_eq!(log.begins, 1);
    let thread = lib.of_kind(kind::DISCOVERY_THREAD);
    assert_eq!(
        thread[0].i[0], 0,
        "begin_preset from the thread answered false"
    );
}

#[test]
fn a_null_plugin_id_or_extra_info_argument_is_dropped_without_an_error() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut provider, _) = ready(&entry, PROVIDER);
    let mut log = Log::default();
    provider
        .metadata(PresetLocation::File(&file("x.nulls")), &mut log)
        .unwrap();
    assert_eq!(
        log.told,
        [
            Told::Begin(Some("Nulls".into()), None),
            feature("after nulls")
        ]
    );
}

#[test]
fn flag_bits_clap_does_not_define_reach_the_receiver() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut provider, _) = ready(&entry, PROVIDER);
    let mut log = Log::default();
    provider
        .metadata(PresetLocation::File(&file("x.flags")), &mut log)
        .unwrap();
    let Some(Told::Flags(flags)) = log.told.get(1) else {
        panic!("no flags in {:?}", log.told);
    };
    assert_eq!(flags.bits(), 0x8000_0001);
}

#[test]
fn the_factory_is_send_and_sync_and_answers_from_another_thread() {
    fn is_send_sync<T: Send + Sync>(_: &T) {}
    let lib = Lib::plain();
    let entry = lib.entry();
    let factory = entry.preset_discovery_factory().unwrap();
    is_send_sync(&factory);
    let on_thread = std::thread::scope(|s| {
        s.spawn(|| {
            let factory: PresetDiscoveryFactory<'_> = factory;
            factory.descriptors().len()
        })
        .join()
        .unwrap()
    });
    assert_eq!(on_thread, DESCRIPTOR_COUNT);
}

#[test]
fn a_timestamp_past_what_system_time_holds_is_none_and_zero_is_unknown() {
    assert_eq!(Timestamp::new(u64::MAX).to_system_time(), None);
    assert_eq!(Timestamp::UNKNOWN.to_system_time(), None);
    assert!(Timestamp::new(1).to_system_time().is_some());
}
