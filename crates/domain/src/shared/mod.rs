//! Shared kernel: value objects used by several bounded contexts.

mod relative_path;
mod safe_name;

pub use relative_path::{RelativePath, RelativePathError};
pub use safe_name::{MAX_NAME_BYTES, SafeName, SafeNameError};
