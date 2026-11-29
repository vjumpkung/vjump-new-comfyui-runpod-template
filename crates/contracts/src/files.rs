//! Output gallery and model library wire types (FR-BE-OUT-2, FR-BE-LIB-1).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Inline preview kind reported for a generated output.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MediaKind {
    /// Raster image.
    Image,
    /// Video.
    Video,
    /// Audio.
    Audio,
    /// A downloadable file without a media preview.
    Other,
}

/// An output under the configured output directory.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct OutputFile {
    /// Relative path used in file and thumbnail requests.
    pub path: String,
    /// Filename without its parent directories.
    pub name: String,
    /// Size in bytes.
    pub size: u64,
    /// Last modification time in Unix milliseconds.
    pub mtime_ms: u64,
    /// Preview type.
    pub kind: MediaKind,
}

/// One page of the gallery.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct OutputPage {
    /// The files in this page.
    pub items: Vec<OutputFile>,
    /// Requested page, starting at 1.
    pub page: u32,
    /// Total pages, or 0 when empty.
    pub total_pages: u32,
}

/// A model in the selected category.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct ModelFile {
    /// Path relative to the category directory.
    pub name: String,
    /// Size in bytes.
    pub size: u64,
    /// Last modification time in Unix milliseconds.
    pub mtime_ms: u64,
}

/// Body of `POST /api/v1/library/rename`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct RenameModelRequest {
    /// Model category.
    pub category: String,
    /// Current relative path.
    pub name: String,
    /// New basename in the same directory.
    pub new_name: String,
}
