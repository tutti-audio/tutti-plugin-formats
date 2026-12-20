//! Where VST 3 plugins live: the bundle extension and the folders a host searches (the portal's "Plugin
//! Locations").
//!
//! [`search_paths`] is a pure function of a [`SearchEnv`], the values a host would read from the process: the
//! OS, the home and application-data folders and the host's own folder. A test builds the environment of any
//! OS on any host, and an app that wants the real one calls [`SearchEnv::from_process`].
//!
//! # Order and numbers
//!
//! The list is the portal's: its folders in the order it numbers them, which is the order a host scans them
//! ("The host should scan, at first, higher level of priority. First found plug-in (for a given Processor UID)
//! has to be used."). Each folder has a [`Level`], and its [`index`](SearchPath::index) is **the portal's
//! number for it** (1-based, counted over the whole list of its OS), so a folder left out for an unset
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
//! # Examples
//!
//! ```
//! use std::path::PathBuf;
//! use tutti_vst3::{Level, Os, SearchEnv, search_paths};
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

/// The OS whose conventions a search follows: the folders and what an absolute path looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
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
/// # Examples
///
/// ```
/// use tutti_vst3::{Os, SearchEnv};
///
/// let env = SearchEnv { os: Os::Windows, ..SearchEnv::default() };
/// assert_eq!(env.app_dir, None);
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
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
    /// The environment of this process: [`Os::current`], `HOME`, `LOCALAPPDATA` and `COMMONPROGRAMFILES`,
    /// and `app_dir` from the folder of the running executable (the application folder of the portal; on
    /// macOS the enclosing `.app` bundle, when the executable is in one, else the executable's folder).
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
        // `Foo.app/Contents/MacOS/foo`: the folder the portal's `Contents/VST3` is in.
        let app_dir = match Os::current() {
            Os::MacOs => exe_dir.as_deref().and_then(|dir| {
                dir.ancestors()
                    .find(|a| a.extension().is_some_and(|e| e == "app"))
                    .map(std::path::Path::to_path_buf)
            }),
            _ => None,
        }
        .or(exe_dir);
        SearchEnv {
            os: Os::current(),
            home: var("HOME").map(PathBuf::from),
            local_app_data: var("LOCALAPPDATA").map(PathBuf::from),
            common_program_files: var("COMMONPROGRAMFILES").map(PathBuf::from),
            app_dir,
        }
    }
}

/// How widely a search folder is shared: the portal's three levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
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
/// use tutti_vst3::{Level, SearchPath};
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
    /// The portal's number for the folder, counted from 1 over its OS's list: smaller is earlier.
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
/// use tutti_vst3::{Level, Os, SearchEnv, search_paths};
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
            .map(|b| parts.iter().fold(b.to_path_buf(), |p, part| p.join(part)))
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
            drive || bytes.starts_with(b"\\\\")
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

    fn join(base: &str, parts: &[&str]) -> PathBuf {
        parts.iter().fold(PathBuf::from(base), |p, s| p.join(s))
    }

    fn rows(paths: &[SearchPath]) -> Vec<(Level, u16, PathBuf)> {
        paths
            .iter()
            .map(|p| (p.group, p.index, p.path.clone()))
            .collect()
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
                (
                    Level::User,
                    1,
                    join("/Users/ada", &["Library", "Audio", "Plug-ins", "VST3"])
                ),
                (
                    Level::Global,
                    2,
                    PathBuf::from("/Library/Audio/Plug-ins/VST3")
                ),
                (
                    Level::Global,
                    3,
                    PathBuf::from("/Network/Library/Audio/Plug-ins/VST3")
                ),
                (
                    Level::Application,
                    4,
                    join("/Applications/Host.app", &["Contents", "VST3"])
                ),
            ]
        );
    }

    #[test]
    fn windows_follows_the_portals_three_folders() {
        // Portal, Windows: 1 User, 2 Global (native Program Files), 3 Application.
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
                    join(
                        "C:\\Users\\ada\\AppData\\Local",
                        &["Programs", "Common", "VST3"]
                    )
                ),
                (
                    Level::Global,
                    2,
                    join("C:\\Program Files\\Common Files", &["VST3"])
                ),
                (Level::Application, 3, join("D:\\Host", &["VST3"])),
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
                (Level::User, 1, join("/home/ada", &[".vst3"])),
                (Level::Global, 2, PathBuf::from("/usr/lib64/vst3")),
                (Level::Global, 3, PathBuf::from("/usr/lib/vst3")),
                (Level::Global, 4, PathBuf::from("/usr/local/lib64/vst3")),
                (Level::Global, 5, PathBuf::from("/usr/local/lib/vst3")),
                (Level::Application, 6, join("/opt/host", &["vst3"])),
            ]
        );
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
            [(Level::Application, 3, join("C:\\Host", &["VST3"]))]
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
    fn from_process_reads_this_builds_os() {
        assert_eq!(SearchEnv::from_process().os, Os::current());
        assert!(
            SearchEnv::from_process()
                .app_dir
                .is_some_and(|d| Path::new(&d).is_absolute())
        );
    }
}
