use std::path::PathBuf;

/// The file extension of a VST 3 plugin, without the dot.
///
/// A *bundle* is the folder with that extension that a plugin ships as.
pub const BUNDLE_EXTENSION: &str = "vst3";

/// Which system's rules a search follows: its folders, path separator and absolute paths.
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
    /// Returns the system this program was built for.
    ///
    /// Windows and macOS are told by `target_os`. Every other target is [`Os::Linux`].
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{Os, SearchEnv};
    ///
    /// assert_eq!(SearchEnv::default().os, Os::current());
    /// ```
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

/// The folders and variables a search for plugins is built from.
///
/// Passing them in, rather than reading the real environment, lets one program work out the folders
/// of any system. A folder whose variable is `None` is left out, never guessed. So is a value that
/// is empty or not an absolute path for [`os`](Self::os): a search folder is never relative to the
/// working directory.
///
/// The record is `#[non_exhaustive]`. Build it with [`default`](Self::default) or
/// [`from_process`](Self::from_process) and the `with_` setters.
///
/// # Examples
///
/// The folders a Windows host would search, worked out on any system:
///
/// ```
/// use tutti_vst3::{Level, Os, SearchEnv, search_paths};
///
/// let env = SearchEnv::default()
///     .with_os(Os::Windows)
///     .with_local_app_data("C:\\Users\\me\\AppData\\Local")
///     .with_common_program_files("C:\\Program Files\\Common Files")
///     .with_app_dir("C:\\Program Files\\Host")
///     .with_documents("C:\\Users\\me\\Documents")
///     .with_app_data("C:\\Users\\me\\AppData\\Roaming")
///     .with_program_data("C:\\ProgramData")
///     .with_home("C:\\Users\\me");
///
/// let levels: Vec<Level> = search_paths(&env).iter().map(|p| p.group).collect();
/// assert_eq!(levels, [Level::User, Level::Global, Level::Application]);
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
    /// `$APPFOLDER`: the folder the host application is in, which the portal's last (application)
    /// folder is relative to. On macOS it is the application bundle.
    pub app_dir: Option<PathBuf>,
    /// The user's Documents folder: Windows, where [`preset_folders`] reads it.
    pub documents: Option<PathBuf>,
    /// `%APPDATA%`, the user's roaming application data: Windows, where [`preset_folders`] reads
    /// it.
    pub app_data: Option<PathBuf>,
    /// `%PROGRAMDATA%`, the machine's application data: Windows, where [`preset_folders`] reads it.
    pub program_data: Option<PathBuf>,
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
            documents: None,
            app_data: None,
            program_data: None,
        }
    }
}

impl SearchEnv {
    /// Sets the system whose folder rules are used. See [`SearchEnv`] for an example.
    #[must_use]
    pub fn with_os(mut self, os: Os) -> Self {
        self.os = os;
        self
    }

    /// Sets the user's home folder (`$HOME`). See [`SearchEnv`] for an example.
    #[must_use]
    pub fn with_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.home = Some(home.into());
        self
    }

    /// Sets `%LOCALAPPDATA%`. See [`SearchEnv`] for an example.
    #[must_use]
    pub fn with_local_app_data(mut self, path: impl Into<PathBuf>) -> Self {
        self.local_app_data = Some(path.into());
        self
    }

    /// Sets `%COMMONPROGRAMFILES%`. See [`SearchEnv`] for an example.
    #[must_use]
    pub fn with_common_program_files(mut self, path: impl Into<PathBuf>) -> Self {
        self.common_program_files = Some(path.into());
        self
    }

    /// Sets `$APPFOLDER`, the folder the host application is in. See [`SearchEnv`] for an example.
    #[must_use]
    pub fn with_app_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.app_dir = Some(path.into());
        self
    }

    /// Sets the user's Documents folder. See [`SearchEnv`] for an example.
    #[must_use]
    pub fn with_documents(mut self, path: impl Into<PathBuf>) -> Self {
        self.documents = Some(path.into());
        self
    }

    /// Sets `%APPDATA%`. See [`SearchEnv`] for an example.
    #[must_use]
    pub fn with_app_data(mut self, path: impl Into<PathBuf>) -> Self {
        self.app_data = Some(path.into());
        self
    }

    /// Sets `%PROGRAMDATA%`. See [`SearchEnv`] for an example.
    #[must_use]
    pub fn with_program_data(mut self, path: impl Into<PathBuf>) -> Self {
        self.program_data = Some(path.into());
        self
    }

    /// Returns the folders of this process, on the system it runs on.
    ///
    /// # Platform-specific behavior
    ///
    /// The folders come from the system's own lookup, which holds when a variable is unset or
    /// overridden:
    ///
    /// - `home`: `std::env::home_dir` (on Unix `HOME`, then the passwd entry; on Windows
    ///   `USERPROFILE`, then `GetUserProfileDirectory`, never `HOME`).
    /// - `local_app_data` (Windows only, `None` elsewhere): the `FOLDERID_LocalAppData` known
    ///   folder, else `LOCALAPPDATA`.
    /// - `common_program_files` (Windows only, `None` elsewhere): the `FOLDERID_ProgramFilesCommon`
    ///   known folder, else `COMMONPROGRAMFILES`.
    /// - `app_dir`: the folder of the running executable. On macOS it is the enclosing `.app`
    ///   bundle, and `None` when the executable is not in one.
    /// - `documents` (Windows only, `None` elsewhere): the `FOLDERID_Documents` known folder.
    /// - `app_data` (Windows only, `None` elsewhere): the `FOLDERID_RoamingAppData` known folder,
    ///   else `APPDATA`.
    /// - `program_data` (Windows only, `None` elsewhere): the `FOLDERID_ProgramData` known folder,
    ///   else `PROGRAMDATA`.
    ///
    /// # Examples
    ///
    /// ```
    /// let env = tutti_vst3::SearchEnv::from_process();
    /// assert_eq!(env.os, tutti_vst3::Os::current());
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
            local_app_data: known::folder(KnownDir::LocalAppData).or_else(|| {
                cfg!(windows)
                    .then(|| var("LOCALAPPDATA").map(PathBuf::from))
                    .flatten()
            }),
            common_program_files: known::folder(KnownDir::CommonProgramFiles).or_else(|| {
                cfg!(windows)
                    .then(|| var("COMMONPROGRAMFILES").map(PathBuf::from))
                    .flatten()
            }),
            app_dir,
            documents: known::folder(KnownDir::Documents),
            app_data: known::folder(KnownDir::RoamingAppData).or_else(|| {
                cfg!(windows)
                    .then(|| var("APPDATA").map(PathBuf::from))
                    .flatten()
            }),
            program_data: known::folder(KnownDir::ProgramData).or_else(|| {
                cfg!(windows)
                    .then(|| var("PROGRAMDATA").map(PathBuf::from))
                    .flatten()
            }),
        }
    }
}

/// A folder of the Windows known-folder API.
#[derive(Clone, Copy)]
enum KnownDir {
    /// `FOLDERID_Documents`.
    Documents,
    /// `FOLDERID_RoamingAppData`.
    RoamingAppData,
    /// `FOLDERID_ProgramData`.
    ProgramData,
    /// `FOLDERID_ProgramFilesCommon`.
    CommonProgramFiles,
    /// `FOLDERID_LocalAppData`.
    LocalAppData,
}

#[cfg(windows)]
mod known {
    use std::path::PathBuf;

    use known_folders::KnownFolder;

    use super::KnownDir;

    /// Where the folder is; `None` when Windows does not say.
    pub(super) fn folder(dir: KnownDir) -> Option<PathBuf> {
        known_folders::get_known_folder_path(match dir {
            KnownDir::Documents => KnownFolder::Documents,
            KnownDir::RoamingAppData => KnownFolder::RoamingAppData,
            KnownDir::ProgramData => KnownFolder::ProgramData,
            KnownDir::CommonProgramFiles => KnownFolder::ProgramFilesCommon,
            KnownDir::LocalAppData => KnownFolder::LocalAppData,
        })
    }
}

#[cfg(not(windows))]
mod known {
    use std::path::PathBuf;

    use super::KnownDir;

    /// These are Windows folders: there is none here.
    pub(super) fn folder(_: KnownDir) -> Option<PathBuf> {
        None
    }
}

/// How widely a search folder is shared.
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

/// One folder to search for plugins, and where it ranks.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{Level, SearchPath};
///
/// let folder = SearchPath::new("/usr/lib/vst3", Level::Global, 3);
/// assert_eq!(folder.index, 3);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SearchPath {
    /// The folder.
    pub path: PathBuf,
    /// Its level.
    pub group: Level,
    /// The folder's number in its system's list, counted from 1. A smaller number is searched
    /// first.
    ///
    /// It counts over the whole list, not per level, so a folder left out for an unset variable
    /// leaves a gap.
    pub index: u16,
}

impl SearchPath {
    /// Creates a search folder. See [`SearchPath`] for an example.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>, group: Level, index: u16) -> SearchPath {
        SearchPath {
            path: path.into(),
            group,
            index,
        }
    }
}

/// Returns the folders to search for VST 3 plugins, in the order to search them.
///
/// Search each folder, and its subfolders, for bundles ending in [`BUNDLE_EXTENSION`]. The first
/// plugin found with a given id is the one to use. The result depends on `env` alone: no folder is
/// read. ///
/// # Order and numbers
///
/// The list is the portal's ("Plugin Locations"): its folders in the order it numbers them, which
/// is the order a host scans them ("The host should scan, at first, higher level of priority. First
/// found plug-in (for a given Processor UID) has to be used."). Each folder has a [`Level`], and
/// its [`index`](SearchPath::index) is **the portal's number for it**: 1-based and counted over the
/// whole list of its OS, not restarting at each level (Linux's global folders are 2 to 5). So a
/// folder left out for an unset variable leaves a gap and the others keep their numbers.
///
/// | # | macOS | Windows | Linux |
/// |---|---|---|---|
/// | 1 | User `~/Library/Audio/Plug-ins/VST3` | User `%LOCALAPPDATA%/Programs/Common/VST3` | User `~/.vst3` |
/// | 2 | Global `/Library/Audio/Plug-ins/VST3` | Global `%COMMONPROGRAMFILES%/VST3` | Global `/usr/lib64/vst3` |
/// | 3 | Global `/Network/Library/Audio/Plug-ins/VST3` | Application `$APPFOLDER/VST3` | Global `/usr/lib/vst3` |
/// | 4 | Application `$APPFOLDER/Contents/VST3` | | Global `/usr/local/lib64/vst3` |
/// | 5 | | | Global `/usr/local/lib/vst3` |
/// | 6 | | | Application `$APPFOLDER/vst3` |
///
/// The binding follows the portal, not the SDK's sample host, which scans fewer folders on Linux
/// (`module_linux.cpp:263-293`). The Windows `Program Files (x86)` folder, for 32-bit plugins, is
/// left out: the binding loads none. No environment variable defines a VST 3 folder, so none is
/// read. A path is built with the separator of [`SearchEnv::os`] (`/` for Linux and macOS, `\` for
/// Windows), not of the system the code runs on, so the table of a system is the same everywhere.
///
/// # Examples
///
/// The folders that need no variable, on macOS:
///
/// ```
/// use tutti_vst3::{Level, Os, SearchEnv, search_paths};
///
/// let mut env = SearchEnv::default();
/// env.os = Os::MacOs;
/// env.home = Some("/Users/ada".into());
///
/// let paths = search_paths(&env);
/// // The home folder is number 1, the two machine-wide folders 2 and 3.
/// assert_eq!(paths.iter().map(|p| p.index).collect::<Vec<_>>(), [1, 2, 3]);
/// assert_eq!(paths[2].group, Level::Global);
/// ```
///
/// On Linux with only a home folder, `$APPFOLDER` is unset, so the sixth folder is left out:
///
/// ```
/// use std::path::PathBuf;
/// use tutti_vst3::{Level, Os, SearchEnv, search_paths};
///
/// let mut env = SearchEnv::default();
/// env.os = Os::Linux;
/// env.home = Some(PathBuf::from("/home/ada"));
///
/// let paths = search_paths(&env);
/// assert_eq!(paths.len(), 5);
/// assert_eq!((paths[0].group, paths[0].index), (Level::User, 1));
/// assert_eq!((paths[4].group, paths[4].index), (Level::Global, 5));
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
    numbered(rows)
}

/// Returns the folders that hold `.vstpreset` files, in the order to search them.
///
/// A *preset* is a saved set of a plugin's settings. A plugin's presets are in
/// `<folder>/<company>/<plugin name>`, where the two names are [`preset_folder_name`] of the
/// class's vendor and name. The result depends on `env` alone: no folder is read, and a folder that
/// does not exist is listed all the same.
///
/// The order is the "Prio" of the SDK developer portal's "Preset Locations" page. The Windows
/// folders are those of its table for Windows Vista and later.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{Level, Os, SearchEnv, preset_folders};
///
/// let env = SearchEnv::default().with_os(Os::Linux).with_home("/home/ada");
/// let folders = preset_folders(&env);
/// assert_eq!(folders[0].path, std::path::PathBuf::from("/home/ada/.vst3/presets"));
/// assert_eq!(folders[0].group, Level::User);
/// ```
#[must_use]
pub fn preset_folders(env: &SearchEnv) -> Vec<SearchPath> {
    let os = env.os;
    let under = |base: &Option<PathBuf>, parts: &[&str]| {
        base.as_deref()
            .filter(|b| is_absolute(os, b))
            .map(|b| join_in(os, b, parts))
    };
    let fixed = |path: &str| Some(PathBuf::from(path));
    let rows: Vec<(Level, Option<PathBuf>)> = match os {
        Os::MacOs => vec![
            (
                Level::User,
                under(&env.home, &["Library", "Audio", "Presets"]),
            ),
            (Level::Global, fixed("/Library/Audio/Presets")),
            (Level::Global, fixed("/Network/Library/Audio/Presets")),
            (Level::Application, under(&env.app_dir, &["VST3 Presets"])),
        ],
        Os::Windows => vec![
            (Level::User, under(&env.documents, &["VST3 Presets"])),
            (Level::User, under(&env.app_data, &["VST3 Presets"])),
            (Level::Global, under(&env.program_data, &["VST3 Presets"])),
            (Level::Application, under(&env.app_dir, &["VST3 Presets"])),
        ],
        Os::Linux => vec![
            (Level::User, under(&env.home, &[".vst3", "presets"])),
            (Level::Global, fixed("/usr/share/vst3/presets")),
            (Level::Global, fixed("/usr/local/share/vst3/presets")),
            (
                Level::Application,
                under(&env.app_dir, &["vst3", "presets"]),
            ),
        ],
    };
    numbered(rows)
}

/// Returns a company or plugin name as it is spelled in the name of its preset folder.
///
/// The characters `\ * ? / : < > |` are replaced by `_`, as the SDK developer portal's "Preset
/// Locations" page says. Returns `None` for a name that is no folder's: empty, `.` or `..`.
///
/// # Examples
///
/// ```
/// use tutti_vst3::preset_folder_name;
///
/// assert_eq!(preset_folder_name("A/B: Delay").as_deref(), Some("A_B_ Delay"));
/// assert_eq!(preset_folder_name(".."), None);
/// ```
#[must_use]
pub fn preset_folder_name(name: &str) -> Option<String> {
    (!matches!(name, "" | "." | ".."))
        .then(|| name.replace(['\\', '*', '?', '/', ':', '<', '>', '|'], "_"))
}

/// Numbers the portal's rows from 1, then leaves out those with no folder.
fn numbered(rows: Vec<(Level, Option<PathBuf>)>) -> Vec<SearchPath> {
    rows.into_iter()
        .zip(1u16..)
        .filter_map(|((level, path), number)| path.map(|path| SearchPath::new(path, level, number)))
        .collect()
}

/// `base` with each of `parts` after it, separated by `os`'s separator (`\` on Windows, `/`
/// elsewhere) whatever host this runs on.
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

/// The last component of `path` without its extension, split by `os`'s separators whatever host
/// this runs on: `Synth` for `/x/Synth.vst3` and for `C:\x\Synth.vst3` (as Windows).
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

/// Whether `path` is absolute by `os`'s rules, whatever host this runs on: a leading `/` on Linux
/// and macOS; on Windows a drive letter, a colon and a separator (`C:\`, `C:/`) or a UNC prefix
/// (`\\`).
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

    /// The rows as `(group, index, path text)`: paths are compared as the text the table of `os`
    /// gives.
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
    fn preset_folders_follow_the_portals_tables() {
        // Portal, Preset Locations: the "Prio" and "Path" columns, `$COMPANY/$PLUGIN-NAME` aside.
        let mac = env(Os::MacOs)
            .with_home("/Users/ada")
            .with_app_dir("/Applications/Host.app");
        assert_eq!(
            rows(&preset_folders(&mac)),
            [
                (Level::User, 1, "/Users/ada/Library/Audio/Presets"),
                (Level::Global, 2, "/Library/Audio/Presets"),
                (Level::Global, 3, "/Network/Library/Audio/Presets"),
                (Level::Application, 4, "/Applications/Host.app/VST3 Presets"),
            ]
        );
        let windows = env(Os::Windows)
            .with_documents("C:\\Users\\ada\\Documents")
            .with_app_data("C:\\Users\\ada\\AppData\\Roaming")
            .with_program_data("C:\\ProgramData")
            .with_app_dir("D:\\Host");
        assert_eq!(
            rows(&preset_folders(&windows)),
            [
                (Level::User, 1, "C:\\Users\\ada\\Documents\\VST3 Presets"),
                (
                    Level::User,
                    2,
                    "C:\\Users\\ada\\AppData\\Roaming\\VST3 Presets"
                ),
                (Level::Global, 3, "C:\\ProgramData\\VST3 Presets"),
                (Level::Application, 4, "D:\\Host\\VST3 Presets"),
            ]
        );
        let linux = env(Os::Linux)
            .with_home("/home/ada")
            .with_app_dir("/opt/host");
        assert_eq!(
            rows(&preset_folders(&linux)),
            [
                (Level::User, 1, "/home/ada/.vst3/presets"),
                (Level::Global, 2, "/usr/share/vst3/presets"),
                (Level::Global, 3, "/usr/local/share/vst3/presets"),
                (Level::Application, 4, "/opt/host/vst3/presets"),
            ]
        );
    }

    #[test]
    fn a_preset_folder_without_its_variable_is_left_out() {
        assert_eq!(
            preset_folders(&env(Os::Linux))
                .iter()
                .map(|p| p.index)
                .collect::<Vec<_>>(),
            [2, 3]
        );
        assert!(preset_folders(&env(Os::Windows)).is_empty());
    }

    #[test]
    fn a_preset_folder_name_replaces_what_the_portal_lists() {
        assert_eq!(
            preset_folder_name("a\\b*c?d/e:f<g>h|i").as_deref(),
            Some("a_b_c_d_e_f_g_h_i")
        );
        // Nothing else changes: spaces, dots and quotes stay.
        assert_eq!(
            preset_folder_name(" My \"Synth\" 2.0 ").as_deref(),
            Some(" My \"Synth\" 2.0 ")
        );
        for none in ["", ".", ".."] {
            assert_eq!(preset_folder_name(none), None, "{none:?}");
        }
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
                env.documents,
                known_folders::get_known_folder_path(known_folders::KnownFolder::Documents)
            );
            assert_eq!(
                env.app_data,
                known_folders::get_known_folder_path(known_folders::KnownFolder::RoamingAppData)
            );
            assert_eq!(
                env.program_data,
                known_folders::get_known_folder_path(known_folders::KnownFolder::ProgramData)
            );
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
            assert_eq!(env.documents, None);
            assert_eq!(env.app_data, None);
            assert_eq!(env.program_data, None);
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
