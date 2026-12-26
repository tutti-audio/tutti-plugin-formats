//! The names of the facts a preset or program carries, such as its instrument and style.
//!
//! A preset browser uses them to filter sounds. Ask a plugin for one with
//! [`PluginUnits::program_info`](crate::PluginUnits::program_info). The values for three of them
//! are in [`musical_instrument`](crate::musical_instrument),
//! [`musical_style`](crate::musical_style) and [`musical_character`](crate::musical_character).
//!
//! # Examples
//!
//! What instrument is the first preset of the first list?
//!
//! ```
//! use tutti_vst3::{musical_instrument, preset_attribute};
//! # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
//! # use tutti_vst3::{Host, Module};
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let path = tutti_vst3_test_plugin::library_path();
//! # // The test plugin offers its optional interfaces only when a test asks for them.
//! # // SAFETY: the library is the test plugin of this workspace.
//! # let library = unsafe { libloading::Library::new(&path)? };
//! # // SAFETY: the symbol is an `extern "C" fn(u32)`.
//! # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
//! # set(tutti_vst3_test_plugin::extras::extra_ext::UNIT_INFO);
//! # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
//! # let module = Module::open(main, path)?;
//! # let factory = module.factory(main);
//! # let class = factory.class_infos()?.next().ok_or("no class")??;
//! # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
//! let units = plugin.units().ok_or("no units")?;
//! let list = units.program_lists().next().ok_or("no list")??;
//! let instrument = units.program_info(list.id, 0, preset_attribute::INSTRUMENT)?;
//! assert_eq!(instrument, musical_instrument::PIANO);
//! # Ok(())
//! # }
//! ```
//!
//! # Specification
//!
//! `PresetAttributes` (`vstpresetkeys.h`). The same names are the keys of a stream's attribute list
//! (see [`StateContext`](crate::StateContext)).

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
