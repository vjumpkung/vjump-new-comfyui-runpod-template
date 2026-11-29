//! Public wire fixtures for PH3 downloads, packs, settings and events.

use contracts::{
    legacy::ImportModelsResponse,
    v1::{BatchResponse, CatalogSnapshot, DownloadJob, PackPreview, SettingsResponse, WsFrame},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

fn verify<T: DeserializeOwned + Serialize>(expected: &Value) {
    let decoded: T = serde_json::from_value(expected.clone()).unwrap();
    assert_eq!(&serde_json::to_value(decoded).unwrap(), expected);
}

#[test]
fn catalog_and_preview() {
    let fixture: Value = serde_json::from_str(include_str!("snapshots/ph3_catalog.json")).unwrap();
    verify::<CatalogSnapshot>(&fixture["catalog"]);
    verify::<PackPreview>(&fixture["preview"]);
}

#[test]
fn download_and_credentials() {
    let fixture: Value =
        serde_json::from_str(include_str!("snapshots/ph3_downloads.json")).unwrap();
    verify::<DownloadJob>(&fixture["job"]);
    verify::<BatchResponse>(&fixture["batch"]);
    verify::<SettingsResponse>(&fixture["settings"]);
    verify::<ImportModelsResponse>(&fixture["legacy"]);
    verify::<Vec<WsFrame>>(&fixture["events"]);
}
