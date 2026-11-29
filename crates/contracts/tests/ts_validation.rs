//! Validates that ts-rs output agrees with the serde wire format for the two patterns the
//! contracts rely on (`09-traceability.md` section 3): optional fields and tagged WebSocket
//! frames `{ "type", "seq", "data" }`.
//!
//! The types below exist only for this test. They are not exported to `web/`.
//! `TS_RS_LARGE_INT=number` comes from `.cargo/config.toml` through `Config::from_env()`.

use contracts::v1::{ErrorBody, ErrorEnvelope, HealthResponse, HealthStatus};
use serde::{Deserialize, Serialize};
use serde_json::json;
use ts_rs::{Config, TS};

/// A struct with an optional field, written the way the contracts write them.
#[derive(Serialize, Deserialize, Debug, PartialEq, TS)]
struct Probe {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    note: Option<String>,
}

/// The payload half of a WebSocket frame: adjacently tagged by `type` with the body in `data`.
#[derive(Serialize, Deserialize, Debug, PartialEq, TS)]
#[serde(tag = "type", content = "data")]
enum Event {
    #[serde(rename = "download.removed")]
    DownloadRemoved { id: String },
    #[serde(rename = "log.lines")]
    LogLines { lines: Vec<String> },
}

/// A WebSocket frame: `seq` next to the tagged event, flattened into one JSON object.
#[derive(Serialize, Deserialize, Debug, PartialEq, TS)]
struct Frame {
    seq: u64,
    #[serde(flatten)]
    event: Event,
}

fn cfg() -> Config {
    let cfg = Config::from_env();
    assert_eq!(
        cfg.large_int(),
        "number",
        "TS_RS_LARGE_INT must be `number` (set by .cargo/config.toml)"
    );
    cfg
}

#[test]
fn optional_field_is_optional_in_ts_and_absent_in_json() {
    let cfg = cfg();

    assert_eq!(
        Probe::decl(&cfg),
        "type Probe = { name: string, note?: string, };"
    );

    let none = Probe {
        name: "a".into(),
        note: None,
    };
    let none_json = serde_json::to_value(&none).unwrap();
    assert_eq!(none_json, json!({ "name": "a" }));
    assert!(none_json.get("note").is_none(), "None must omit the key");
    assert_eq!(serde_json::from_value::<Probe>(none_json).unwrap(), none);

    let some = Probe {
        name: "a".into(),
        note: Some("n".into()),
    };
    let some_json = serde_json::to_value(&some).unwrap();
    assert_eq!(some_json, json!({ "name": "a", "note": "n" }));
    assert_eq!(serde_json::from_value::<Probe>(some_json).unwrap(), some);
}

#[test]
fn tagged_frame_json_is_type_seq_data() {
    let frame = Frame {
        seq: 7,
        event: Event::LogLines {
            lines: vec!["hello".into()],
        },
    };
    let value = serde_json::to_value(&frame).unwrap();
    assert_eq!(
        value,
        json!({ "type": "log.lines", "seq": 7, "data": { "lines": ["hello"] } })
    );
    let mut keys: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["data", "seq", "type"]);
    assert_eq!(serde_json::from_value::<Frame>(value).unwrap(), frame);

    let removed = Frame {
        seq: 8,
        event: Event::DownloadRemoved { id: "j1".into() },
    };
    let value = serde_json::to_value(&removed).unwrap();
    assert_eq!(
        value,
        json!({ "type": "download.removed", "seq": 8, "data": { "id": "j1" } })
    );
    assert_eq!(serde_json::from_value::<Frame>(value).unwrap(), removed);
}

#[test]
fn tagged_frame_ts_is_seq_number_intersected_with_the_tagged_union() {
    let cfg = cfg();

    assert_eq!(
        Event::decl(&cfg),
        concat!(
            r#"type Event = { "type": "download.removed", "data": { id: string, } } | "#,
            r#"{ "type": "log.lines", "data": { lines: Array<string>, } };"#
        )
    );
    assert_eq!(
        Frame::decl(&cfg),
        concat!(
            "type Frame = { seq: number, } & (",
            r#"{ "type": "download.removed", "data": { id: string, } } | "#,
            r#"{ "type": "log.lines", "data": { lines: Array<string>, } }"#,
            ");"
        )
    );
}

#[test]
fn contract_types_declare_the_wire_shape() {
    let cfg = cfg();

    assert_eq!(HealthStatus::decl(&cfg), r#"type HealthStatus = "ok";"#);
    let health = HealthResponse::decl(&cfg);
    assert!(health.contains("status: HealthStatus"), "{health}");
    assert!(health.contains("version: string"), "{health}");
    assert!(health.contains("commit: string"), "{health}");

    let body = ErrorBody::decl(&cfg);
    assert!(body.contains("code: string"), "{body}");
    assert!(body.contains("message: string"), "{body}");
    assert!(body.contains("details?: JsonValue"), "{body}");

    let envelope = ErrorEnvelope::decl(&cfg);
    assert!(envelope.contains("error: ErrorBody"), "{envelope}");
}
