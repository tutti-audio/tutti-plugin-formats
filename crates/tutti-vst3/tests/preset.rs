//! `PresetFile` against the layout in `vstpresetfile.h`: every expected and every hostile file is built here
//! by hand, never by the writer under test.

use std::io::{self, Read, Write};

use tutti_vst3::{ClassId, ErrorKind, MAX_BLOB_LEN, PresetFile, PresetProgramData};

const CLASS: &[u8; 32] = b"E831FF31F2D54301928EBBEE25697802";

fn class() -> ClassId {
    ClassId::from_be_bytes(0xE831FF31_F2D54301_928EBBEE_25697802_u128.to_be_bytes())
}

/// The 48-byte header: `VST3`, version 1, the class id's characters, the list offset.
fn header(list_offset: i64) -> Vec<u8> {
    let mut out = b"VST3\x01\0\0\0".to_vec();
    out.extend_from_slice(CLASS);
    out.extend_from_slice(&list_offset.to_le_bytes());
    out
}

/// A file with `data` after the header, then the list with `count` as its count and `entries` after it.
fn file(data: &[u8], count: i32, entries: &[(&[u8; 4], i64, i64)]) -> Vec<u8> {
    let mut out = header(48 + data.len() as i64);
    out.extend_from_slice(data);
    out.extend_from_slice(b"List");
    out.extend_from_slice(&count.to_le_bytes());
    for (id, offset, size) in entries {
        out.extend_from_slice(*id);
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
    }
    out
}

fn read(bytes: &[u8]) -> Result<PresetFile, tutti_vst3::Error> {
    PresetFile::read(&mut &bytes[..])
}

/// A file with all four chunks, byte by byte.
#[rustfmt::skip]
const WHOLE: &[u8] = &[
    // header: 'VST3', version 1
    b'V', b'S', b'T', b'3', 1, 0, 0, 0,
    // the class id's 32 characters
    b'E', b'8', b'3', b'1', b'F', b'F', b'3', b'1', b'F', b'2', b'D', b'5', b'4', b'3', b'0', b'1',
    b'9', b'2', b'8', b'E', b'B', b'B', b'E', b'E', b'2', b'5', b'6', b'9', b'7', b'8', b'0', b'2',
    // the list is at 63
    63, 0, 0, 0, 0, 0, 0, 0,
    // 48: Prog: the id 0x01020304, then two bytes
    4, 3, 2, 1, 0xAA, 0xBB,
    // 54: Comp
    1, 2, 3,
    // 57: Cont
    4, 5,
    // 59: Info
    b'<', b'x', b'/', b'>',
    // 63: the list, four entries
    b'L', b'i', b's', b't', 4, 0, 0, 0,
    b'P', b'r', b'o', b'g', 48, 0, 0, 0, 0, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
    b'C', b'o', b'm', b'p', 54, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0,
    b'C', b'o', b'n', b't', 57, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0,
    b'I', b'n', b'f', b'o', 59, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0,
];

fn whole() -> PresetFile {
    let mut preset = PresetFile::new(class());
    preset.program_data = Some(PresetProgramData {
        id: 0x0102_0304,
        data: vec![0xAA, 0xBB],
    });
    preset.component = Some(vec![1, 2, 3]);
    preset.controller = Some(vec![4, 5]);
    preset.meta_info = Some(b"<x/>".to_vec());
    preset
}

#[test]
fn a_file_built_by_hand_is_read() {
    assert_eq!(read(WHOLE).unwrap(), whole());
}

#[test]
fn the_writer_writes_the_layout() {
    let mut out = Vec::new();
    whole().write(&mut out).unwrap();
    assert_eq!(out, WHOLE);
}

#[test]
fn absent_and_empty_chunks_differ() {
    let mut preset = PresetFile::new(class());
    preset.component = Some(Vec::new());
    let expected = file(&[], 1, &[(b"Comp", 48, 0)]);
    let mut out = Vec::new();
    preset.write(&mut out).unwrap();
    assert_eq!(out, expected);
    assert_eq!(read(&expected).unwrap(), preset);
}

#[test]
fn a_preset_with_no_chunk_is_not_written() {
    let mut out = Vec::new();
    let error = PresetFile::new(class()).write(&mut out).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert_eq!(error.reason(), "write a preset: the preset has no chunk");
    assert!(out.is_empty());
}

#[track_caller]
fn refused(bytes: &[u8], what: &str) {
    let error = read(bytes).expect_err(what);
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert_eq!(error.reason(), format!("read a preset: {what}"));
}

#[test]
fn a_bad_header_is_named() {
    let short = "the file is shorter than a preset header";
    refused(&[], short);
    refused(&WHOLE[..47], short);

    let mut bytes = WHOLE.to_vec();
    bytes[3] = b'2';
    refused(&bytes, "the file does not start with 'VST3'");

    for wrong in [b'G', 0, 0xFF] {
        let mut bytes = WHOLE.to_vec();
        bytes[9] = wrong;
        refused(&bytes, "the class id is not 32 hexadecimal characters");
    }
}

/// The header alone answers for the class: the chunks behind it are not read.
#[test]
fn the_class_id_is_read_from_the_header_alone() {
    let mut rest = WHOLE;
    assert_eq!(PresetFile::read_class_id(&mut rest).unwrap(), class());
    assert_eq!(rest, &WHOLE[48..], "no more than the header was read");
    assert_eq!(PresetFile::read_class_id(&WHOLE[..48]).unwrap(), class());

    for (bytes, what) in [
        (&WHOLE[..47], "the file is shorter than a preset header"),
        (&[b'x'; 48][..], "the file does not start with 'VST3'"),
    ] {
        let error = PresetFile::read_class_id(bytes).expect_err(what);
        assert_eq!(error.kind(), ErrorKind::Malformed);
        assert_eq!(error.reason(), format!("read a preset: {what}"));
    }
}

#[test]
fn the_class_id_is_read_in_either_case() {
    let mut bytes = WHOLE.to_vec();
    bytes[8..40].make_ascii_lowercase();
    assert_eq!(read(&bytes).unwrap().class_id, class());
}

/// `PresetFile::readChunkList` reads the version and does not look at it.
#[test]
fn any_version_is_read() {
    let mut bytes = WHOLE.to_vec();
    bytes[4..8].copy_from_slice(&7i32.to_le_bytes());
    assert_eq!(read(&bytes).unwrap(), whole());
}

#[test]
fn a_bad_list_offset_is_named() {
    let at = |offset: i64| {
        let mut bytes = WHOLE.to_vec();
        bytes[40..48].copy_from_slice(&offset.to_le_bytes());
        bytes
    };
    for offset in [0, -1, i64::MIN] {
        refused(&at(offset), "the chunk list offset is zero or negative");
    }
    for offset in [WHOLE.len() as i64, WHOLE.len() as i64 - 3, i64::MAX] {
        refused(
            &at(offset),
            "the chunk list offset is past the end of the file",
        );
    }
    refused(&at(48), "there is no chunk list at the chunk list offset");
}

#[test]
fn a_bad_chunk_range_is_named() {
    let negative = "a chunk's offset or size is negative";
    let past = "a chunk reaches past the end of the file";
    for (offset, size, what) in [
        (-1, 0, negative),
        (48, -1, negative),
        (i64::MIN, i64::MIN, negative),
        (i64::MAX, i64::MAX, past),
        (i64::MAX, 1, past),
        (48, i64::MAX, past),
        (48, 1000, past),
        (1000, 0, past),
    ] {
        refused(&file(&[1], 1, &[(b"Comp", offset, size)]), what);
    }
    refused(
        &file(&[1, 2, 3], 1, &[(b"Prog", 48, 3)]),
        "the program data chunk is shorter than its id",
    );
}

#[test]
fn a_list_with_no_whole_entry_is_refused() {
    let none = "the chunk list holds no entry";
    for count in [0, -1, i32::MIN] {
        refused(&file(&[1], count, &[(b"Comp", 48, 1)]), none);
    }
    // A huge count and nothing behind it.
    refused(&file(&[], i32::MAX, &[]), none);
    let mut cut = file(&[1], 1, &[(b"Comp", 48, 1)]);
    cut.pop();
    refused(&cut, none);
}

/// The SDK stops at the first entry it cannot read and keeps those it has.
#[test]
fn a_list_cut_short_keeps_its_whole_entries() {
    let mut bytes = file(&[1, 2], i32::MAX, &[(b"Comp", 48, 1), (b"Cont", 49, 1)]);
    bytes.pop();
    let preset = read(&bytes).unwrap();
    assert_eq!(preset.component, Some(vec![1]));
    assert_eq!(preset.controller, None);
}

/// `kMaxEntries`.
#[test]
fn entries_past_128_are_not_read() {
    let mut entries = vec![(b"Zzzz", 48, 0); 127];
    entries.push((b"Comp", 48, 1));
    entries.push((b"Cont", 48, 1));
    let preset = read(&file(&[9], 129, &entries)).unwrap();
    assert_eq!(preset.component, Some(vec![9]));
    assert_eq!(preset.controller, None);
}

/// `getEntry` answers the first entry of an id; unknown ids are never looked up.
#[test]
fn unknown_repeated_and_overlapping_chunks_are_read_as_the_sdk_reads_them() {
    let bytes = file(
        &[1, 2, 3],
        4,
        &[
            // Unknown, and nowhere in the file.
            (b"Zzzz", -5, i64::MAX),
            (b"Comp", 48, 3),
            // A repeat, also nowhere in the file.
            (b"Comp", 1000, 1),
            // Inside `Comp`.
            (b"Cont", 49, 2),
        ],
    );
    let preset = read(&bytes).unwrap();
    assert_eq!(preset.component, Some(vec![1, 2, 3]));
    assert_eq!(preset.controller, Some(vec![2, 3]));
}

#[test]
fn bytes_after_the_list_are_ignored() {
    let mut bytes = WHOLE.to_vec();
    bytes.extend_from_slice(b"more");
    assert_eq!(read(&bytes).unwrap(), whole());
}

struct Broken;

impl Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("broken"))
    }
}

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("broken"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_failing_reader_or_writer_is_an_io_error() {
    let error = PresetFile::read(&mut Broken).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    let error = whole().write(&mut Broken).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
}

#[test]
fn an_endless_reader_is_stopped_at_the_limit() {
    let error = PresetFile::read(&mut io::repeat(0).take(MAX_BLOB_LEN as u64 + 1)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
}

/// A linear congruential generator (Knuth's MMIX constants), for a repeatable run.
struct Prng(u64);

impl Prng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as usize) % n
    }
}

#[test]
fn mutated_files_never_panic() {
    // Values that sit on the edges of the reader's sums and bounds.
    const EDGES: [i64; 8] = [-1, 0, 1, 47, 48, i64::MAX, i64::MIN, u32::MAX as i64];
    let mut prng = Prng(0x5EED);
    let (mut read_ok, mut read_err) = (0, 0);
    for _ in 0..20_000 {
        let mut bytes = WHOLE.to_vec();
        for _ in 0..1 + prng.below(4) {
            match prng.below(4) {
                0 if !bytes.is_empty() => {
                    let at = prng.below(bytes.len());
                    bytes[at] = prng.below(256) as u8;
                }
                1 if bytes.len() >= 8 => {
                    let at = prng.below(bytes.len() - 7);
                    let value = EDGES[prng.below(EDGES.len())];
                    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
                }
                2 => bytes.truncate(prng.below(bytes.len() + 1)),
                _ => bytes.push(prng.below(256) as u8),
            }
        }
        match read(&bytes) {
            Ok(_) => read_ok += 1,
            Err(_) => read_err += 1,
        }
    }
    // The mutations reach both sides.
    assert!(read_ok > 1000 && read_err > 1000, "{read_ok} {read_err}");
}
