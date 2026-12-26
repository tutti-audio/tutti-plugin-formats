/// The size of a name field, in bytes, the terminating NUL included.
///
/// Some CLAP structs carry a name (a port's name, a note name) in a fixed array that one side fills
/// and the other reads. The array always has the terminating NUL, so a text of at most `size - 1`
/// bytes fits. A field is read bounded by its size, and a text that does not fit is refused rather
/// than cut.
///
/// # Examples
///
/// ```
/// use tutti_clap::{CLAP_NAME_SIZE, CLAP_PATH_SIZE};
///
/// assert_eq!(CLAP_NAME_SIZE, 256);
/// assert_eq!(CLAP_PATH_SIZE, 1024);
/// ```
pub const CLAP_NAME_SIZE: usize = clap_sys::string_sizes::CLAP_NAME_SIZE;

/// The size of a path field, in bytes, the terminating NUL included.
pub const CLAP_PATH_SIZE: usize = clap_sys::string_sizes::CLAP_PATH_SIZE;
