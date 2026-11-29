//! Pure domain rules of the Resource Manager: validated value objects and state transitions.
//!
//! This crate depends only on `thiserror`. It has no serde, no async runtime and no I/O
//! (`01-architecture.md` section 4).

#![warn(missing_docs)]

pub mod acquisition;
pub mod comfy_runtime;
pub mod custom_nodes;
pub mod outputs;
pub mod shared;
