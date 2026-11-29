use std::fmt;

use thiserror::Error;

/// Longest accepted name in bytes, the limit of common filesystems.
pub const MAX_NAME_BYTES: usize = 255;

/// Why a string is not a [`SafeName`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SafeNameError {
    /// The name is empty.
    #[error("name is empty")]
    Empty,
    /// The name is longer than [`MAX_NAME_BYTES`] bytes.
    #[error("name is {len} bytes, the limit is {MAX_NAME_BYTES}")]
    TooLong {
        /// Length of the rejected name in bytes.
        len: usize,
    },
    /// The name is `.` or `..`.
    #[error("name is a relative directory reference")]
    DirectoryReference,
    /// The name contains `/` or `\`.
    #[error("name contains a path separator")]
    Separator,
    /// The name contains NUL or another control character.
    #[error("name contains a control character")]
    ControlCharacter,
    /// The name ends with a dot or a space, which Windows silently strips.
    #[error("name ends with a dot or a space")]
    TrailingDotOrSpace,
    /// The name is a reserved Windows device name such as `CON` or `LPT1`.
    #[error("name is a reserved device name")]
    ReservedName,
}

/// One validated path segment: no separators, no `..`, no NUL or control characters, no
/// Windows-reserved device names and no trailing dot or space (NFR-SEC-3).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SafeName(String);

impl SafeName {
    /// Validates `value` and wraps it.
    pub fn new(value: impl Into<String>) -> Result<Self, SafeNameError> {
        let value = value.into();
        validate(&value)?;
        Ok(Self(value))
    }

    /// The validated name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for SafeName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SafeName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<&str> for SafeName {
    type Error = SafeNameError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

fn validate(value: &str) -> Result<(), SafeNameError> {
    if value.is_empty() {
        return Err(SafeNameError::Empty);
    }
    if value.len() > MAX_NAME_BYTES {
        return Err(SafeNameError::TooLong { len: value.len() });
    }
    if value == "." || value == ".." {
        return Err(SafeNameError::DirectoryReference);
    }
    if value.contains(['/', '\\']) {
        return Err(SafeNameError::Separator);
    }
    if value.chars().any(char::is_control) {
        return Err(SafeNameError::ControlCharacter);
    }
    if value.ends_with(['.', ' ']) {
        return Err(SafeNameError::TrailingDotOrSpace);
    }
    if is_reserved_device_name(value) {
        return Err(SafeNameError::ReservedName);
    }
    Ok(())
}

/// `CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9` and `LPT1`-`LPT9`, case-insensitive, with or
/// without an extension (`con.txt` is reserved too).
fn is_reserved_device_name(value: &str) -> bool {
    let base = value
        .split('.')
        .next()
        .unwrap_or(value)
        .trim_end_matches(' ');
    let upper = base.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            upper
                .strip_prefix(prefix)
                .is_some_and(|digit| matches!(digit.as_bytes(), [b'1'..=b'9']))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_ordinary_names() {
        for name in [
            "model.safetensors",
            "app-abc123.js",
            ".well-known",
            "a b",
            "ไทย.txt",
            "COM10",
            "console",
            "LPT0",
        ] {
            let safe = SafeName::new(name).unwrap();
            assert_eq!(safe.as_str(), name);
            assert_eq!(safe.as_ref(), name);
            assert_eq!(safe.to_string(), name);
        }
    }

    #[test]
    fn rejects_empty_and_directory_references() {
        assert_eq!(SafeName::new(""), Err(SafeNameError::Empty));
        assert_eq!(SafeName::new("."), Err(SafeNameError::DirectoryReference));
        assert_eq!(SafeName::new(".."), Err(SafeNameError::DirectoryReference));
    }

    #[test]
    fn rejects_separators() {
        for name in ["a/b", "/a", "a/", "a\\b", "..\\x", "../x", "\\"] {
            assert_eq!(SafeName::new(name), Err(SafeNameError::Separator), "{name}");
        }
    }

    #[test]
    fn rejects_control_characters() {
        for name in ["a\0b", "\0", "a\nb", "a\tb", "a\u{7f}b", "a\u{85}b"] {
            assert_eq!(
                SafeName::new(name),
                Err(SafeNameError::ControlCharacter),
                "{name:?}"
            );
        }
    }

    #[test]
    fn rejects_trailing_dot_or_space() {
        for name in ["a.", "a ", "a...", "a. "] {
            assert_eq!(
                SafeName::new(name),
                Err(SafeNameError::TrailingDotOrSpace),
                "{name:?}"
            );
        }
    }

    #[test]
    fn rejects_reserved_device_names_in_any_case_with_or_without_extension() {
        for name in [
            "CON",
            "con",
            "Prn",
            "AUX",
            "nul",
            "COM1",
            "com9",
            "LPT1",
            "lpt9",
            "con.txt",
            "NUL.tar.gz",
            "Com3.log",
            "con .txt",
        ] {
            assert_eq!(
                SafeName::new(name),
                Err(SafeNameError::ReservedName),
                "{name}"
            );
        }
    }

    #[test]
    fn length_limit_counts_bytes() {
        assert!(SafeName::new("a".repeat(MAX_NAME_BYTES)).is_ok());
        let too_long = "a".repeat(MAX_NAME_BYTES + 1);
        assert_eq!(
            SafeName::new(too_long),
            Err(SafeNameError::TooLong {
                len: MAX_NAME_BYTES + 1
            })
        );
        // 86 three-byte characters are 258 bytes but only 86 characters.
        assert!(matches!(
            SafeName::new("ไ".repeat(86)),
            Err(SafeNameError::TooLong { len: 258 })
        ));
    }

    #[test]
    fn try_from_str_and_error_messages() {
        assert!(SafeName::try_from("ok").is_ok());
        assert_eq!(
            SafeName::try_from("a/b").unwrap_err().to_string(),
            "name contains a path separator"
        );
        assert_eq!(SafeNameError::Empty.to_string(), "name is empty");
        assert_eq!(
            SafeNameError::TooLong { len: 300 }.to_string(),
            "name is 300 bytes, the limit is 255"
        );
    }
}
