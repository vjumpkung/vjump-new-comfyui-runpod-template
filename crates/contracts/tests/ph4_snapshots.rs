//! Public wire fixtures for PH4 custom-node jobs, the legacy LEG-2/LEG-3 shapes and events.

use contracts::{
    legacy::InstallCustomNodeRequest,
    v1::{
        CreateNodeJobRequest, DependencyMethod, ErrorEnvelope, NodeItem, NodeItemEvent,
        NodeItemStatus, NodeJob, NodeJobSummary, WsEvent, WsFrame,
    },
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

fn verify<T: DeserializeOwned + Serialize>(expected: &Value) {
    let decoded: T = serde_json::from_value(expected.clone()).unwrap();
    assert_eq!(&serde_json::to_value(decoded).unwrap(), expected);
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("snapshots/ph4_nodes.json")).unwrap()
}

/// Whether `keys` appear in `text` in the given order.
fn in_order(text: &str, keys: &[&str]) -> bool {
    let positions: Vec<usize> = keys
        .iter()
        .map(|key| text.find(&format!("\"{key}\":")).unwrap())
        .collect();
    positions.windows(2).all(|pair| pair[0] < pair[1])
}

#[test]
fn jobs_and_summaries() {
    let fixture = fixture();
    verify::<NodeJob>(&fixture["job"]);
    verify::<NodeJob>(&fixture["finished_job"]);
    verify::<NodeJobSummary>(&fixture["summary"]);
}

#[test]
fn field_order_matches_leg_2() {
    let job: NodeJob = serde_json::from_value(fixture()["job"].clone()).unwrap();
    let text = serde_json::to_string(&job).unwrap();
    assert!(
        in_order(
            &text,
            &[
                "job_id",
                "status",
                "message",
                "restarted",
                "created_at",
                "results"
            ]
        ),
        "{text}"
    );

    let item = serde_json::to_string(&job.results[0]).unwrap();
    assert!(
        in_order(
            &item,
            &[
                "index",
                "url",
                "repository",
                "status",
                "dependency_method",
                "message",
                "logs"
            ]
        ),
        "{item}"
    );
}

#[test]
fn summary_omits_logs_and_nulls_are_never_skipped() {
    let fixture = fixture();
    let summary = fixture["summary"]["results"].as_array().unwrap();
    assert!(summary.iter().all(|item| item.get("logs").is_none()));

    let item = NodeItem {
        index: 0,
        url: "ftp://example.invalid/x".into(),
        repository: None,
        status: NodeItemStatus::Failed,
        dependency_method: None,
        message: "m".into(),
        logs: Vec::new(),
    };
    let value = serde_json::to_value(&item).unwrap();
    assert_eq!(value["repository"], Value::Null);
    assert_eq!(value["dependency_method"], Value::Null);
    assert!(value.as_object().unwrap().contains_key("repository"));
    assert!(value.as_object().unwrap().contains_key("dependency_method"));

    let event = WsEvent::NodeItem(NodeItemEvent {
        job_id: "j".into(),
        index: 0,
        url: "u".into(),
        repository: None,
        status: NodeItemStatus::Queued,
        dependency_method: None,
        message: "m".into(),
    });
    let value = serde_json::to_value(&event).unwrap();
    assert!(
        value["data"]
            .as_object()
            .unwrap()
            .contains_key("repository")
    );
    assert_eq!(value["data"]["repository"], Value::Null);
    assert_eq!(value["data"]["dependency_method"], Value::Null);
}

#[test]
fn dependency_method_wire_names() {
    for (method, wire) in [
        (DependencyMethod::NoDependencies, "none"),
        (DependencyMethod::InstallPy, "install.py"),
        (DependencyMethod::RequirementsTxt, "requirements.txt"),
    ] {
        assert_eq!(serde_json::to_value(method).unwrap(), json!(wire));
        assert_eq!(
            serde_json::from_value::<DependencyMethod>(json!(wire)).unwrap(),
            method
        );
    }
}

#[test]
fn requests_and_error_envelope() {
    let fixture = fixture();
    verify::<CreateNodeJobRequest>(&fixture["create_request"]);
    verify::<InstallCustomNodeRequest>(&fixture["legacy_request_urls"]);
    verify::<InstallCustomNodeRequest>(&fixture["legacy_request_url"]);
    verify::<ErrorEnvelope>(&fixture["invalid_envelope"]);
}

#[test]
fn events() {
    verify::<Vec<WsFrame>>(&fixture()["events"]);
}
