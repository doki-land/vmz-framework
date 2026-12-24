//! Node N-API bindings for the VMZ workspace session.
//!
//! Coarse-grained only; no per-AST JS callbacks.
//!
//! Native entry points live behind `cfg(not(test))` so `cargo test -p vmz-napi`
//! links pure wire tests without requiring the Node-API host symbols.

#![deny(missing_docs)]

pub mod pack;

#[cfg(not(test))]
#[path = "library.rs"]
pub mod library;

#[cfg(not(test))]
pub mod node;
