//! The sizes of CLAP's fixed string fields (string-sizes.h).
//!
//! Some CLAP structs carry a name or a path in a fixed array that the plugin or the host fills and the other
//! side reads (a port's name, a note name). The array always holds the terminating NUL, so a
//! text of at most `size - 1` bytes fits. The binding reads such a field bounded by its size and refuses a
//! text that does not fit rather than cutting it.
//!
//! # Examples
//!
//! ```
//! use tutti_clap::string_sizes::{NAME_SIZE, PATH_SIZE};
//!
//! assert_eq!(NAME_SIZE, 256);
//! assert_eq!(PATH_SIZE, 1024);
//! ```

/// The size of a name field, in bytes, the terminating NUL included.
pub const NAME_SIZE: usize = clap_sys::string_sizes::CLAP_NAME_SIZE;

/// The size of a path field, in bytes, the terminating NUL included.
pub const PATH_SIZE: usize = clap_sys::string_sizes::CLAP_PATH_SIZE;
