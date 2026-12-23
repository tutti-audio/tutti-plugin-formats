//! The attributes of a preset or program (`PresetAttributes`, `vstpresetkeys.h`): the `attributeId` of
//! [`program_info`](crate::PluginUnits::program_info) and the keys of a stream's attribute list.

/// `"PlugInName"` (`kPlugInName`).
pub const PLUG_IN_NAME: &str = "PlugInName";
/// `"PlugInCategory"` (`kPlugInCategory`).
pub const PLUG_IN_CATEGORY: &str = "PlugInCategory";
/// `"MusicalInstrument"` (`kInstrument`).
pub const INSTRUMENT: &str = "MusicalInstrument";
/// `"MusicalStyle"` (`kStyle`).
pub const STYLE: &str = "MusicalStyle";
/// `"MusicalCharacter"` (`kCharacter`).
pub const CHARACTER: &str = "MusicalCharacter";
/// `"StateType"` (`kStateType`).
pub const STATE_TYPE: &str = "StateType";
/// `"FilePathString"` (`kFilePathStringType`).
pub const FILE_PATH_STRING_TYPE: &str = "FilePathString";
/// `"Name"` (`kName`).
pub const NAME: &str = "Name";
/// `"FileName"` (`kFileName`).
pub const FILE_NAME: &str = "FileName";
