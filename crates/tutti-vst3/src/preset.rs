//! The `.vstpreset` container (`public.sdk/source/vst/vstpresetfile.{h,cpp}`).

use std::io::{Read, Write};
use std::ops::Range;

use crate::error::{Call, Error, ErrorKind};
use crate::ext::state::MAX_BLOB_LEN;
use crate::id::ClassId;
use crate::stream::read_all;

const HEADER_ID: [u8; 4] = *b"VST3";
const LIST_ID: [u8; 4] = *b"List";
const COMPONENT_ID: [u8; 4] = *b"Comp";
const CONTROLLER_ID: [u8; 4] = *b"Cont";
const PROGRAM_DATA_ID: [u8; 4] = *b"Prog";
const META_INFO_ID: [u8; 4] = *b"Info";

/// `kFormatVersion`.
const VERSION: i32 = 1;
/// The header: its id, the version, the class id's 32 characters and the chunk list's offset.
const HEADER_LEN: usize = 4 + 4 + 32 + 8;
/// A chunk list entry: its id, the chunk's offset and its size.
const ENTRY_LEN: usize = 4 + 8 + 8;
/// `PresetFile::kMaxEntries`.
const MAX_ENTRIES: usize = 128;

/// A preset file (`.vstpreset`): a sound of one plugin that a user can save and share.
///
/// VST 3 hosts exchange presets in this format. [`read`](Self::read) reads one from any [`Read`]
/// and [`write`](Self::write) writes it to any [`Write`]. To get one from a plugin, or give one to
/// it, use [`PluginState`](crate::PluginState).
///
/// # Examples
///
/// Save a plugin's state as a preset, then load it:
///
/// ```
/// use tutti_vst3::{Host, Module, PresetFile};
/// use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// let module = Module::open(main, path)?;
/// let factory = module.factory(main);
/// let class = factory.class_infos()?.next().ok_or("no class")??;
/// let host = Host::new(main, "my host")?;
/// let mut plugin = factory.create_plugin(&host, &class.id)?;
///
/// // The plugin's state, into a preset.
/// let mut file = Vec::new(); // or a `std::fs::File`
/// plugin.state().save_preset()?.write(&mut file)?;
///
/// // A preset, into the plugin.
/// plugin.state().load_preset(&PresetFile::read(file.as_slice())?)?;
/// # Ok(())
/// # }
/// ```
///
/// # Which plugin it is for
///
/// A preset belongs to one plugin. [`class_id`](Self::class_id) is the class of its **processor**
/// (the [`ClassInfo::id`](crate::ClassInfo::id) the plugin was created from), never that of its
/// controller.
///
/// [`PluginState::load_preset`](crate::PluginState::load_preset) refuses another class's preset, as
/// the SDK's `PresetFile::loadPreset` does. Neither [`read`](Self::read) nor
/// [`PluginState::load_component`](crate::PluginState::load_component) compares it with a plugin.
///
/// # The file
///
/// The format is that of `public.sdk/source/vst/vstpresetfile.{h,cpp}`:
///
/// - a 48-byte header: `VST3`, the version, the class id as 32 hexadecimal characters and the
///   offset of the chunk list;
/// - the data of the chunks: `Comp`, `Cont`, `Prog` and `Info`;
/// - the chunk list: `List`, the number of entries, then each chunk's id, offset and size.
///
/// Numbers are little-endian, and offsets count from the start of the preset.
///
/// [`read`](Self::read) takes what the SDK's reader takes:
///
/// - any version number;
/// - chunks in any order, with gaps between them or overlapping;
/// - the first entry of an id: a later one is ignored;
/// - ids it does not know: ignored;
/// - the first 128 entries, whatever the list's count says;
/// - a list cut short, as long as it has one whole entry;
/// - bytes after the list.
///
/// It refuses two things that the SDK's reader lets through: a class id that is not 32 hexadecimal
/// characters, and a chunk it would return that does not lie inside the file.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PresetFile {
    /// The class id of the plugin's processor.
    pub class_id: ClassId,
    /// The `Comp` chunk: the component's state
    /// ([`save_component`](crate::PluginState::save_component)). A preset that holds only program
    /// data has none.
    pub component: Option<Vec<u8>>,
    /// The `Cont` chunk: the edit controller's own state
    /// ([`save_controller`](crate::PluginState::save_controller)).
    pub controller: Option<Vec<u8>>,
    /// The `Prog` chunk: the data of one program or unit.
    pub program_data: Option<PresetProgramData>,
    /// The `Info` chunk: the preset's attributes as XML, as the file has it. It is neither parsed
    /// nor checked.
    pub meta_info: Option<Vec<u8>>,
}

/// The data of one program or unit in a [`PresetFile`] (its `Prog` chunk).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetProgramData {
    /// A program list id or a unit id: the file does not say which, the plugin does. Compare it
    /// with [`ProgramListId::get`](crate::ProgramListId::get) or
    /// [`UnitId::get`](crate::UnitId::get).
    pub id: i32,
    /// What the plugin's `IProgramListData` or `IUnitData` wrote
    /// ([`Plugin::program_data`](crate::Plugin::program_data),
    /// [`Plugin::unit_data`](crate::Plugin::unit_data)).
    pub data: Vec<u8>,
}

impl PresetFile {
    /// Creates a preset for the processor class `class_id`, with no chunk.
    ///
    /// See [`read_class_id`](Self::read_class_id) for an example.
    #[must_use]
    pub fn new(class_id: ClassId) -> Self {
        Self {
            class_id,
            component: None,
            controller: None,
            program_data: None,
            meta_info: None,
        }
    }

    /// Returns which plugin a preset is for, from its first 48 bytes, and leaves the rest unread.
    ///
    /// Use it to sort many preset files by plugin. It does not look at the chunks, so a file it
    /// takes may still be one [`read`](Self::read) refuses.
    ///
    /// # Errors
    ///
    /// With "read a preset": [`ErrorKind::Malformed`] for fewer than 48 bytes, or bytes that do not
    /// start as a preset does, and [`ErrorKind::Io`] for `reader`.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{ClassId, PresetFile};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let class: ClassId = "000102030405060708090A0B0C0D0E0F".parse()?;
    /// let mut preset = PresetFile::new(class);
    /// preset.component = Some(b"state".to_vec());
    /// let mut file = Vec::new(); // or a `std::fs::File`
    /// preset.write(&mut file)?;
    /// assert_eq!(PresetFile::read_class_id(file.as_slice())?, class);
    /// # Ok(())
    /// # }
    /// ```
    pub fn read_class_id(mut reader: impl Read) -> Result<ClassId, Error> {
        let mut header = [0; HEADER_LEN];
        reader.read_exact(&mut header).map_err(|error| {
            if error.kind() == std::io::ErrorKind::UnexpectedEof {
                Error::malformed(Call::PresetRead, "the file is shorter than a preset header")
            } else {
                Error::with_source(Call::PresetRead, ErrorKind::Io, "the reader failed", error)
            }
        })?;
        Ok(Self::header(&header)?.0)
    }

    /// Reads a preset from `reader`, to its end.
    ///
    /// # Errors
    ///
    /// With "read a preset":
    ///
    /// - [`ErrorKind::Malformed`] for bytes that are not a preset (the reason says what is wrong);
    /// - [`ErrorKind::InvalidInput`] for more than [`MAX_BLOB_LEN`] bytes;
    /// - [`ErrorKind::Io`] or [`ErrorKind::Panicked`] for `reader`.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{ClassId, ErrorKind, PresetFile};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let class: ClassId = "000102030405060708090A0B0C0D0E0F".parse()?;
    /// let mut preset = PresetFile::new(class);
    /// preset.controller = Some(b"window".to_vec());
    /// let mut file = Vec::new();
    /// preset.write(&mut file)?;
    /// assert_eq!(PresetFile::read(file.as_slice())?, preset);
    ///
    /// let answer = PresetFile::read(&b"RIFF"[..]);
    /// assert_eq!(answer.unwrap_err().kind(), ErrorKind::Malformed);
    /// # Ok(())
    /// # }
    /// ```
    pub fn read(mut reader: impl Read) -> Result<Self, Error> {
        let reasons = (
            "the reader failed",
            "the reader panicked",
            "the preset is longer than MAX_BLOB_LEN",
        );
        let bytes = read_all(&mut reader, MAX_BLOB_LEN, Call::PresetRead, reasons)?;
        Self::parse(&bytes)
    }

    fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let bad = |what| Error::malformed(Call::PresetRead, what);

        let (class_id, list_offset) = Self::header(bytes)?;

        let past_end = || bad("the chunk list offset is past the end of the file");
        let mut list = usize::try_from(list_offset)
            .ok()
            .and_then(|at| bytes.get(at..))
            .ok_or_else(past_end)?;
        if take(&mut list).ok_or_else(past_end)? != LIST_ID {
            return Err(bad("there is no chunk list at the chunk list offset"));
        }
        let count = i32::from_le_bytes(take(&mut list).ok_or_else(past_end)?);
        let count = usize::try_from(count).unwrap_or(0).min(MAX_ENTRIES);
        let entries: Vec<Entry> = list
            .as_chunks::<ENTRY_LEN>()
            .0
            .iter()
            .take(count)
            .filter_map(|entry| Entry::parse(entry))
            .collect();
        if entries.is_empty() {
            return Err(bad("the chunk list holds no entry"));
        }

        let chunk = |id: [u8; 4]| -> Result<Option<&[u8]>, Error> {
            let Some(entry) = entries.iter().find(|entry| entry.id == id) else {
                return Ok(None);
            };
            let range = entry.range().map_err(bad)?;
            let data = bytes
                .get(range)
                .ok_or_else(|| bad("a chunk reaches past the end of the file"))?;
            Ok(Some(data))
        };
        let program_data = match chunk(PROGRAM_DATA_ID)? {
            None => None,
            Some(mut data) => {
                let id = take(&mut data)
                    .ok_or_else(|| bad("the program data chunk is shorter than its id"))?;
                Some(PresetProgramData {
                    id: i32::from_le_bytes(id),
                    data: data.to_vec(),
                })
            }
        };
        Ok(Self {
            class_id,
            component: chunk(COMPONENT_ID)?.map(<[u8]>::to_vec),
            controller: chunk(CONTROLLER_ID)?.map(<[u8]>::to_vec),
            program_data,
            meta_info: chunk(META_INFO_ID)?.map(<[u8]>::to_vec),
        })
    }

    /// The class id and the chunk list's offset of the header at the start of `bytes`.
    fn header(bytes: &[u8]) -> Result<(ClassId, i64), Error> {
        let bad = |what| Error::malformed(Call::PresetRead, what);
        let short = || bad("the file is shorter than a preset header");
        let mut header = bytes.get(..HEADER_LEN).ok_or_else(short)?;
        if take(&mut header).ok_or_else(short)? != HEADER_ID {
            return Err(bad("the file does not start with 'VST3'"));
        }
        // The version: the SDK's reader takes any.
        take::<4>(&mut header).ok_or_else(short)?;
        let class_id = std::str::from_utf8(&take::<32>(&mut header).ok_or_else(short)?)
            .ok()
            .and_then(|text| text.parse().ok())
            .ok_or_else(|| bad("the class id is not 32 hexadecimal characters"))?;
        let list_offset = i64::from_le_bytes(take(&mut header).ok_or_else(short)?);
        if list_offset <= 0 {
            return Err(bad("the chunk list offset is zero or negative"));
        }
        Ok((class_id, list_offset))
    }

    /// Writes the preset to `out`.
    ///
    /// The chunks that are `Some` are written in the order `Prog`, `Comp`, `Cont`, `Info`, between
    /// the header and the chunk list. An empty chunk is written as a chunk of no bytes.
    ///
    /// # Errors
    ///
    /// With "write a preset": [`ErrorKind::InvalidInput`], with nothing written, for a preset with
    /// no chunk (no reader takes it), and [`ErrorKind::Io`] for `out`, which may then have part of
    /// the preset.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{ClassId, ErrorKind, PresetFile};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let class: ClassId = "000102030405060708090A0B0C0D0E0F".parse()?;
    /// let mut file = Vec::new();
    /// // A preset with no chunk is not written.
    /// let answer = PresetFile::new(class).write(&mut file);
    /// assert_eq!(answer.unwrap_err().kind(), ErrorKind::InvalidInput);
    /// assert!(file.is_empty());
    /// # Ok(())
    /// # }
    /// ```
    pub fn write(&self, mut out: impl Write) -> Result<(), Error> {
        let program_id = self.program_data.as_ref().map(|p| p.id.to_le_bytes());
        // Each chunk as its id and the two parts of its data; only `Prog` has a first part.
        let chunks: Vec<([u8; 4], &[u8], &[u8])> = [
            self.program_data
                .as_ref()
                .zip(program_id.as_ref())
                .map(|(p, id)| (PROGRAM_DATA_ID, id.as_slice(), p.data.as_slice())),
            self.component
                .as_deref()
                .map(|d| (COMPONENT_ID, &[][..], d)),
            self.controller
                .as_deref()
                .map(|d| (CONTROLLER_ID, &[][..], d)),
            self.meta_info
                .as_deref()
                .map(|d| (META_INFO_ID, &[][..], d)),
        ]
        .into_iter()
        .flatten()
        .collect();
        if chunks.is_empty() {
            return Err(Error::new(
                Call::PresetWrite,
                ErrorKind::InvalidInput,
                "the preset has no chunk",
            ));
        }

        let mut list = Vec::with_capacity(8 + chunks.len() * ENTRY_LEN);
        list.extend(LIST_ID);
        // At most four.
        list.extend((chunks.len() as i32).to_le_bytes());
        let mut offset = HEADER_LEN as u64;
        for (id, first, rest) in &chunks {
            let size = (first.len() + rest.len()) as u64;
            list.extend(*id);
            list.extend(offset.to_le_bytes());
            list.extend(size.to_le_bytes());
            offset += size;
        }

        let mut header = Vec::with_capacity(HEADER_LEN);
        header.extend(HEADER_ID);
        header.extend(VERSION.to_le_bytes());
        header.extend(self.class_id.to_string().into_bytes());
        header.extend(offset.to_le_bytes());

        let failed = |error| {
            Error::with_source(Call::PresetWrite, ErrorKind::Io, "the writer failed", error)
        };
        out.write_all(&header).map_err(failed)?;
        for (_, first, rest) in chunks {
            out.write_all(first).map_err(failed)?;
            out.write_all(rest).map_err(failed)?;
        }
        out.write_all(&list).map_err(failed)
    }
}

/// The next `N` bytes of `bytes`, if it holds them.
fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let (head, tail) = bytes.split_first_chunk()?;
    *bytes = tail;
    Some(*head)
}

struct Entry {
    id: [u8; 4],
    offset: i64,
    size: i64,
}

impl Entry {
    fn parse(mut bytes: &[u8]) -> Option<Self> {
        Some(Self {
            id: take(&mut bytes)?,
            offset: i64::from_le_bytes(take(&mut bytes)?),
            size: i64::from_le_bytes(take(&mut bytes)?),
        })
    }

    /// The bytes of the file the chunk says it takes, or why it cannot take them.
    fn range(&self) -> Result<Range<usize>, &'static str> {
        let (Ok(offset), Ok(size)) = (u64::try_from(self.offset), u64::try_from(self.size)) else {
            return Err("a chunk's offset or size is negative");
        };
        // Both are at most `i64::MAX`, so the sum fits.
        match (usize::try_from(offset), usize::try_from(offset + size)) {
            (Ok(start), Ok(end)) => Ok(start..end),
            _ => Err("a chunk reaches past the end of the file"),
        }
    }
}
