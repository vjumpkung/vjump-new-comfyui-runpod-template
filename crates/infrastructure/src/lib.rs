//! Adapters of the Resource Manager: environment configuration, redacted logging, path
//! containment and (in later phases) subprocesses, HTTP clients and JSON stores.
//!
//! Nothing here knows axum or the contract DTOs (`01-architecture.md` section 4).

pub mod comfy_runtime;
pub mod config;
pub mod fs;
pub mod logging;
pub mod manager_lock;
pub mod program_log;
pub mod shared;
pub mod system;
pub mod tunnels;
