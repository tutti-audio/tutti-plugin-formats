//! Where VST 3 plugins live: the bundle extension and the folders a host searches (the portal's "Plugin
//! Locations").
//!
//! [`search_paths`] is a pure function of a [`SearchEnv`], the values a host would read from the process: the
//! OS, the home and application-data folders and the host's own folder. A test builds the environment of any
//! OS on any host, and an app that wants the real one calls [`SearchEnv::from_process`].
//!
//! # Using it
//!
//! 1. Build a [`SearchEnv`]: [`SearchEnv::from_process`] reads this process's, or a struct literal names any OS's.
//! 2. [`search_paths`] gives the [`SearchPath`] folders in the order the host scans them. It reads no folder.
//! 3. The app walks each folder, recursively, for entries that end in [`BUNDLE_EXTENSION`] and opens a bundle with
//!    [`Module::open`](crate::module::Module::open) (the binary inside it is
//!    [`bundle::module_binary`](crate::module::bundle::module_binary)). The first plugin found for a class id
//!    wins (the portal's rule), so a later folder's copy of it is not used.
//!
//! # Order and numbers
//!
//! The list is the portal's: its folders in the order it numbers them, which is the order a host scans them
//! ("The host should scan, at first, higher level of priority. First found plug-in (for a given Processor UID)
//! has to be used."). Each folder has a [`Level`], and its [`index`](SearchPath::index) is **the portal's
//! number for it**: 1-based and counted over the whole list of its OS, not restarting at each level (Linux's
//! global folders are 2 to 5), so a folder left out for an unset
//! variable leaves a gap and the others keep their numbers:
//!
//! | # | macOS | Windows | Linux |
//! |---|---|---|---|
//! | 1 | User `~/Library/Audio/Plug-ins/VST3` | User `%LOCALAPPDATA%/Programs/Common/VST3` | User `~/.vst3` |
//! | 2 | Global `/Library/Audio/Plug-ins/VST3` | Global `%COMMONPROGRAMFILES%/VST3` | Global `/usr/lib64/vst3` |
//! | 3 | Global `/Network/Library/Audio/Plug-ins/VST3` | Application `$APPFOLDER/VST3` | Global `/usr/lib/vst3` |
//! | 4 | Application `$APPFOLDER/Contents/VST3` | | Global `/usr/local/lib64/vst3` |
//! | 5 | | | Global `/usr/local/lib/vst3` |
//! | 6 | | | Application `$APPFOLDER/vst3` |
//!
//! The binding follows the portal, not the SDK's sample host, which scans fewer folders on Linux
//! (`module_linux.cpp:263-293`). The Windows `Program Files (x86)` folder, for 32-bit plugins, is left out:
//! the binding loads none. No environment variable defines a VST 3 folder, so none is read.
//!
//! A path is built with the separator of [`SearchEnv::os`] (`/` for Linux and macOS, `\` for Windows), not of
//! the host the code runs on, so the table of an OS is the same on every host.
//!
//! # Examples
//!
//! ```
//! use std::path::PathBuf;
//! use tutti_vst3::search::{Level, Os, SearchEnv, search_paths};
//!
//! let mut env = SearchEnv::default();
//! env.os = Os::Linux;
//! env.home = Some(PathBuf::from("/home/ada"));
//!
//! // Five folders: `$APPFOLDER` is unset, so the sixth is left out.
//! let paths = search_paths(&env);
//! assert_eq!(paths.len(), 5);
//! assert_eq!((paths[0].group, paths[0].index), (Level::User, 1));
//! assert_eq!((paths[4].group, paths[4].index), (Level::Global, 5));
//! ```

use std::path::PathBuf;

/// The extension of a VST 3 bundle, without the dot (the portal's "Plugin Format").
pub const BUNDLE_EXTENSION: &str = "vst3";

/// The OS whose conventions a search follows: the folders, the path separator and what an absolute path looks
/// like.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Os {
    /// Linux, and any other Unix without a table of its own.
    Linux,
    /// Windows.
    Windows,
    /// macOS.
    MacOs,
}

impl Os {
    /// The OS this build runs on: [`Os::Windows`] and [`Os::MacOs`] by `target_os`, [`Os::Linux`] for
    /// every other target.
    #[must_use]
    pub const fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        }
    }
}

/// The values a search of the portal's folders reads: a plain record a test fills in for any OS.
///
/// A folder whose variable is `None` is left out, never guessed. A value that is empty or not an absolute path
/// of [`os`](Self::os) is left out too: a search folder is never relative to the working directory.
///
/// The record is `#[non_exhaustive]`: it is built with [`default`](Self::default) or
/// [`from_process`](Self::from_process) and the `with_*` setters, so a variable a later VST 3 release adds is
/// not a breaking change of this crate.
///
/// # Examples
///
/// ```
/// use tutti_vst3::search::{Os, SearchEnv};
///
/// let env = SearchEnv::default().with_os(Os::Windows).with_local_app_data("C:\\Users\\me\\AppData\\Local");
/// assert_eq!(env.app_dir, None);
/// assert!(env.local_app_data.is_some());
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SearchEnv {
    /// The OS whose table is used.
    pub os: Os,
    /// The user's home folder (`$HOME`): Linux and macOS.
    pub home: Option<PathBuf>,
    /// `%LOCALAPPDATA%`: Windows.
    pub local_app_data: Option<PathBuf>,
    /// `%COMMONPROGRAMFILES%`: Windows.
    pub common_program_files: Option<PathBuf>,
    /// `$APPFOLDER`: the folder the host application is in, which the portal's last (application) folder is
    /// relative to. On macOS it is the application bundle.
    pub app_dir: Option<PathBuf>,
}

impl Default for SearchEnv {
    /// The current OS ([`Os::current`]) with no variable set.
    fn default() -> Self {
        SearchEnv {
            os: Os::current(),
            home: None,
            local_app_data: None,
            common_program_files: None,
            app_dir: None,
        }
    }
}

impl SearchEnv {
    /// With this OS, whose table is used.
    #[must_use]
    pub fn with_os(mut self, os: Os) -> Self {
        self.os = os;
        self
    }

    /// With this home folder (`$HOME`).
    #[must_use]
    pub fn with_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.home = Some(home.into());
        self
    }

    /// With this `%LOCALAPPDATA%`.
    #[must_use]
    pub fn with_local_app_data(mut self, path: impl Into<PathBuf>) -> Self {
        self.local_app_data = Some(path.into());
        self
    }

    /// With this `%COMMONPROGRAMFILES%`.
    #[must_use]
    pub fn with_common_program_files(mut self, path: impl Into<PathBuf>) -> Self {
        self.common_program_files = Some(path.into());
        self
    }

    /// With this `$APPFOLDER`, the folder the host application is in.
    #[must_use]
    pub fn with_app_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.app_dir = Some(path.into());
        self
    }

    /// The environment of this process: [`Os::current`].
    ///
    /// The folders come from the OS's own lookup, which holds when a variable is unset or overridden:
    ///
    /// - `home`: `std::env::home_dir` (Rust 1.100's docs: on Unix `HOME`, then the passwd entry; on Windows
    ///   `USERPROFILE`, then `GetUserProfileDirectory`; never `HOME` on Windows).
    /// - `local_app_data` (Windows only, `None` elsewhere): the `FOLDERID_LocalAppData` known folder, else
    ///   `LOCALAPPDATA`.
    /// - `common_program_files` (Windows only, `None` elsewhere): the `FOLDERID_ProgramFilesCommon` known folder,
    ///   else `COMMONPROGRAMFILES`.
    /// - `app_dir`: from the running executable: its folder, and on macOS the enclosing `.app` bundle, or `None`
    ///   when the executable is not in one.
    ///
    /// # Examples
    ///
    /// ```
    /// let env = tutti_vst3::search::SearchEnv::from_process();
    /// assert_eq!(env.os, tutti_vst3::search::Os::current());
    /// ```
    #[must_use]
    pub fn from_process() -> SearchEnv {
        let var = |name: &str| std::env::var_os(name);
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
        // macOS: the `Foo.app` the executable is in (`Foo.app/Contents/MacOS/foo`), the folder the portal's
        // `Contents/VST3` is in; an executable outside a bundle has no such folder.
        let app_dir = match Os::current() {
            Os::MacOs => exe_dir.as_deref().and_then(|dir| {
                dir.ancestors()
                    .find(|a| a.extension().is_some_and(|e| e == "app"))
                    .map(std::path::Path::to_path_buf)
            }),
            _ => exe_dir,
        };
        SearchEnv {
            os: Os::current(),
            home: std::env::home_dir(),
            local_app_data: known_local_app_data().or_else(|| {
                cfg!(windows)
                    .then(|| var("LOCALAPPDATA").map(PathBuf::from))
                    .flatten()
            }),
            common_program_files: known_common_program_files().or_else(|| {
                cfg!(windows)
                    .then(|| var("COMMONPROGRAMFILES").map(PathBuf::from))
                    .flatten()
            }),
            app_dir,
        }
    }
}

/// The Windows Common Program Files folder (`FOLDERID_ProgramFilesCommon`); `None` off Windows.
#[cfg(windows)]
fn known_common_program_files() -> Option<PathBuf> {
    known_folders::get_known_folder_path(known_folders::KnownFolder::ProgramFilesCommon)
}

#[cfg(not(windows))]
fn known_common_program_files() -> Option<PathBuf> {
    None
}

/// The Windows Local AppData folder (`FOLDERID_LocalAppData`); `None` off Windows.
#[cfg(windows)]
fn known_local_app_data() -> Option<PathBuf> {
    known_folders::get_known_folder_path(known_folders::KnownFolder::LocalAppData)
}

#[cfg(not(windows))]
fn known_local_app_data() -> Option<PathBuf> {
    None
}

/// How widely a search folder is shared: the portal's three levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Level {
    /// The user's folder.
    User,
    /// A folder every user of the machine shares.
    Global,
    /// A folder of the host application.
    Application,
}

/// One folder to search, with where it ranks.
///
/// # Examples
///
/// ```
/// use tutti_vst3::search::{Level, SearchPath};
///
/// let p = SearchPath::new("/usr/lib/vst3", Level::Global, 3);
/// assert_eq!(p.index, 3);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SearchPath {
    /// The folder.
    pub path: PathBuf,
    /// Its level.
    pub group: Level,
    /// The portal's number for the folder: counted from 1 over its OS's whole list (not per level), so a folder
    /// left out for an unset variable leaves a gap. Smaller is earlier.
    pub index: u16,
}

impl SearchPath {
    /// A search folder.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>, group: Level, index: u16) -> SearchPath {
        SearchPath {
            path: path.into(),
            group,
            index,
        }
    }
}

/// The folders to search for VST 3 bundles, in the portal's order (see the [module docs](crate::search#order-and-numbers)).
///
/// Each folder is to be searched recursively for bundles ending in [`BUNDLE_EXTENSION`]. The result is a
/// function of `env` alone: no folder is read.
///
/// # Examples
///
/// ```
/// use std::path::PathBuf;
/// use tutti_vst3::search::{Level, Os, SearchEnv, search_paths};
///
/// let mut env = SearchEnv::default();
/// env.os = Os::MacOs;
/// env.home = Some(PathBuf::from("/Users/ada"));
///
/// let paths = search_paths(&env);
/// // The three folders that need no variable are there; the home folder is number 1.
/// assert_eq!(paths.iter().map(|p| p.index).collect::<Vec<_>>(), [1, 2, 3]);
/// assert_eq!(paths[2].group, Level::Global);
/// ```
#[must_use]
pub fn search_paths(env: &SearchEnv) -> Vec<SearchPath> {
    let os = env.os;
    let under = |base: &Option<PathBuf>, parts: &[&str]| {
        base.as_deref()
            .filter(|b| is_absolute(os, b))
            .map(|b| join_in(os, b, parts))
    };
    let fixed = |path: &str| Some(PathBuf::from(path));
    // The portal's rows, in its numbering: (level, folder).
    let rows: Vec<(Level, Option<PathBuf>)> = match os {
        Os::MacOs => vec![
            (
                Level::User,
                under(&env.home, &["Library", "Audio", "Plug-ins", "VST3"]),
            ),
            (Level::Global, fixed("/Library/Audio/Plug-ins/VST3")),
            (Level::Global, fixed("/Network/Library/Audio/Plug-ins/VST3")),
            (
                Level::Application,
                under(&env.app_dir, &["Contents", "VST3"]),
            ),
        ],
        Os::Windows => vec![
            (
                Level::User,
                under(&env.local_app_data, &["Programs", "Common", "VST3"]),
            ),
            (Level::Global, under(&env.common_program_files, &["VST3"])),
            (Level::Application, under(&env.app_dir, &["VST3"])),
        ],
        Os::Linux => vec![
            (Level::User, under(&env.home, &[".vst3"])),
            (Level::Global, fixed("/usr/lib64/vst3")),
            (Level::Global, fixed("/usr/lib/vst3")),
            (Level::Global, fixed("/usr/local/lib64/vst3")),
            (Level::Global, fixed("/usr/local/lib/vst3")),
            (Level::Application, under(&env.app_dir, &["vst3"])),
        ],
    };
    rows.into_iter()
        .zip(1u16..)
        .filter_map(|((level, path), number)| path.map(|path| SearchPath::new(path, level, number)))
        .collect()
}

/// `base` with each of `parts` after it, separated by `os`'s separator (`\` on Windows, `/` elsewhere) whatever
/// host this runs on.
pub(crate) fn join_in(os: Os, base: &std::path::Path, parts: &[&str]) -> PathBuf {
    let separator = if os == Os::Windows { "\\" } else { "/" };
    let mut text = base.as_os_str().to_os_string();
    for part in parts {
        let ends_in_separator = {
            let lossy = text.to_string_lossy();
            lossy.ends_with('/') || (os == Os::Windows && lossy.ends_with('\\'))
        };
        if !ends_in_separator {
            text.push(separator);
        }
        text.push(part);
    }
    PathBuf::from(text)
}

/// The last component of `path` without its extension, split by `os`'s separators whatever host this runs on:
/// `Synth` for `/x/Synth.vst3` and for `C:\x\Synth.vst3` (as Windows).
pub(crate) fn stem_in(os: Os, path: &std::path::Path) -> Option<String> {
    let text = path.to_str()?;
    let is_separator = |c: char| c == '/' || (os == Os::Windows && c == '\\');
    let name = text
        .trim_end_matches(is_separator)
        .rsplit(is_separator)
        .next()?;
    let stem = match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    };
    (!stem.is_empty()).then(|| stem.to_owned())
}

/// Whether `path` is absolute by `os`'s rules, whatever host this runs on: a leading `/` on Linux and macOS;
/// on Windows a drive letter, a colon and a separator (`C:\`, `C:/`) or a UNC prefix (`\\`).
fn is_absolute(os: Os, path: &std::path::Path) -> bool {
    let text = path.as_os_str().to_string_lossy();
    let bytes = text.as_bytes();
    match os {
        Os::Linux | Os::MacOs => bytes.first() == Some(&b'/'),
        Os::Windows => {
            let drive = bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'\\' | b'/');
            drive || bytes.starts_with(b"\\\\") || bytes.starts_with(b"//")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn env(os: Os) -> SearchEnv {
        SearchEnv {
            os,
            ..SearchEnv::default()
        }
    }

    /// The rows as `(group, index, path text)`: paths are compared as the text the table of `os` gives.
    fn rows(paths: &[SearchPath]) -> Vec<(Level, u16, &str)> {
        paths
            .iter()
            .map(|p| (p.group, p.index, p.path.to_str().unwrap()))
            .collect()
    }

    #[test]
    fn the_setters_fill_the_one_field_each_names() {
        let e = SearchEnv::default()
            .with_os(Os::Linux)
            .with_home("/home/ada")
            .with_local_app_data("/l")
            .with_common_program_files("/c")
            .with_app_dir("/a");
        assert_eq!(e.os, Os::Linux);
        assert_eq!(e.home, Some("/home/ada".into()));
        assert_eq!(e.local_app_data, Some("/l".into()));
        assert_eq!(e.common_program_files, Some("/c".into()));
        assert_eq!(e.app_dir, Some("/a".into()));
        assert_eq!(SearchEnv::default().with_os(Os::Linux).home, None);
    }

    #[test]
    fn the_extension_is_vst3() {
        assert_eq!(BUNDLE_EXTENSION, "vst3");
    }

    #[test]
    fn macos_follows_the_portals_four_folders() {
        // Portal, Plugin Locations, macOS: 1 User, 2 Global, 3 Global (network), 4 Application.
        let mut e = env(Os::MacOs);
        e.home = Some("/Users/ada".into());
        e.app_dir = Some("/Applications/Host.app".into());
        assert_eq!(
            rows(&search_paths(&e)),
            [
                (Level::User, 1, "/Users/ada/Library/Audio/Plug-ins/VST3"),
                (Level::Global, 2, "/Library/Audio/Plug-ins/VST3"),
                (Level::Global, 3, "/Network/Library/Audio/Plug-ins/VST3"),
                (
                    Level::Application,
                    4,
                    "/Applications/Host.app/Contents/VST3"
                ),
            ]
        );
    }

    #[test]
    fn windows_follows_the_portals_three_folders() {
        // Portal, Windows: 1 User, 2 Global (native Program Files), 3 Application; `\` on every host.
        let mut e = env(Os::Windows);
        e.local_app_data = Some("C:\\Users\\ada\\AppData\\Local".into());
        e.common_program_files = Some("C:\\Program Files\\Common Files".into());
        e.app_dir = Some("D:\\Host".into());
        assert_eq!(
            rows(&search_paths(&e)),
            [
                (
                    Level::User,
                    1,
                    "C:\\Users\\ada\\AppData\\Local\\Programs\\Common\\VST3"
                ),
                (Level::Global, 2, "C:\\Program Files\\Common Files\\VST3"),
                (Level::Application, 3, "D:\\Host\\VST3"),
            ]
        );
    }

    #[test]
    fn linux_follows_the_portals_six_folders() {
        // Portal, Linux: 1 User, 2-5 Global (lib64 before lib, /usr before /usr/local), 6 Application.
        let mut e = env(Os::Linux);
        e.home = Some("/home/ada".into());
        e.app_dir = Some("/opt/host".into());
        assert_eq!(
            rows(&search_paths(&e)),
            [
                (Level::User, 1, "/home/ada/.vst3"),
                (Level::Global, 2, "/usr/lib64/vst3"),
                (Level::Global, 3, "/usr/lib/vst3"),
                (Level::Global, 4, "/usr/local/lib64/vst3"),
                (Level::Global, 5, "/usr/local/lib/vst3"),
                (Level::Application, 6, "/opt/host/vst3"),
            ]
        );
    }

    #[test]
    fn a_base_that_ends_in_a_separator_is_not_doubled() {
        let mut w = env(Os::Windows);
        w.app_dir = Some("C:\\Host\\".into());
        assert_eq!(
            rows(&search_paths(&w)),
            [(Level::Application, 3, "C:\\Host\\VST3")]
        );
        let mut l = env(Os::Linux);
        l.home = Some("/home/ada/".into());
        assert_eq!(search_paths(&l)[0].path.to_str(), Some("/home/ada/.vst3"));
    }

    #[test]
    fn an_unset_variable_leaves_a_gap_and_the_others_keep_their_numbers() {
        let got = search_paths(&env(Os::Linux));
        assert_eq!(
            got.iter().map(|p| p.index).collect::<Vec<_>>(),
            [2, 3, 4, 5]
        );
        let mut w = env(Os::Windows);
        w.app_dir = Some("C:\\Host".into());
        assert_eq!(
            rows(&search_paths(&w)),
            [(Level::Application, 3, "C:\\Host\\VST3")]
        );
        assert!(search_paths(&env(Os::Windows)).is_empty());
        let mac = search_paths(&env(Os::MacOs));
        assert_eq!(mac.iter().map(|p| p.index).collect::<Vec<_>>(), [2, 3]);
    }

    #[test]
    fn an_empty_or_relative_base_is_dropped() {
        let mut e = env(Os::Linux);
        e.home = Some("relative".into());
        e.app_dir = Some(PathBuf::new());
        assert_eq!(search_paths(&e).len(), 4);
        let mut w = env(Os::Windows);
        w.local_app_data = Some("\\rooted".into());
        w.common_program_files = Some("Common Files".into());
        w.app_dir = Some("C:rel".into());
        assert!(search_paths(&w).is_empty());
        w.app_dir = Some("//server/share".into());
        assert_eq!(search_paths(&w).len(), 1);
    }

    #[test]
    fn levels_order_user_global_application() {
        assert!(Level::User < Level::Global && Level::Global < Level::Application);
        for os in [Os::Linux, Os::Windows, Os::MacOs] {
            let mut e = env(os);
            e.home = Some("/h".into());
            e.local_app_data = Some("C:\\l".into());
            e.common_program_files = Some("C:\\c".into());
            e.app_dir = Some(if os == Os::Windows { "C:\\a" } else { "/a" }.into());
            let got = search_paths(&e);
            assert!(
                got.windows(2)
                    .all(|w| w[0].group <= w[1].group && w[0].index < w[1].index),
                "{os:?}"
            );
        }
    }

    #[test]
    fn the_windows_x86_folder_is_not_listed() {
        let mut e = env(Os::Windows);
        e.common_program_files = Some("C:\\Program Files\\Common Files".into());
        assert!(
            search_paths(&e)
                .iter()
                .all(|p| !p.path.to_string_lossy().contains("(x86)"))
        );
    }

    #[test]
    fn from_process_reads_the_os_folders() {
        let env = SearchEnv::from_process();
        assert_eq!(env.home, std::env::home_dir());
        #[cfg(windows)]
        {
            assert_eq!(
                env.common_program_files,
                known_folders::get_known_folder_path(
                    known_folders::KnownFolder::ProgramFilesCommon
                )
            );
            assert_eq!(
                env.local_app_data,
                known_folders::get_known_folder_path(known_folders::KnownFolder::LocalAppData)
            );
        }
        #[cfg(not(windows))]
        {
            assert_eq!(env.common_program_files, None);
            assert_eq!(env.local_app_data, None);
        }
    }

    #[test]
    fn the_current_os_is_the_targets() {
        let expected = if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        };
        assert_eq!(Os::current(), expected);
        assert_eq!(SearchEnv::default().os, expected);
        assert_eq!(SearchEnv::from_process().os, expected);
        if expected != Os::MacOs {
            assert!(
                SearchEnv::from_process()
                    .app_dir
                    .is_some_and(|d| d.is_absolute())
            );
        }
    }

    #[test]
    fn a_stem_and_a_join_follow_the_os_not_the_host() {
        assert_eq!(
            stem_in(Os::Windows, Path::new("C:\\p\\Synth.vst3")).as_deref(),
            Some("Synth")
        );
        assert_eq!(
            stem_in(Os::MacOs, Path::new("/p/Synth.vst3/")).as_deref(),
            Some("Synth")
        );
        // A backslash is an ordinary character off Windows.
        assert_eq!(
            stem_in(Os::Linux, Path::new("a\\b.vst3")).as_deref(),
            Some("a\\b")
        );
        assert_eq!(stem_in(Os::Linux, Path::new("/")), None);
        assert_eq!(
            join_in(Os::Windows, Path::new("C:\\x"), &["a", "b"]).to_str(),
            Some("C:\\x\\a\\b")
        );
        assert_eq!(
            join_in(Os::MacOs, Path::new("/x"), &["a", "b"]).to_str(),
            Some("/x/a/b")
        );
    }
}
