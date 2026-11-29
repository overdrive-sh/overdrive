//! The node configuration file loader (ADR-0370, GH #327).
//!
//! SCAFFOLD: true. RED scaffold created by the nested-virtualization DISTILL
//! wave. Every signature below is pinned by the feature-delta interface
//! contract ("Node configuration file"); the bodies are inert until DELIVER
//! implements them, so an acceptance test asserting the file's effect fails
//! for the right reason (the value did not take effect).

use std::path::{Path, PathBuf};

use overdrive_core::guest_transport::NodeVsockPortConfig;

use crate::ServerConfig;
use crate::error::ControlPlaneError;

/// Why the node configuration file refused boot. A read failure has
/// `section = None`.
#[derive(Debug, Clone, thiserror::Error)]
#[error("node configuration {}: {cause}", path.display())]
pub struct NodeConfigError {
    /// The file the operator named.
    pub path: PathBuf,
    /// The refused section (`node`, `dataplane`, `vsock`), if any.
    pub section: Option<String>,
    /// The refused key, if one is named.
    pub key: Option<String>,
    /// The underlying cause.
    pub cause: String,
}

/// Read the node configuration file named by `path` and apply `[node]`,
/// `[dataplane]` and `[vsock]` over `base`. `None` returns `base` unchanged.
///
/// # Errors
///
/// Never, until DELIVER implements the loader.
#[allow(clippy::unused_async, reason = "RED scaffold: the pinned signature is async")]
#[allow(clippy::unnecessary_wraps, reason = "RED scaffold: the pinned signature is fallible")]
pub async fn load_node_config(
    _path: Option<&Path>,
    base: ServerConfig,
) -> Result<ServerConfig, NodeConfigError> {
    Ok(base)
}

/// Parse the `[vsock]` section into the node's listener ports.
///
/// # Errors
///
/// Never, until DELIVER implements the parse.
#[allow(clippy::unnecessary_wraps, reason = "RED scaffold: the pinned signature is fallible")]
pub fn parse_vsock_section(_toml_input: &str) -> Result<NodeVsockPortConfig, ControlPlaneError> {
    Ok(NodeVsockPortConfig::default())
}
