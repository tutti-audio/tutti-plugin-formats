use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// The extension of a CLAP plugin file or bundle, without the dot (`entry.h:30-32`).
pub const CLAP_FILE_EXTENSION: &str = "clap";

/// An operating system, as far as searching for plugins goes.
///
/// It decides the folders, the `CLAP_PATH` separator, the path separator and what an absolute path
/// looks like.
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
    /// The OS this build runs on: [`Os::Windows`] and [`Os::MacOs`] by `target_os`, [`Os::Linux`]
    /// for every other target.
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

/// The settings that decide which folders to search for plugins.
///
/// Build it from your own process with [`from_process`](Self::from_process), or fill it in by hand
/// to work out what another system would do. A setting that is `None` is left out, never guessed.
/// So is a value that is empty or not an absolute path of [`os`](Self::os): a search folder is
/// never relative to the working directory.
///
/// The record is `#[non_exhaustive]`: build it with [`default`](Default::default) or
/// [`from_process`](Self::from_process) and the `with_*` methods, so that a setting a later CLAP
/// release adds does not break your code.
///
/// # Examples
///
/// What a Windows host would search:
///
/// ```
/// use tutti_clap::{Os, SearchEnv, search_paths};
///
/// let env = SearchEnv::default()
///     .with_os(Os::Windows)
///     .with_local_app_data("C:\\Users\\me\\AppData\\Local")
///     .with_common_program_files("C:\\Program Files\\Common Files")
///     .with_clap_path("D:\\plugins");
/// assert_eq!(env.home, None);
/// assert_eq!(search_paths(&env).len(), 3);
/// ```
///
/// And a Linux one, which reads the home folder:
///
/// ```
/// use tutti_clap::{Os, SearchEnv, search_paths};
///
/// let env = SearchEnv::default().with_os(Os::Linux).with_home("/home/me");
/// assert!(search_paths(&env).iter().any(|p| p.path.starts_with("/home/me")));
/// ```
///
/// [`search_paths`] is a pure function of these values, so a test can build those of any system on
/// any system.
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
    /// The value of `CLAP_PATH`, unsplit.
    pub clap_path: Option<OsString>,
}

impl Default for SearchEnv {
    /// The current OS ([`Os::current`]) with no variable set.
    fn default() -> Self {
        SearchEnv {
            os: Os::current(),
            home: None,
            local_app_data: None,
            common_program_files: None,
            clap_path: None,
        }
    }
}

impl SearchEnv {
    /// Returns the settings for system `os`.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn with_os(mut self, os: Os) -> Self {
        self.os = os;
        self
    }

    /// Returns the settings with this home folder (`$HOME`).
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn with_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.home = Some(home.into());
        self
    }

    /// Returns the settings with this `%LOCALAPPDATA%`.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn with_local_app_data(mut self, path: impl Into<PathBuf>) -> Self {
        self.local_app_data = Some(path.into());
        self
    }

    /// Returns the settings with this `%COMMONPROGRAMFILES%`.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn with_common_program_files(mut self, path: impl Into<PathBuf>) -> Self {
        self.common_program_files = Some(path.into());
        self
    }

    /// Returns the settings with this value of `CLAP_PATH`, unsplit.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn with_clap_path(mut self, value: impl Into<OsString>) -> Self {
        self.clap_path = Some(value.into());
        self
    }

    /// Returns the settings of this process, for the system it runs on ([`Os::current`]).
    ///
    /// The folders come from the OS's own lookup, which holds when a variable is unset or
    /// overridden:
    ///
    /// - `home`: `std::env::home_dir` (Rust 1.100's docs: on Unix `HOME`, then the passwd entry; on
    ///   Windows `USERPROFILE`, then `GetUserProfileDirectory`; never `HOME` on Windows).
    /// - `local_app_data` (Windows only, `None` elsewhere): the `FOLDERID_LocalAppData` known
    ///   folder, else `LOCALAPPDATA`.
    /// - `common_program_files` (Windows only, `None` elsewhere): the `FOLDERID_ProgramFilesCommon`
    ///   known folder, else `COMMONPROGRAMFILES`.
    /// - `clap_path`: the `CLAP_PATH` environment variable, which the spec names.
    ///
    /// # Examples
    ///
    /// ```
    /// let env = tutti_clap::SearchEnv::from_process();
    /// assert_eq!(env.os, tutti_clap::Os::current());
    /// ```
    #[must_use]
    pub fn from_process() -> SearchEnv {
        let var = |name: &str| std::env::var_os(name);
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
            clap_path: var("CLAP_PATH"),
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

/// Which setting a search folder comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Origin {
    /// A directory of `CLAP_PATH`.
    Env,
    /// The user's folder.
    User,
    /// The machine's folder.
    Global,
}

/// One folder to search, and its place in the list.
///
/// [`search_paths`] returns them, the first to search first.
///
/// # Examples
///
/// ```
/// use tutti_clap::{Origin, SearchPath};
///
/// let folder = SearchPath::new("/usr/lib/clap", Origin::Global, 1);
/// assert_eq!(folder.index, 1);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SearchPath {
    /// The folder.
    pub path: PathBuf,
    /// Which setting it comes from.
    pub group: Origin,
    /// Its 0-based position in the list [`search_paths`] returned: smaller is earlier.
    pub index: u16,
}

impl SearchPath {
    /// Creates a search folder.
    ///
    /// See the [type's example](Self#examples).
    #[must_use]
    pub fn new(path: impl Into<PathBuf>, group: Origin, index: u16) -> SearchPath {
        SearchPath {
            path: path.into(),
            group,
            index,
        }
    }
}

/// Returns the folders to search for CLAP plugins, the first to search first.
///
///
/// Each folder is to be searched recursively for files and bundles ending in
/// [`CLAP_FILE_EXTENSION`] (`entry.h:31-32`). The result is a function of `env` alone: no folder is
/// read.
///
/// # Examples
///
/// ```
/// use std::path::{Path, PathBuf};
/// use tutti_clap::{Os, SearchEnv, search_paths};
///
/// let mut env = SearchEnv::default();
/// env.os = Os::Windows;
/// env.common_program_files = Some(PathBuf::from("C:\\Program Files\\Common Files"));
/// env.clap_path = Some("D:\\plugins;relative".into());
///
/// // Only the variables that are set give a folder; `CLAP_PATH` is split at `;`.
/// assert_eq!(search_paths(&env).len(), 2);
/// ```
///
/// CLAP puts plugins in these folders (`entry.h:12-32`). A Linux example, with a `CLAP_PATH` of its
/// own:
///
/// ```
/// use std::path::{Path, PathBuf};
/// use tutti_clap::{Origin, Os, SearchEnv, search_paths};
///
/// let mut env = SearchEnv::default();
/// env.os = Os::Linux;
/// env.home = Some(PathBuf::from("/home/ada"));
/// env.clap_path = Some("/opt/clap:relative".into());
///
/// let paths = search_paths(&env);
/// let found: Vec<_> = paths.iter().map(|p| (p.group, p.path.to_str().unwrap())).collect();
/// assert_eq!(
///     found,
///     [
///         (Origin::Env, "/opt/clap"),
///         (Origin::User, "/home/ada/.clap"),
///         (Origin::Global, "/usr/lib/clap"),
///     ]
/// );
/// ```
///
/// # Order
///
/// CLAP names the folders but ranks none of them. The list is in this reading, and each entry's
/// [`index`](SearchPath::index) is its **0-based position in the returned list** (so it counts the
/// folders that were left out as missing nothing: the list is compact):
///
/// 1. every directory of `CLAP_PATH` ([`Origin::Env`]): the app's own setting beats a default;
/// 2. the user's folder ([`Origin::User`]);
/// 3. the machine's folder ([`Origin::Global`]).
///
/// # `CLAP_PATH`
///
/// `entry.h:26-29` asks a host to query it as "a list of directories formatted in the same manner
/// as the host OS binary search path": entries are separated by `:` on Linux and macOS and by `;`
/// on Windows. The separator follows [`SearchEnv::os`], not the host the code runs on. The spec is
/// silent on an empty or a relative entry; both are dropped (an empty entry would stand for the
/// current directory, and a relative one for a directory that changes with it). A repeated entry is
/// kept: the list is the environment's, and whoever walks it knows which folders it has seen.
///
/// # Paths of an OS
///
/// A path is built with the separator of [`SearchEnv::os`] (`/` for Linux and macOS, `\` for
/// Windows), not of the host the code runs on, so the table of an OS is the same on every host.
#[must_use]
pub fn search_paths(env: &SearchEnv) -> Vec<SearchPath> {
    let os = env.os;
    let under = |base: &Option<PathBuf>, parts: &[&str]| {
        base.as_deref()
            .filter(|b| is_absolute(os, b.as_os_str()))
            .map(|b| join_in(os, b, parts))
    };
    let (user, global) = match os {
        // `~/.clap`, `/usr/lib/clap`.
        Os::Linux => (
            under(&env.home, &[".clap"]),
            Some(PathBuf::from("/usr/lib/clap")),
        ),
        // `%LOCALAPPDATA%\Programs\Common\CLAP`, `%COMMONPROGRAMFILES%\CLAP`.
        Os::Windows => (
            under(&env.local_app_data, &["Programs", "Common", "CLAP"]),
            under(&env.common_program_files, &["CLAP"]),
        ),
        // `~/Library/Audio/Plug-Ins/CLAP`, `/Library/Audio/Plug-Ins/CLAP`.
        Os::MacOs => (
            under(&env.home, &["Library", "Audio", "Plug-Ins", "CLAP"]),
            Some(PathBuf::from("/Library/Audio/Plug-Ins/CLAP")),
        ),
    };
    let env_dirs = env
        .clap_path
        .iter()
        .flat_map(|list| split_list(os, list))
        .filter(|dir| is_absolute(os, dir))
        .map(|dir| (PathBuf::from(dir), Origin::Env));
    env_dirs
        .chain(user.map(|p| (p, Origin::User)))
        .chain(global.map(|p| (p, Origin::Global)))
        .enumerate()
        .map(|(i, (path, group))| {
            SearchPath::new(path, group, u16::try_from(i).unwrap_or(u16::MAX))
        })
        .collect()
}

/// `base` with each of `parts` after it, separated by `os`'s separator (`\` on Windows, `/`
/// elsewhere) whatever host this runs on.
pub(crate) fn join_in(os: Os, base: &Path, parts: &[&str]) -> PathBuf {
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
/// this runs on: `Synth` for `/x/Synth.clap` and for `C:\x\Synth.clap` (as Windows).
pub(crate) fn stem_in(os: Os, path: &Path) -> Option<String> {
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

/// The entries of a search-path list, split at the OS's separator (`;` on Windows, `:` elsewhere).
fn split_list(os: Os, list: &OsStr) -> Vec<OsString> {
    let separator = if os == Os::Windows { b';' } else { b':' };
    split_at_ascii(list, separator)
}

#[cfg(unix)]
fn split_at_ascii(text: &OsStr, separator: u8) -> Vec<OsString> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    text.as_bytes()
        .split(|&b| b == separator)
        .map(|part| OsString::from_vec(part.to_vec()))
        .collect()
}

#[cfg(windows)]
fn split_at_ascii(text: &OsStr, separator: u8) -> Vec<OsString> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let wide: Vec<u16> = text.encode_wide().collect();
    wide.split(|&u| u == u16::from(separator))
        .map(OsString::from_wide)
        .collect()
}

#[cfg(not(any(unix, windows)))]
fn split_at_ascii(text: &OsStr, separator: u8) -> Vec<OsString> {
    text.to_string_lossy()
        .split(char::from(separator))
        .map(OsString::from)
        .collect()
}

/// Whether `path` is absolute by `os`'s rules, whatever host this runs on: a leading `/` on Linux
/// and macOS; on Windows a drive letter, a colon and a separator (`C:\`, `C:/`) or a UNC prefix
/// (`\\`).
fn is_absolute(os: Os, path: &OsStr) -> bool {
    let text = path.to_string_lossy();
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

    fn env(os: Os) -> SearchEnv {
        SearchEnv {
            os,
            ..SearchEnv::default()
        }
    }

    /// The rows as `(group, index, path text)`: paths are compared as the text the table of `os`
    /// gives.
    fn rows(paths: &[SearchPath]) -> Vec<(Origin, u16, &str)> {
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
            .with_clap_path("/p");
        assert_eq!(e.os, Os::Linux);
        assert_eq!(e.home, Some("/home/ada".into()));
        assert_eq!(e.local_app_data, Some("/l".into()));
        assert_eq!(e.common_program_files, Some("/c".into()));
        assert_eq!(e.clap_path, Some("/p".into()));
        assert_eq!(SearchEnv::default().with_os(Os::Linux).home, None);
    }

    #[test]
    fn the_extension_is_clap() {
        assert_eq!(CLAP_FILE_EXTENSION, "clap");
    }

    #[test]
    fn linux_lists_home_then_usr_lib() {
        // entry.h:14-16.
        let mut e = env(Os::Linux);
        e.home = Some("/home/ada".into());
        assert_eq!(
            rows(&search_paths(&e)),
            [
                (Origin::User, 0, "/home/ada/.clap"),
                (Origin::Global, 1, "/usr/lib/clap"),
            ]
        );
    }

    #[test]
    fn windows_lists_local_app_data_then_common_program_files() {
        // entry.h:18-20, in the binding's order (user, then global), with `\` on every host.
        let mut e = env(Os::Windows);
        e.local_app_data = Some("C:\\Users\\ada\\AppData\\Local".into());
        e.common_program_files = Some("C:\\Program Files\\Common Files".into());
        assert_eq!(
            rows(&search_paths(&e)),
            [
                (
                    Origin::User,
                    0,
                    "C:\\Users\\ada\\AppData\\Local\\Programs\\Common\\CLAP"
                ),
                (Origin::Global, 1, "C:\\Program Files\\Common Files\\CLAP"),
            ]
        );
    }

    #[test]
    fn a_base_that_ends_in_a_separator_is_not_doubled() {
        let mut w = env(Os::Windows);
        w.common_program_files = Some("C:\\Common\\".into());
        assert_eq!(
            rows(&search_paths(&w)),
            [(Origin::Global, 0, "C:\\Common\\CLAP")]
        );
        let mut l = env(Os::Linux);
        l.home = Some("/home/ada/".into());
        assert_eq!(search_paths(&l)[0].path.to_str(), Some("/home/ada/.clap"));
    }

    #[test]
    fn macos_lists_the_user_library_then_the_global_one() {
        // entry.h:22-24; the spelling is `Plug-Ins`.
        let mut e = env(Os::MacOs);
        e.home = Some("/Users/ada".into());
        assert_eq!(
            rows(&search_paths(&e)),
            [
                (Origin::User, 0, "/Users/ada/Library/Audio/Plug-Ins/CLAP"),
                (Origin::Global, 1, "/Library/Audio/Plug-Ins/CLAP"),
            ]
        );
    }

    #[test]
    fn an_unset_variable_drops_its_folder_and_is_never_guessed() {
        assert_eq!(
            rows(&search_paths(&env(Os::Linux))),
            [(Origin::Global, 0, "/usr/lib/clap")]
        );
        assert!(search_paths(&env(Os::Windows)).is_empty());
        assert_eq!(search_paths(&env(Os::MacOs)).len(), 1);
    }

    #[test]
    fn an_empty_or_relative_base_is_dropped() {
        let mut e = env(Os::Linux);
        e.home = Some("relative".into());
        assert_eq!(search_paths(&e).len(), 1);
        e.home = Some(PathBuf::new());
        assert_eq!(search_paths(&e).len(), 1);
        let mut w = env(Os::Windows);
        w.local_app_data = Some("\\rooted-on-the-current-drive".into());
        w.common_program_files = Some("Common Files".into());
        assert!(search_paths(&w).is_empty());
    }

    #[test]
    fn clap_path_splits_at_a_colon_on_unix_and_a_semicolon_on_windows() {
        for os in [Os::Linux, Os::MacOs] {
            let mut e = env(os);
            e.clap_path = Some("/a:/b/c;d:/e".into());
            let got = search_paths(&e);
            let dirs: Vec<_> = got
                .iter()
                .filter(|p| p.group == Origin::Env)
                .map(|p| p.path.to_str().unwrap())
                .collect();
            assert_eq!(dirs, ["/a", "/b/c;d", "/e"], "{os:?}");
        }
        let mut e = env(Os::Windows);
        e.clap_path = Some("C:\\a;D:\\b:c;\\\\server\\share;//host/share;E:/f".into());
        let got = search_paths(&e);
        let dirs: Vec<_> = got.iter().map(|p| p.path.to_str().unwrap()).collect();
        assert_eq!(
            dirs,
            [
                "C:\\a",
                "D:\\b:c",
                "\\\\server\\share",
                "//host/share",
                "E:/f"
            ]
        );
    }

    #[test]
    fn empty_and_relative_clap_path_entries_are_dropped() {
        let mut e = env(Os::Linux);
        e.clap_path = Some("::rel:./x:/ok:".into());
        assert_eq!(rows(&search_paths(&e))[0], (Origin::Env, 0, "/ok"));
        assert_eq!(search_paths(&e).len(), 2);
        let mut w = env(Os::Windows);
        w.clap_path = Some(";rel;C:;C:rel;C:\\ok;".into());
        assert_eq!(rows(&search_paths(&w)), [(Origin::Env, 0, "C:\\ok")]);
        e.clap_path = Some("".into());
        assert_eq!(search_paths(&e).len(), 1);
    }

    #[test]
    fn env_directories_come_first_and_the_index_counts_the_list() {
        let mut e = env(Os::Linux);
        e.home = Some("/h".into());
        e.clap_path = Some("/x:/y".into());
        let got = search_paths(&e);
        assert_eq!(
            got.iter().map(|p| (p.group, p.index)).collect::<Vec<_>>(),
            [
                (Origin::Env, 0),
                (Origin::Env, 1),
                (Origin::User, 2),
                (Origin::Global, 3)
            ]
        );
    }

    #[test]
    fn a_repeated_entry_is_kept() {
        let mut e = env(Os::Linux);
        e.clap_path = Some("/usr/lib/clap:/usr/lib/clap".into());
        assert_eq!(search_paths(&e).len(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn a_clap_path_entry_that_is_not_unicode_is_kept() {
        use std::os::unix::ffi::OsStringExt;
        let mut e = env(Os::Linux);
        e.clap_path = Some(OsString::from_vec(b"/caf\xe9:/b".to_vec()));
        let got = search_paths(&e);
        assert_eq!(
            got[0].path,
            PathBuf::from(OsString::from_vec(b"/caf\xe9".to_vec()))
        );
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
    fn a_stem_and_a_join_follow_the_os_not_the_host() {
        assert_eq!(
            stem_in(Os::Windows, Path::new("C:\\p\\Synth.clap")).as_deref(),
            Some("Synth")
        );
        assert_eq!(
            stem_in(Os::MacOs, Path::new("/p/Synth.clap/")).as_deref(),
            Some("Synth")
        );
        // A backslash is an ordinary character off Windows.
        assert_eq!(
            stem_in(Os::Linux, Path::new("a\\b.clap")).as_deref(),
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
