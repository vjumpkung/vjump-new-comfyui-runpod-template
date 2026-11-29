//! PH2 snapshot examples for the system, runtime, log and WebSocket wire shapes.

use contracts::v1::{LogsResponse, RuntimeStatus, ServiceLink, SystemInfo, WsFrame};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

fn verify<T: DeserializeOwned + Serialize>(expected: &Value) {
    let decoded: T = serde_json::from_value(expected.clone()).unwrap();
    let encoded = serde_json::to_value(decoded).unwrap();
    assert_eq!(&encoded, expected);
}

#[test]
fn runtime_and_log_snapshots() {
    let expected: Value = serde_json::from_str(include_str!("snapshots/ph2_runtime.json")).unwrap();
    verify::<Vec<RuntimeStatus>>(&expected["runtimes"]);
    verify::<LogsResponse>(&expected["logs"]);
}

#[test]
fn system_and_service_link_snapshots() {
    let expected: Value = serde_json::from_str(include_str!("snapshots/ph2_system.json")).unwrap();
    verify::<Vec<SystemInfo>>(&expected["systems"]);
    verify::<Vec<ServiceLink>>(&expected["links"]);
}

#[test]
fn websocket_reuses_the_tagged_wire_shape_for_every_event() {
    let expected: Value =
        serde_json::from_str(include_str!("snapshots/ph2_websocket.json")).unwrap();
    verify::<Vec<WsFrame>>(&expected);
}
