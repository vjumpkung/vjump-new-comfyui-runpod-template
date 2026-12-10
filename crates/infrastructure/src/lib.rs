//! Adapters of the Resource Manager: environment configuration, redacted logging, path
//! containment and (in later phases) subprocesses, HTTP clients and JSON stores.
//!
//! Nothing here knows axum or the contract DTOs (`01-architecture.md` section 4).

pub mod catalog;
pub mod categories;
pub mod comfy_api;
pub mod comfy_runtime;
pub mod command;
pub mod config;
pub mod credentials;
pub mod custom_nodes;
pub mod download_engines;
pub mod download_queue;
pub mod files;
pub mod fs;
pub mod logging;
pub mod manager_lock;
pub mod model_sources;
pub mod program_log;
pub mod shared;
pub mod system;
pub mod tunnels;
