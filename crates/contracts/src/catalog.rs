use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Snapshot of the model-pack index.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct CatalogSnapshot {
    /// Origin of the displayed snapshot.
    pub source: CatalogSource,
    /// Snapshot timestamp in epoch milliseconds.
    pub fetched_at_ms: u64,
    /// Most recent sanitized refresh error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
    /// Number of invalid packs omitted.
    pub warnings: u32,
    /// Categories in index order.
    pub categories: Vec<CatalogCategory>,
}

/// Display category in a pack index.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct CatalogCategory {
    /// Display name.
    pub name: String,
    /// Packs in source order.
    pub packs: Vec<CatalogPack>,
}

/// An entry in the pack index.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct CatalogPack {
    /// Stable URL-derived ID.
    pub id: String,
    /// Pack display name.
    pub name: String,
    /// Resource list URL.
    pub url: String,
}

/// Parsed resource list for one pack.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct PackPreview {
    /// Pack metadata.
    pub pack: CatalogPack,
    /// Valid resources.
    pub items: Vec<PackPreviewItem>,
    /// Invalid entries and their original indices.
    pub invalid: Vec<InvalidItem>,
}

/// A resource-list item shared by pack and legacy import formats.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct ResourceItem {
    /// Display label.
    pub name: String,
    /// Source URL.
    pub url: String,
    /// Target category without aliasing.
    #[serde(rename = "type")]
    pub category: String,
}

/// A resource-list item with metadata discovered for the pack preview.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct PackPreviewItem {
    /// The original resource entry.
    #[serde(flatten)]
    pub resource: ResourceItem,
    /// Provider-reported size in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub size_bytes: Option<u64>,
    /// Whether the resolved target file exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub present: Option<bool>,
}

/// An invalid entry alongside valid resources.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct InvalidItem {
    /// Zero-based position in the source array.
    pub index: usize,
    /// Sanitized validation reason.
    pub reason: String,
}

/// Destination shown in the model category selector.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct ModelCategory {
    /// Category name.
    pub name: String,
    /// Resolved destination directory.
    pub dir: String,
    /// Whether this category is shown in the common group.
    pub common: bool,
}

/// A refreshed catalog became available.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct CatalogUpdated {
    /// Origin of the new snapshot.
    pub source: CatalogSource,
    /// Snapshot timestamp in epoch milliseconds.
    pub fetched_at_ms: u64,
}

/// Origin of the active catalog.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum CatalogSource {
    /// The configured index source.
    Remote,
    /// Last-good snapshot on disk.
    Cache,
    /// Bundled snapshot.
    Bundled,
}
