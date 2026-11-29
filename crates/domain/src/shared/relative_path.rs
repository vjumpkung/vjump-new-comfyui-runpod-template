use std::fmt;

use thiserror::Error;

use super::safe_name::{SafeName, SafeNameError};

/// Why a string is not a [`RelativePath`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RelativePathError {
    /// The path is empty.
    #[error("path is empty")]
    Empty,
    /// The path starts with `/`.
    #[error("path is absolute")]
    Absolute,
    /// The path has an empty segment (`a//b` or a trailing `/`).
    #[error("path has an empty segment")]
    EmptySegment,
    /// A segment is not a [`SafeName`].
    #[error("invalid path segment {segment:?}: {source}")]
    Segment {
        /// The rejected segment.
        segment: String,
        /// Why the segment was rejected.
        source: SafeNameError,
    },
}

/// A relative path made of one or more [`SafeName`] segments separated by `/`.
///
/// It cannot be absolute and cannot contain `.`, `..`, empty segments or backslashes, so
/// joining it to a root never leaves that root lexically.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RelativePath {
    segments: Vec<SafeName>,
}

impl RelativePath {
    /// Parses a `/`-separated relative path.
    pub fn new(value: &str) -> Result<Self, RelativePathError> {
        if value.is_empty() {
            return Err(RelativePathError::Empty);
        }
        if value.starts_with('/') {
            return Err(RelativePathError::Absolute);
        }
        let mut segments = Vec::new();
        for segment in value.split('/') {
            if segment.is_empty() {
                return Err(RelativePathError::EmptySegment);
            }
            let name = SafeName::new(segment).map_err(|source| RelativePathError::Segment {
                segment: segment.to_owned(),
                source,
            })?;
            segments.push(name);
        }
        Ok(Self { segments })
    }

    /// The validated segments, in order. There is always at least one.
    pub fn segments(&self) -> &[SafeName] {
        &self.segments
    }
}

impl fmt::Display for RelativePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, segment) in self.segments.iter().enumerate() {
            if index > 0 {
                f.write_str("/")?;
            }
            f.write_str(segment.as_str())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_segments_and_displays_them_joined() {
        let path = RelativePath::new("loras/sdxl/style.safetensors").unwrap();
        let names: Vec<&str> = path.segments().iter().map(SafeName::as_str).collect();
        assert_eq!(names, ["loras", "sdxl", "style.safetensors"]);
        assert_eq!(path.to_string(), "loras/sdxl/style.safetensors");
        assert_eq!(RelativePath::new("a").unwrap().to_string(), "a");
    }

    #[test]
    fn rejects_empty_and_absolute_paths() {
        assert_eq!(RelativePath::new(""), Err(RelativePathError::Empty));
        assert_eq!(RelativePath::new("/a"), Err(RelativePathError::Absolute));
        assert_eq!(
            RelativePath::new("/etc/passwd"),
            Err(RelativePathError::Absolute)
        );
    }

    #[test]
    fn rejects_empty_segments() {
        for path in ["a//b", "a/", "a/b/"] {
            assert_eq!(
                RelativePath::new(path),
                Err(RelativePathError::EmptySegment),
                "{path}"
            );
        }
    }

    #[test]
    fn rejects_unsafe_segments() {
        let cases = [
            ("a/../b", "..", SafeNameError::DirectoryReference),
            ("./a", ".", SafeNameError::DirectoryReference),
            ("a\\b", "a\\b", SafeNameError::Separator),
            ("a/con/b", "con", SafeNameError::ReservedName),
            ("a/b\0", "b\0", SafeNameError::ControlCharacter),
        ];
        for (path, segment, source) in cases {
            assert_eq!(
                RelativePath::new(path),
                Err(RelativePathError::Segment {
                    segment: segment.to_owned(),
                    source,
                }),
                "{path:?}"
            );
        }
    }

    #[test]
    fn error_messages_name_the_problem() {
        assert_eq!(RelativePathError::Empty.to_string(), "path is empty");
        assert_eq!(RelativePathError::Absolute.to_string(), "path is absolute");
        assert_eq!(
            RelativePathError::EmptySegment.to_string(),
            "path has an empty segment"
        );
        assert_eq!(
            RelativePath::new("a/../b").unwrap_err().to_string(),
            "invalid path segment \"..\": name is a relative directory reference"
        );
    }
}
