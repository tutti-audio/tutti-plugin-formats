//! The sizes of CLAP's fixed string fields (string-sizes.h).

/// The size of a name field, in bytes, the terminating NUL included.
pub const NAME_SIZE: usize = clap_sys::string_sizes::CLAP_NAME_SIZE;

/// The size of a path field, in bytes, the terminating NUL included.
pub const PATH_SIZE: usize = clap_sys::string_sizes::CLAP_PATH_SIZE;
