//! Wire contracts of the Resource Manager: plain serde DTOs with stable wire names.
//!
//! Every shape here has a JSON snapshot test in `tests/snapshots`. The v1 types also
//! derive [`ts_rs::TS`], and `cargo test -p contracts` exports their TypeScript
//! declarations to `web/src/shared/api/contracts` (never hand-edited).

#![warn(missing_docs)]

mod acquisition;
mod catalog;
mod events;
mod files;
mod nodes;
mod runtime;
mod system;

/// REST v1 DTOs (`/api/v1`), shared with the browser UI through generated TypeScript.
pub mod v1 {
    use serde::{Deserialize, Serialize};
    use ts_rs::TS;

    pub use crate::{
        acquisition::*, catalog::*, events::*, files::*, nodes::*, runtime::*, system::*,
    };

    /// Liveness status reported by `GET /api/v1/health`.
    ///
    /// There is a single value, so the TypeScript type is the literal `"ok"`.
    #[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
    #[serde(rename_all = "snake_case")]
    pub enum HealthStatus {
        /// The manager is up and serving requests.
        Ok,
    }

    /// Body of `GET /api/v1/health` (`04-contracts.md` section 2).
    #[derive(Serialize, Deserialize, Debug, Clone, PartialEq, TS)]
    #[ts(export)]
    pub struct HealthResponse {
        /// Always `"ok"` while the manager answers.
        pub status: HealthStatus,
        /// Manager version (`CARGO_PKG_VERSION`).
        pub version: String,
        /// Git commit the manager was built from, or `"unknown"`.
        pub commit: String,
    }

    /// Error envelope returned for every v1 failure (`04-contracts.md` section 1).
    #[derive(Serialize, Deserialize, Debug, Clone, PartialEq, TS)]
    #[ts(export)]
    pub struct ErrorEnvelope {
        /// The error itself.
        pub error: ErrorBody,
    }

    /// Payload of an [`ErrorEnvelope`].
    #[derive(Serialize, Deserialize, Debug, Clone, PartialEq, TS)]
    #[ts(export)]
    pub struct ErrorBody {
        /// Stable `snake_case` error code, for example `not_found`. The UI translates the code, not the message.
        pub code: String,
        /// Human-readable English message, sanitized.
        pub message: String,
        /// Optional structured details; the key is absent when there are none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        pub details: Option<serde_json::Value>,
    }
}

/// Legacy contracts (LEG) that external scripts depend on. Frozen; the UI never calls them.
pub mod legacy {
    use serde::{Deserialize, Serialize};

    /// Body of LEG-1 `GET /api/checkcuda` (`04-contracts.md` section 5). Frozen shape.
    #[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
    pub struct CheckCudaResponse {
        /// Whether CUDA is available to PyTorch.
        pub cuda: bool,
        /// GPU name, or an empty string when unknown.
        pub gpu_name: String,
        /// PyTorch version, or an empty string when unknown.
        pub pytorch_version: String,
        /// `RUNPOD_POD_ID`, or an empty string.
        pub runpod_id: String,
        /// `"RUNNING"` when the runtime is running or external, otherwise `"NOT_RUNNING"`.
        pub status: String,
        /// Always `"COMFY"`.
        pub ui: String,
    }

    /// Frozen success response of LEG-4 `POST /api/import_models`.
    #[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
    pub struct ImportModelsResponse {
        /// Always `"received"` when the list was accepted.
        pub status: String,
        /// Legacy acknowledgment message.
        pub message: String,
    }

    /// Body of LEG-2 `POST /api/install_custom_node`. Frozen shape.
    ///
    /// Exactly one of `urls` and `url` is expected. The server checks that itself so it can
    /// answer with the legacy `{"detail": ...}` error shape.
    #[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
    pub struct InstallCustomNodeRequest {
        /// Repository URLs, 1 to 100.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub urls: Option<Vec<String>>,
        /// A single repository URL.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub url: Option<String>,
    }
}
