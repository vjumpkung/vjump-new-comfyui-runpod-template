//! Use cases of the Resource Manager: concrete structs with an `execute` method, plus the
//! port traits they need (`01-architecture.md` section 1).
//!
//! This crate has no serde, no Tokio, no axum, no reqwest and no filesystem access.

#![warn(missing_docs)]

pub mod acquisition;
pub mod comfy_runtime;
pub mod custom_nodes;
pub mod files;
pub mod health;
