# Reference: module info

Only with the `moduleinfo` cargo feature.

## Module info

`moduleinfo.json`: what a bundle says of its classes without being loaded (`moduleinfo.h`,
`moduleinfoparser.cpp`; the portal's "Plugin Format").

The file is `Contents/Resources/moduleinfo.json` ([`bundle::module_info_path`](module_info_path)):
the same facts as the module's factory, plus the class snapshots and an optional list of compatible
classes. Parsing a `str` (`text.parse::<ModuleInfo>()`, [`FromStr`](ModuleInfo#impl-FromStr-for-ModuleInfo)) reads its text; reading the file is the app's. For a module you have open, [`Module::compatibility`] reads the file itself. A module with no such file has to be
loaded to learn its classes. The module is behind the opt-in `moduleinfo` feature.

### Using it

1. Read the file at [`bundle::module_info_path`](module_info_path) into a string. The
   binding does no file I/O here and does not limit the size: bound it as you read (16 MiB is far above any
   real file).
2. `text.parse::<ModuleInfo>()` gives a [`ModuleInfo`]: the module's name and version, the factory's information, its
   [`classes`](ModuleInfo::classes) and the [`compatibility`](ModuleInfo::compatibility) entries. A
   [`ModuleClass::class`] is a [`ClassInfo`] with [`InfoSource::ModuleInfo`], the record the factory would give
   ([`Factory::class_infos`]) without loading the module.
3. A file that is not valid is a [`ModuleInfoError`] naming the first fault, its key and its line and column.

### The reader

The file is JSON5, and the reader accepts what the SDK's own reader accepts (`json.h:129-138`): trailing
commas, comments, unquoted keys, single-quoted strings, hexadecimal numbers, `Infinity` and `NaN`, and a
raw line break inside a string. The records are read as the SDK parser reads them (`moduleinfoparser.cpp`):

- the top level needs `Name`, `Version`, `Factory Info` and `Classes`; `Compatibility` is optional; any other
  key is an error;
- `Factory Info` needs `Vendor`, `URL`, `E-Mail` and `Flags` and ignores any other key; `Flags` is an object
  of booleans named `Classes Discardable`, `Component Non Discardable` and `Unicode`, and any other name is an
  error;
- a class needs `CID`, `Category`, `Name`, `Vendor`, `Version`, `SDKVersion`, `Class Flags` (an unsigned
  integer) and `Cardinality` (a signed one); `Sub Categories` and `Snapshots` are optional; any other key is
  an error;
- a snapshot has a non-empty `Path` and a non-zero `Scale Factor` (1 when absent); any other key is an error;
- a `Compatibility` entry needs a `New` class id and a non-empty `Old` list and ignores any other key;
- in the top level, `Factory Info` and a class, a key the record reads may appear once: a repeat is an error.
  A snapshot or a `Compatibility` entry that repeats a key is read, not refused (the last `Path`, `Scale
  Factor` or `New` counts, and the `Old` lists add up); a name in `Flags` may repeat and a flag set once stays
  set; a key `Factory Info` ignores may repeat.

### Where the binding differs from the SDK parser

The binding reads a record into types and takes the SDK's reading wherever a type can hold it. Where the
type cannot, or the SDK's reading is a quirk of its own reader, it differs:

- **Integers.** `Class Flags` and `Cardinality` are read as the SDK reads them: `std::from_chars` on the
  number's text (`jsoncxx.h`, `Number::getInteger`), which stops at the first character that is not a digit.
  So `1.0`, `1.5` and `1e2` read as 1, hexadecimal `0x10` reads as 0, and `+3`, `.5`, `Infinity` and `NaN`
  are errors ([`ModuleInfoErrorKind::Range`]). The JSON5 reader itself accepts all of them as numbers, as the SDK's
  does; only the integer reading is the SDK's.
- **Class ids** that are not 32 hexadecimal characters are an error ([`ModuleInfoErrorKind::InvalidClassId`]): the
  SDK keeps the text, a [`ClassId`] cannot.
- **A negative `Cardinality`** is an error: [`Cardinality`] has no negative.
- **`Scale Factor`** is a [`ScaleFactor`]: finite and above zero. The SDK accepts a negative one, which a
  [`ScaleFactor`] cannot hold: that snapshot is skipped and counted in [`ModuleClass::skipped_snapshots`],
  and the rest of the file is read. Zero, a missing path, `NaN` and an infinity stay refusals (the SDK refuses
  zero and a missing path, and `stod` fails on `1e999`, as here).
- **A `Factory Info` that is not an object** is a type error; the SDK reports its keys as missing.
- **Reader.** A lone `/`, an empty unquoted key and an unterminated `/*` comment are errors here, and the
  SDK reads them; nesting deeper than 64 is an error here, and the SDK recurses without a bound.
- **Vendor.** A class's `Vendor` is the factory's when the class gives none, as for the classes of a loaded
  factory, so the record no longer says what the file says there.

The SDK's writer does not escape strings (`moduleinfocreator.cpp`, `JSON5Writer::string`): a name with a `"`
or a `\` produces a file the SDK's reader refuses, and so does this one.

### Untrusted input

A bundle is untrusted. [`Module::compatibility`] reads at most [`MAX_BLOB_LEN`] bytes, and a caller that reads the
file itself bounds it (16 MiB is far above any real one). Parsing holds the whole parsed tree in memory and does not limit the text it is given. Nesting is bounded
(64 levels): deeper text is a [`ModuleInfoErrorKind::Syntax`] error. A [`Snapshot::path`] is text from the file: it may
hold `..` or an absolute path, and a caller that opens it joins and checks it first.

### Examples

```
use tutti_vst3::InfoSource;
use tutti_vst3::{ModuleInfo, ModuleInfoError};

let text = r#"{
  "Name": "Synth",
  "Version": "1.0.0",
  "Factory Info": {
    "Vendor": "Acme",
    "URL": "https://acme.example",
    "E-Mail": "info@acme.example",
    "Flags": { "Unicode": true, "Classes Discardable": false, "Component Non Discardable": false, },
  },
  "Classes": [
    {
      "CID": "E831FF31F2D54301928EBBEE25697802",
      "Category": "Audio Module Class",
      "Name": "Synth",
      "Vendor": "Acme",
      "Version": "1.0.0",
      "SDKVersion": "VST 3.8.0",
      "Sub Categories": ["Instrument", "Synth"],
      "Class Flags": 1,
      "Cardinality": 2147483647,
      "Snapshots": [],
    },
  ],
}"#;
let info: ModuleInfo = text.parse()?;
assert_eq!(info.name, "Synth");
let class = &info.classes[0].class;
assert_eq!(class.name, "Synth");
assert_eq!(class.source, InfoSource::ModuleInfo);
assert!(class.sub_categories().eq(["Instrument", "Synth"]));
# Ok::<(), ModuleInfoError>(())
```
