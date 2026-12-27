//! CLI command handlers.
//!
//! Per `crates/overdrive-cli/CLAUDE.md`, handlers are plain `async fn`
//! that return typed `Result`s — integration tests call them directly
//! as Rust functions rather than spawning `overdrive` as a subprocess.
//! The binary (`main.rs`) is a thin wrapper that parses `argv`, constructs
//! production adapters, and dispatches into the matching handler here.

pub mod cluster;
pub mod deploy;
mod ndjson;
pub mod node;
pub mod route;
pub mod serve;
pub mod serve_lifetime;
pub mod tunnel;
pub mod workload;
