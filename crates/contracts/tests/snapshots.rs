//! JSON snapshot tests: every DTO serializes to exactly its snapshot file, and the snapshot
//! deserializes back to the same value (`01-architecture.md` section 8).

use contracts::legacy::CheckCudaResponse;
use contracts::v1::{ErrorBody, ErrorEnvelope, HealthResponse, HealthStatus};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::fmt::Debug;

fn assert_snapshot<T>(value: &T, snapshot: &str)
where
    T: Serialize + DeserializeOwned + PartialEq + Debug,
{
    let expected: Value = serde_json::from_str(snapshot).expect("snapshot is valid JSON");
    assert_eq!(
        serde_json::to_value(value).unwrap(),
        expected,
        "serialized value differs from the snapshot"
    );
    let back: T = serde_json::from_value(expected).expect("snapshot deserializes");
    assert_eq!(&back, value, "deserialized snapshot differs from the value");
}

#[test]
fn health_response() {
    let value = HealthResponse {
        status: HealthStatus::Ok,
        version: "0.1.0".into(),
        commit: "abc1234".into(),
    };
    assert_snapshot(&value, include_str!("snapshots/health_response.json"));
}

#[test]
fn error_envelope_with_details() {
    let value = ErrorEnvelope {
        error: ErrorBody {
            code: "token_required".into(),
            message: "Hugging Face token required.".into(),
            details: Some(json!({ "provider": "huggingface" })),
        },
    };
    assert_snapshot(
        &value,
        include_str!("snapshots/error_envelope_with_details.json"),
    );
}

#[test]
fn error_envelope_without_details_omits_the_key() {
    let value = ErrorEnvelope {
        error: ErrorBody {
            code: "not_found".into(),
            message: "Not found.".into(),
            details: None,
        },
    };
    let snapshot = include_str!("snapshots/error_envelope_without_details.json");
    assert_snapshot(&value, snapshot);
    let json = serde_json::to_value(&value).unwrap();
    assert!(json["error"].get("details").is_none());
}

#[test]
fn leg1_check_cuda() {
    let value = CheckCudaResponse {
        cuda: true,
        gpu_name: "NVIDIA RTX 4090".into(),
        pytorch_version: "2.10.0+cu130".into(),
        runpod_id: "abc123".into(),
        status: "RUNNING".into(),
        ui: "COMFY".into(),
    };
    assert_snapshot(&value, include_str!("snapshots/leg1_check_cuda.json"));
}
