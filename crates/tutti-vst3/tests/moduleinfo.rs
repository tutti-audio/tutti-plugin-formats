//! `ModuleInfo::from_str` against Steinberg's own output and the accept and refuse rules of the SDK's parser
//! (`public.sdk/source/vst/moduleinfo/moduleinfoparser.cpp`).
#![cfg(feature = "moduleinfo")]

use tutti_vst3::factory::{Cardinality, Category, ClassFlags, FactoryFlags, InfoSource};
use tutti_vst3::id::ClassId;
use tutti_vst3::moduleinfo::{self, ModuleInfo, ModuleInfoErrorKind, ScaleFactor, Snapshot};

const CID_A: &str = "E831FF31F2D54301928EBBEE25697802";
const CID_B: &str = "0123456789ABCDEF0123456789ABCDEF";
const CID_OLD1: &str = "AAAAAAAABBBBBBBBCCCCCCCCDDDDDDDD";
const CID_OLD2: &str = "11111111222222223333333344444444";

fn id(text: &str) -> ClassId {
    text.parse().unwrap()
}

/// What `moduleinfocreator.cpp`'s `JSON5Writer` writes (beautified), imitated line by line from its code (the SDK's
/// `moduleinfotool` is not built here) for a module with two classes, a
/// compatibility entry, sub-categories, snapshots and an empty snapshot list: a comma after every member and
/// every element, the last included; `"Compatibility"` and `"Sub Categories"` only when they are not empty;
/// `"Snapshots"` always.
fn steinbergs_output() -> String {
    format!(
        r#"{{
  "Name": "Synth",
  "Version": "1.2.3",
  "Factory Info": {{
    "Vendor": "Acme",
    "URL": "https://acme.example",
    "E-Mail": "info@acme.example",
    "Flags": {{
      "Unicode": true,
      "Classes Discardable": false,
      "Component Non Discardable": true,
    }},
  }},
  "Compatibility": [
    {{
      "New": "{CID_A}",
      "Old": [
        "{CID_OLD1}",
        "{CID_OLD2}",
      ],
    }},
  ],
  "Classes": [
    {{
      "CID": "{CID_A}",
      "Category": "Audio Module Class",
      "Name": "Synth",
      "Vendor": "Acme",
      "Version": "1.2.3",
      "SDKVersion": "VST 3.8.0",
      "Sub Categories": [
        "Instrument",
        "Synth",
      ],
      "Class Flags": 1,
      "Cardinality": 2147483647,
      "Snapshots": [
        {{
          "Scale Factor": 1,
          "Path": "Contents/Resources/Snapshots/{CID_A}_snapshot.png",
        }},
        {{
          "Scale Factor": 2.5,
          "Path": "Contents/Resources/Snapshots/{CID_A}_snapshot_2.5x.png",
        }},
      ],
    }},
    {{
      "CID": "{CID_B}",
      "Category": "Component Controller Class",
      "Name": "Synth Controller",
      "Vendor": "Acme",
      "Version": "1.2.3",
      "SDKVersion": "VST 3.8.0",
      "Class Flags": 0,
      "Cardinality": 1,
      "Snapshots": [
      ],
    }},
  ],
}}
"#
    )
}

/// The same writer with `beautify = false`: no line breaks, `": "` after each key.
const COMPACT: &str = r#"{"Name": "M","Version": "1","Factory Info": {"Vendor": "V","URL": "U","E-Mail": "E","Flags": {"Unicode": false,"Classes Discardable": false,"Component Non Discardable": false,},},"Classes": [],}"#;

#[test]
fn steinbergs_beautified_output_is_read_into_its_records() {
    let info = str::parse::<ModuleInfo>(&steinbergs_output()).unwrap();
    assert_eq!(
        (info.name.as_str(), info.version.as_str()),
        ("Synth", "1.2.3")
    );
    assert_eq!(info.factory.vendor, "Acme");
    assert_eq!(info.factory.url, "https://acme.example");
    assert_eq!(info.factory.email, "info@acme.example");
    assert_eq!(
        info.factory.flags,
        FactoryFlags::UNICODE | FactoryFlags::COMPONENT_NON_DISCARDABLE
    );

    assert_eq!(info.compatibility.len(), 1);
    assert_eq!(info.compatibility[0].new_id, id(CID_A));
    assert_eq!(info.compatibility[0].old_ids, [id(CID_OLD1), id(CID_OLD2)]);

    assert_eq!(info.classes.len(), 2);
    let synth = &info.classes[0];
    assert_eq!(synth.class.id, id(CID_A));
    assert_eq!(synth.class.id.to_string(), CID_A);
    assert_eq!(synth.class.category, Category::AudioEffect);
    assert_eq!(synth.class.name, "Synth");
    assert_eq!(synth.class.vendor, "Acme");
    assert_eq!(synth.class.version, "1.2.3");
    assert_eq!(synth.class.sdk_version, "VST 3.8.0");
    assert_eq!(synth.class.sub_categories_text(), "Instrument|Synth");
    assert_eq!(synth.class.class_flags, ClassFlags::DISTRIBUTABLE);
    assert_eq!(synth.class.cardinality, Cardinality::Unlimited);
    assert_eq!(synth.class.source, InfoSource::ModuleInfo);
    let scales: Vec<_> = synth
        .snapshots
        .iter()
        .map(|s| s.scale_factor.get())
        .collect();
    assert_eq!(scales, [1.0, 2.5]);
    assert_eq!(
        synth.snapshots[1].path,
        format!("Contents/Resources/Snapshots/{CID_A}_snapshot_2.5x.png")
    );

    let controller = &info.classes[1];
    assert_eq!(controller.class.category, Category::ComponentController);
    assert_eq!(controller.class.cardinality, Cardinality::Limited(1));
    assert_eq!(controller.class.sub_categories().count(), 0);
    assert!(controller.snapshots.is_empty());
}

#[test]
fn steinbergs_compact_output_is_read() {
    let info = str::parse::<ModuleInfo>(COMPACT).unwrap();
    assert_eq!(info.name, "M");
    assert!(info.classes.is_empty() && info.compatibility.is_empty());
    assert_eq!(info.factory.flags, FactoryFlags::empty());
}

/// A module with one class, from the pieces a test replaces.
fn module(top: &str, factory: &str, class: &str) -> String {
    format!(
        r#"{{ "Name": "M", "Version": "1", "Factory Info": {{ "Vendor": "V", "URL": "U", "E-Mail": "E", "Flags": {{ {factory} }} }}, "Classes": [ {{ "CID": "{CID_A}", "Category": "Audio Module Class", "Name": "N", "Vendor": "CV", "Version": "1", "SDKVersion": "S", "Class Flags": 0, "Cardinality": 1 {class} }} ] {top} }}"#
    )
}

fn kind(text: &str) -> ModuleInfoErrorKind {
    str::parse::<ModuleInfo>(text).expect_err(text).kind()
}

fn read(text: &str) -> ModuleInfo {
    str::parse::<ModuleInfo>(text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

#[test]
fn the_plain_module_of_these_tests_is_valid() {
    let info = read(&module("", "", ""));
    assert_eq!(info.classes[0].class.vendor, "CV");
}

/// The members of an object, one text each, joined; `skip` leaves one out.
fn members(parts: &[&str], skip: Option<usize>) -> String {
    let kept: Vec<_> = parts
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != skip)
        .map(|(_, p)| *p)
        .collect();
    kept.join(", ")
}

const FACTORY: &str =
    r#""Factory Info": { "Vendor": "V", "URL": "U", "E-Mail": "E", "Flags": { "Unicode": true } }"#;

#[test]
fn the_top_level_needs_four_keys_and_allows_no_other() {
    // moduleinfoparser.cpp:437-451.
    let parts = [
        r#""Name": "M""#,
        r#""Version": "1""#,
        FACTORY,
        r#""Classes": []"#,
    ];
    let keys = ["Name", "Version", "Factory Info", "Classes"];
    assert!(str::parse::<ModuleInfo>(&format!("{{ {} }}", members(&parts, None))).is_ok());
    for (i, key) in keys.iter().enumerate() {
        let error =
            str::parse::<ModuleInfo>(&format!("{{ {} }}", members(&parts, Some(i)))).unwrap_err();
        assert_eq!(error.kind(), ModuleInfoErrorKind::MissingKey, "{key}");
        assert_eq!(error.key(), Some(*key));
    }
    assert_eq!(
        kind(&module(r#", "Colour": 1"#, "", "")),
        ModuleInfoErrorKind::UnexpectedKey
    );
}

#[test]
fn a_repeated_key_is_an_error_in_the_top_level_a_class_and_factory_info() {
    // `Only one 'X' key allowed` (:134-160, :215-286, :400-437).
    assert_eq!(
        kind(&module(r#", "Name": "again""#, "", "")),
        ModuleInfoErrorKind::DuplicateKey
    );
    assert_eq!(
        kind(&module(r#", "Version": "2""#, "", "")),
        ModuleInfoErrorKind::DuplicateKey
    );
    assert_eq!(
        kind(&module(r#", "Classes": []"#, "", "")),
        ModuleInfoErrorKind::DuplicateKey
    );
    assert_eq!(
        kind(&module(r#", "Factory Info": {}"#, "", "")),
        ModuleInfoErrorKind::DuplicateKey
    );
    assert_eq!(
        kind(&module(
            r#", "Compatibility": [], "Compatibility": []"#,
            "",
            ""
        )),
        ModuleInfoErrorKind::DuplicateKey
    );
    for repeat in [
        r#", "CID": "11111111222222223333333344444444""#,
        r#", "Category": "x""#,
        r#", "Name": "x""#,
        r#", "Vendor": "x""#,
        r#", "Version": "x""#,
        r#", "SDKVersion": "x""#,
        r#", "Class Flags": 1"#,
        r#", "Cardinality": 1"#,
        r#", "Sub Categories": [], "Sub Categories": []"#,
        r#", "Snapshots": [], "Snapshots": []"#,
    ] {
        assert_eq!(
            kind(&module("", "", repeat)),
            ModuleInfoErrorKind::DuplicateKey,
            "{repeat}"
        );
    }
    // The factory's own keys sit in the `module` text: repeat them there.
    let doubled =
        module("", "", "").replace(r#""Vendor": "V","#, r#""Vendor": "V", "Vendor": "W","#);
    assert_eq!(kind(&doubled), ModuleInfoErrorKind::DuplicateKey);
    let flags = module("", r#""Unicode": true"#, "").replace(
        r#""Flags": { "Unicode": true }"#,
        r#""Flags": { }, "Flags": { }"#,
    );
    assert_eq!(kind(&flags), ModuleInfoErrorKind::DuplicateKey);
}

#[test]
fn factory_info_needs_its_four_keys_and_ignores_the_rest() {
    // :112-191: required Vendor, URL, E-Mail, Flags; no `else` for another key.
    let parts = [
        r#""Vendor": "V""#,
        r#""URL": "U""#,
        r#""E-Mail": "E""#,
        r#""Flags": {}"#,
    ];
    let keys = ["Vendor", "URL", "E-Mail", "Flags"];
    let with = |body: &str| {
        format!(r#"{{ "Name": "M", "Version": "1", "Factory Info": {{ {body} }}, "Classes": [] }}"#)
    };
    assert!(str::parse::<ModuleInfo>(&with(&members(&parts, None))).is_ok());
    for (i, key) in keys.iter().enumerate() {
        let error = str::parse::<ModuleInfo>(&with(&members(&parts, Some(i)))).unwrap_err();
        assert_eq!(error.kind(), ModuleInfoErrorKind::MissingKey, "{key}");
        assert_eq!(error.key(), Some(*key));
    }
    let extra = with(&format!(
        r#"{}, "Fax": [1, {{"x": null}}]"#,
        members(&parts, None)
    ));
    assert_eq!(read(&extra).factory.vendor, "V");
    // The SDK reports a `Factory Info` that is no object as missing keys; here it is a type error.
    let not_object = r#"{ "Name": "M", "Version": "1", "Factory Info": 3, "Classes": [] }"#;
    assert_eq!(kind(not_object), ModuleInfoErrorKind::Type);
}

#[test]
fn factory_flags_are_three_booleans() {
    // :156-181.
    let flags = |body: &str| read(&module("", body, "")).factory.flags;
    assert_eq!(flags(r#""Unicode": true"#), FactoryFlags::UNICODE);
    assert_eq!(
        flags(
            r#""Classes Discardable": true, "Component Non Discardable": true, "Unicode": false"#
        ),
        FactoryFlags::CLASSES_DISCARDABLE | FactoryFlags::COMPONENT_NON_DISCARDABLE
    );
    // A repeated flag name is not an error there; a flag set once stays set.
    assert_eq!(
        flags(r#""Unicode": true, "Unicode": false"#),
        FactoryFlags::UNICODE
    );
    assert_eq!(
        kind(&module("", r#""License Check": true"#, "")),
        ModuleInfoErrorKind::UnknownFlag
    );
    assert_eq!(
        kind(&module("", r#""Unicode": 1"#, "")),
        ModuleInfoErrorKind::Type
    );
    assert_eq!(
        kind(&module("", r#""Unicode": "true""#, "")),
        ModuleInfoErrorKind::Type
    );
    // An unknown flag set to false is still an error.
    assert_eq!(
        kind(&module("", r#""Other": false"#, "")),
        ModuleInfoErrorKind::UnknownFlag
    );
}

#[test]
fn a_class_needs_eight_keys_and_allows_no_other() {
    // :193-345.
    let cid = format!(r#""CID": "{CID_A}""#);
    let parts = [
        cid.as_str(),
        r#""Category": "Audio Module Class""#,
        r#""Name": "N""#,
        r#""Vendor": "CV""#,
        r#""Version": "1""#,
        r#""SDKVersion": "S""#,
        r#""Class Flags": 0"#,
        r#""Cardinality": 1"#,
    ];
    let keys = [
        "CID",
        "Category",
        "Name",
        "Vendor",
        "Version",
        "SDKVersion",
        "Class Flags",
        "Cardinality",
    ];
    let with = |body: &str| {
        format!(r#"{{ "Name": "M", "Version": "1", {FACTORY}, "Classes": [ {{ {body} }} ] }}"#)
    };
    assert!(str::parse::<ModuleInfo>(&with(&members(&parts, None))).is_ok());
    for (i, key) in keys.iter().enumerate() {
        let error = str::parse::<ModuleInfo>(&with(&members(&parts, Some(i)))).unwrap_err();
        assert_eq!(error.kind(), ModuleInfoErrorKind::MissingKey, "{key}");
        assert_eq!(error.key(), Some(*key));
    }
    assert_eq!(
        kind(&module("", "", r#", "Colour": 1"#)),
        ModuleInfoErrorKind::UnexpectedKey
    );
}

#[test]
fn the_class_numbers_are_read_as_the_sdks_from_chars_reads_them() {
    // `getInteger<uint32_t>` for `Class Flags`, `<int32_t>` for `Cardinality` (:63-77, :281-286), over
    // `std::from_chars` on the token (jsoncxx.h): the digits up to the first other character.
    let class = |extra: &str| module("", "", extra);
    let flags = |value: &str| {
        class("").replace(r#""Class Flags": 0"#, &format!(r#""Class Flags": {value}"#))
    };
    let bits = |value: &str| read(&flags(value)).classes[0].class.class_flags.bits();
    assert_eq!(bits("4294967295"), u32::MAX);
    assert_eq!(bits("128"), 0x80);
    // A float token reads as its leading digits: a generator that writes `1.0` is read, as by the SDK.
    assert_eq!(bits("1.0"), 1);
    assert_eq!(bits("3e2"), 3);
    assert_eq!(bits("1.5"), 1);
    // Hexadecimal reads as 0, where the digits stop after the `0`.
    assert_eq!(bits("0xFF"), 0);
    // No `+`, no leading decimal point, no word: `from_chars` has no value.
    for bad in ["+3", ".5", "Infinity", "NaN"] {
        assert_eq!(kind(&flags(bad)), ModuleInfoErrorKind::Range, "{bad}");
    }
    assert_eq!(kind(&flags("4294967296")), ModuleInfoErrorKind::Range);
    assert_eq!(kind(&flags("-1")), ModuleInfoErrorKind::Range);
    assert_eq!(
        kind(&flags("99999999999999999999")),
        ModuleInfoErrorKind::Range
    );
    assert_eq!(kind(&flags(r#""1""#)), ModuleInfoErrorKind::Type);
    let cardinality = |value: &str| {
        class("").replace(r#""Cardinality": 1"#, &format!(r#""Cardinality": {value}"#))
    };
    let of = |value: &str| read(&cardinality(value)).classes[0].class.cardinality;
    assert_eq!(of("2147483647"), Cardinality::Unlimited);
    assert_eq!(of("2147483647.0"), Cardinality::Unlimited);
    assert_eq!(of("0"), Cardinality::Limited(0));
    assert_eq!(of("2e1"), Cardinality::Limited(2));
    assert_eq!(kind(&cardinality("2147483648")), ModuleInfoErrorKind::Range);
    assert_eq!(
        kind(&cardinality("-2147483649")),
        ModuleInfoErrorKind::Range
    );
    // In `i32` for the SDK, but no count of instances: a `Cardinality` has no negative.
    assert_eq!(kind(&cardinality("-1")), ModuleInfoErrorKind::Range);
    assert_eq!(kind(&cardinality("NaN")), ModuleInfoErrorKind::Range);
}

#[test]
fn a_class_id_is_32_hexadecimal_characters() {
    let full = module("", "", "");
    for bad in [
        "",
        "E831FF31",
        "ZZZZFF31F2D54301928EBBEE25697802",
        "E831FF31F2D54301928EBBEE256978021",
    ] {
        let text = full.replace(CID_A, bad);
        assert_eq!(kind(&text), ModuleInfoErrorKind::InvalidClassId, "{bad:?}");
    }
    assert_eq!(
        read(&full.replace(CID_A, &CID_A.to_lowercase())).classes[0]
            .class
            .id,
        id(CID_A)
    );
}

#[test]
fn a_class_without_a_vendor_has_the_factorys() {
    let text = module("", "", "").replace(r#""Vendor": "CV""#, r#""Vendor": """#);
    assert_eq!(read(&text).classes[0].class.vendor, "V");
}

#[test]
fn sub_categories_and_snapshots_are_optional_arrays() {
    let with_sub = module("", "", r#", "Sub Categories": ["Fx", "Reverb"]"#);
    assert!(
        read(&with_sub).classes[0]
            .class
            .sub_categories()
            .eq(["Fx", "Reverb"])
    );
    assert_eq!(
        kind(&module("", "", r#", "Sub Categories": "Fx""#)),
        ModuleInfoErrorKind::Type
    );
    assert_eq!(
        kind(&module("", "", r#", "Sub Categories": [1]"#)),
        ModuleInfoErrorKind::Type
    );
    assert_eq!(
        kind(&module("", "", r#", "Snapshots": {}"#)),
        ModuleInfoErrorKind::Type
    );
    assert_eq!(
        kind(&module("", "", r#", "Snapshots": [3]"#)),
        ModuleInfoErrorKind::Type
    );
}

#[test]
fn a_snapshot_has_a_path_and_a_nonzero_scale_and_no_other_key() {
    // :290-318: `Scale Factor` defaults to 1, a repeated key is not an error, an unknown one is.
    let snap = |body: &str| module("", "", &format!(r#", "Snapshots": [ {{ {body} }} ]"#));
    let got = read(&snap(r#""Path": "a.png""#));
    assert_eq!(got.classes[0].snapshots[0].scale_factor.get(), 1.0);
    let got = read(&snap(
        r#""Path": "a.png", "Path": "b.png", "Scale Factor": 1, "Scale Factor": 2"#,
    ));
    assert_eq!(got.classes[0].snapshots[0].path, "b.png");
    assert_eq!(got.classes[0].snapshots[0].scale_factor.get(), 2.0);
    assert_eq!(
        kind(&snap(r#""Scale Factor": 2"#)),
        ModuleInfoErrorKind::MissingKey
    );
    assert_eq!(
        kind(&snap(r#""Path": "", "Scale Factor": 2"#)),
        ModuleInfoErrorKind::MissingKey
    );
    assert_eq!(
        kind(&snap(r#""Path": "a.png", "Scale Factor": 0"#)),
        ModuleInfoErrorKind::MissingKey
    );
    assert_eq!(
        kind(&snap(r#""Path": "a.png", "Size": 1"#)),
        ModuleInfoErrorKind::UnexpectedKey
    );
    assert_eq!(kind(&snap(r#""Path": 1"#)), ModuleInfoErrorKind::Type);
    assert_eq!(
        kind(&snap(r#""Path": "a.png", "Scale Factor": "2""#)),
        ModuleInfoErrorKind::Type
    );
    assert_eq!(
        kind(&snap(r#""Path": "a.png", "Scale Factor": Infinity"#)),
        ModuleInfoErrorKind::Range
    );
    assert_eq!(
        kind(&snap(r#""Path": "a.png", "Scale Factor": NaN"#)),
        ModuleInfoErrorKind::Range
    );
}

#[test]
fn a_snapshot_with_a_negative_scale_is_skipped_and_counted_not_refused() {
    // The SDK accepts a negative `Scale Factor` (`:290-318` refuses only zero); a `ScaleFactor` cannot hold
    // it, so that snapshot is left out and the rest of the file is read.
    let snaps = |body: &str| module("", "", &format!(r#", "Snapshots": [ {body} ]"#));
    let got = read(&snaps(
        r#"{ "Path": "a.png", "Scale Factor": -2 }, { "Path": "b.png", "Scale Factor": 2 }, { "Path": "c.png", "Scale Factor": -0.5 }"#,
    ));
    let class = &got.classes[0];
    assert_eq!(class.skipped_snapshots, 2);
    assert_eq!(class.snapshots.len(), 1);
    assert_eq!(class.snapshots[0].path, "b.png");
    // A negative scale does not excuse the other rules: an unknown key and a missing path still refuse.
    assert_eq!(
        kind(&snaps(
            r#"{ "Path": "a.png", "Scale Factor": -1, "Size": 1 }"#
        )),
        ModuleInfoErrorKind::UnexpectedKey
    );
    assert_eq!(
        kind(&snaps(r#"{ "Path": "", "Scale Factor": -1 }"#)),
        ModuleInfoErrorKind::MissingKey
    );
    // The last of a repeated key counts, so a later positive scale keeps the snapshot.
    let got = read(&snaps(
        r#"{ "Path": "a.png", "Scale Factor": -1, "Scale Factor": 3 }"#,
    ));
    assert_eq!(got.classes[0].skipped_snapshots, 0);
    assert_eq!(got.classes[0].snapshots[0].scale_factor.get(), 3.0);
}

#[test]
fn a_compatibility_entry_needs_new_and_old_and_ignores_other_keys() {
    // :347-381.
    let compat = |body: &str| module(&format!(r#", "Compatibility": [ {{ {body} }} ]"#), "", "");
    let ok = compat(&format!(
        r#""New": "{CID_A}", "Old": ["{CID_OLD1}"], "Note": [1]"#
    ));
    let got = read(&ok);
    assert_eq!(got.compatibility[0].old_ids, [id(CID_OLD1)]);
    // A repeated `New` is not an error there: the last one counts.
    let twice = compat(&format!(
        r#""New": "{CID_OLD1}", "New": "{CID_A}", "Old": ["{CID_OLD2}"]"#
    ));
    assert_eq!(read(&twice).compatibility[0].new_id, id(CID_A));
    assert_eq!(
        kind(&compat(r#""Old": []"#)),
        ModuleInfoErrorKind::MissingKey
    );
    assert_eq!(
        kind(&compat(&format!(r#""New": "{CID_A}""#))),
        ModuleInfoErrorKind::MissingKey
    );
    assert_eq!(
        kind(&compat(&format!(r#""New": "{CID_A}", "Old": []"#))),
        ModuleInfoErrorKind::MissingKey
    );
    assert_eq!(
        kind(&compat(&format!(r#""New": "{CID_A}", "Old": "x""#))),
        ModuleInfoErrorKind::Type
    );
    assert_eq!(
        kind(&compat(&format!(r#""New": "{CID_A}", "Old": [1]"#))),
        ModuleInfoErrorKind::Type
    );
    assert_eq!(
        kind(&compat(&format!(r#""New": "nope", "Old": ["{CID_A}"]"#))),
        ModuleInfoErrorKind::InvalidClassId
    );
    assert_eq!(
        kind(&module(r#", "Compatibility": {}"#, "", "")),
        ModuleInfoErrorKind::Type
    );
    assert_eq!(
        kind(&module(r#", "Compatibility": [1]"#, "", "")),
        ModuleInfoErrorKind::Type
    );
}

#[test]
fn the_json5_the_sdk_reads_is_read_here() {
    // json.h:129-138 inside a whole module: comments, unquoted keys, single quotes, hexadecimal numbers,
    // a leading plus, trailing commas, a raw line break inside a string.
    let text = format!(
        "// a module\n{{\n  Name: 'M', /* the name */ Version: \"two\nlines\",\n  'Factory Info': {{ Vendor: 'V', URL: 'U', 'E-Mail': 'E', Flags: {{ Unicode: true, }}, }},\n  Classes: [ {{ CID: '{CID_A}', Category: 'x', Name: 'N', Vendor: 'v', Version: '1', SDKVersion: 's', 'Class Flags': 3.0, Cardinality: 5e0, }}, ],\n}}\n"
    );
    let info = read(&text);
    assert_eq!(info.version, "two\nlines");
    assert_eq!(info.classes[0].class.class_flags.bits(), 3);
    assert_eq!(info.classes[0].class.cardinality, Cardinality::Limited(5));
    assert_eq!(
        info.classes[0].class.category,
        Category::Other("x".to_owned())
    );
}

#[test]
fn text_that_is_not_json5_is_a_syntax_error_with_its_position() {
    for text in ["", "{", "{\"Name\": }", "[]x", "{\"Name\": \"a\\x\"}"] {
        assert_eq!(kind(text), ModuleInfoErrorKind::Syntax, "{text:?}");
    }
    let error = str::parse::<ModuleInfo>("{\n  \"Name\": \"M\",\n  \"Version\" 1\n}").unwrap_err();
    assert_eq!(error.kind(), ModuleInfoErrorKind::Syntax);
    assert_eq!((error.line(), error.column()), (3, 13));
    assert_eq!(error.offset(), 29);
    assert!(
        error.to_string().ends_with("at line 3, column 13"),
        "{error}"
    );
    // The top level must be an object (`parse`: `Unexpected`).
    assert_eq!(kind("[]"), ModuleInfoErrorKind::Type);
    assert_eq!(kind("3"), ModuleInfoErrorKind::Type);
}

#[test]
fn an_error_names_its_key_and_position() {
    let text = "{\n  \"Colour\": 1,\n}";
    let error = str::parse::<ModuleInfo>(text).unwrap_err();
    assert_eq!(error.kind(), ModuleInfoErrorKind::UnexpectedKey);
    assert_eq!(error.key(), Some("Colour"));
    assert_eq!((error.line(), error.column()), (2, 3));
    assert_eq!(&text[error.offset()..error.offset() + 8], "\"Colour\"");
    let error: Box<dyn std::error::Error> = Box::new(error);
    assert!(error.to_string().contains("\"Colour\""));
}

#[cfg(feature = "serde")]
#[test]
fn the_records_round_trip_through_serde() {
    let info = str::parse::<ModuleInfo>(&steinbergs_output()).unwrap();
    let json = serde_json::to_string(&info).unwrap();
    let back: ModuleInfo = serde_json::from_str(&json).unwrap();
    assert_eq!(back, info);
}

#[test]
fn a_scale_factor_is_finite_and_above_zero() {
    tutti_test_support::range_contract::check_range_contract(
        &tutti_test_support::range_contract::RangeContract {
            new: ScaleFactor::new,
            get: ScaleFactor::get,
            valid: &[1.0, 2.0, 0.5, f64::MIN_POSITIVE, f64::MAX],
            invalid: &[f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -0.0, -1.0],
        },
    );
    let two = ScaleFactor::new(2.0).unwrap();
    assert_eq!(f64::from(two), 2.0);
    // A snapshot, and so a `ModuleInfo`, always equals itself: no NaN can be in one.
    let snapshot = Snapshot::new(two, "a.png");
    assert_eq!(snapshot, snapshot.clone());
}

#[cfg(feature = "serde")]
#[test]
fn a_scale_factor_that_is_not_one_does_not_deserialize() {
    assert_eq!(
        serde_json::from_str::<ScaleFactor>("1.5").unwrap().get(),
        1.5
    );
    for bad in ["0", "-1", "0.0", "-2.5"] {
        assert!(serde_json::from_str::<ScaleFactor>(bad).is_err(), "{bad}");
    }
    let snapshot = r#"{"scale_factor": 0, "path": "a.png"}"#;
    assert!(serde_json::from_str::<Snapshot>(snapshot).is_err());
}

#[test]
fn repeated_old_arrays_append() {
    // `parseCompatibility` (:361-372): each `Old` array appends to the entry's list.
    let compat = format!(
        r#", "Compatibility": [ {{ "New": "{CID_A}", "Old": ["{CID_OLD1}"], "Old": ["{CID_OLD2}"] }} ]"#
    );
    let got = read(&module(&compat, "", ""));
    assert_eq!(got.compatibility[0].old_ids, [id(CID_OLD1), id(CID_OLD2)]);
}

#[test]
fn a_raw_tab_or_nul_in_a_string_is_a_syntax_error() {
    // json.h:685-691.
    for text in [
        module("", "", "").replace(r#""Name": "M""#, "\"Name\": \"M\tx\""),
        module("", "", "").replace(r#""Name": "M""#, "\"Name\": \"M\0x\""),
    ] {
        assert_eq!(kind(&text), ModuleInfoErrorKind::Syntax);
    }
    // An escaped tab is fine.
    let ok = module("", "", "").replace(r#""Name": "M""#, r#""Name": "M\tx""#);
    assert_eq!(read(&ok).name, "M\tx");
}

#[test]
fn the_crate_error_carries_the_parsers_with_its_position() {
    use std::error::Error as _;
    let error = str::parse::<ModuleInfo>("{\n  \"Colour\": 1,\n}").unwrap_err();
    let crate_error = tutti_vst3::Error::from(error.clone());
    assert_eq!(crate_error.kind(), tutti_vst3::ErrorKind::Malformed);
    assert_eq!(call_of(&crate_error), "read the module info");
    let source = crate_error
        .source()
        .unwrap()
        .downcast_ref::<moduleinfo::ModuleInfoError>()
        .unwrap();
    assert_eq!(source, &error);
    // `reason` is the fixed text, which `Display` carries before the key and the position.
    assert!(!error.reason().is_empty());
    assert!(error.to_string().starts_with(error.reason()), "{error}");
}

/// The call an error names: the text before the first colon of its reason.
fn call_of(error: &tutti_vst3::Error) -> &str {
    error
        .reason()
        .split_once(": ")
        .expect("a reason names its call")
        .0
}
