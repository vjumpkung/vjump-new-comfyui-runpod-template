//! Stable wire shapes for output and library results.

use contracts::v1::{ModelFile, OutputPage, RenameModelRequest};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

fn verify<T: DeserializeOwned + Serialize>(expected: &Value) {
    let decoded: T = serde_json::from_value(expected.clone()).unwrap();
    assert_eq!(&serde_json::to_value(decoded).unwrap(), expected);
}

#[test]
fn files_and_rename_request() {
    let fixture: Value = serde_json::from_str(include_str!("snapshots/ph5_files.json")).unwrap();
    verify::<OutputPage>(&fixture["output_page"]);
    verify::<Vec<ModelFile>>(&fixture["library"]);
    verify::<RenameModelRequest>(&fixture["rename_model"]);
}
