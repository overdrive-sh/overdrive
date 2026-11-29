//! The node configuration file loader (ADR-0370, GH #327).
//!
//! The signature is pinned by the feature-delta interface contract
//! ("Node configuration file").

use std::path::{Path, PathBuf};

use overdrive_core::guest_transport::{
    NodeVsockPortConfig, NodeVsockPortConfigError, VsockListenPort,
};
use overdrive_core::vm::config::VsockPort;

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
/// The file is read once. An absent section leaves the base value in place;
/// `[dataplane]` is parsed only when its table is present, and the optional
/// `[dataplane.vip_allocator]` pool replaces the base range when declared.
/// Other top-level tables are ignored.
///
/// # Errors
///
/// [`NodeConfigError`] naming `path` when the file cannot be read, is not
/// TOML, or a section parser refuses it.
pub async fn load_node_config(
    path: Option<&Path>,
    base: ServerConfig,
) -> Result<ServerConfig, NodeConfigError> {
    let Some(path) = path else {
        return Ok(base);
    };
    let text = tokio::fs::read_to_string(path)
        .await
        .map_err(|e| NodeConfigError::refused(path, e.to_string()))?;
    apply_sections(&text, base).map_err(|refusal| NodeConfigError::from_refusal(path, refusal))
}

impl NodeConfigError {
    fn refused(path: &Path, cause: String) -> Self {
        Self { path: path.to_path_buf(), section: None, key: None, cause }
    }

    fn from_refusal(path: &Path, refusal: SectionRefusal) -> Self {
        Self {
            path: path.to_path_buf(),
            section: refusal.section,
            key: refusal.key,
            cause: refusal.cause,
        }
    }
}

/// What a section parser refused, before it is tied to the file's path.
struct SectionRefusal {
    section: Option<String>,
    key: Option<String>,
    cause: String,
}

impl SectionRefusal {
    fn named(section: &str, key: Option<&str>, cause: String) -> Self {
        Self { section: Some(section.to_owned()), key: key.map(str::to_owned), cause }
    }

    fn unnamed(cause: String) -> Self {
        Self { section: None, key: None, cause }
    }

    fn from_node(error: overdrive_worker::NodeSectionError) -> Self {
        match error {
            overdrive_worker::NodeSectionError::Malformed { cause } => {
                Self::named("node", None, cause)
            }
            overdrive_worker::NodeSectionError::InvalidValue { key, cause } => {
                Self::named("node", Some(key), cause)
            }
        }
    }

    /// A `ControlPlaneError::Validation` from a `[dataplane]` or `[vsock]`
    /// parser: the section is the first segment of its `field`, the key the
    /// rest. Any other variant keeps the given section and its own text.
    fn from_validation(section: &str, error: ControlPlaneError) -> Self {
        match error {
            ControlPlaneError::Validation { message, field } => {
                let key = field
                    .as_deref()
                    .and_then(|field| field.strip_prefix(section))
                    .and_then(|rest| rest.strip_prefix('.'));
                Self::named(section, key, message)
            }
            other => Self::named(section, None, other.to_string()),
        }
    }
}

fn apply_sections(text: &str, mut config: ServerConfig) -> Result<ServerConfig, SectionRefusal> {
    let table: toml::Table =
        toml::from_str(text).map_err(|e| SectionRefusal::unnamed(e.to_string()))?;
    config.node = overdrive_worker::parse_node_section(text).map_err(SectionRefusal::from_node)?;
    if table.contains_key("dataplane") {
        config.dataplane = Some(
            crate::dataplane_config::parse_dataplane_section(text)
                .map_err(|e| SectionRefusal::from_validation("dataplane", e))?,
        );
        if let Some(range) = crate::vip_allocator_config::parse_vip_allocator_section(text)
            .map_err(|e| SectionRefusal::named("dataplane", Some("vip_allocator"), e.to_string()))?
        {
            config.vip_range = range;
        }
    }
    config.vsock_ports =
        parse_vsock_section(text).map_err(|e| SectionRefusal::from_validation("vsock", e))?;
    Ok(config)
}

/// The `[vsock]` table: each key is one listener's port; an absent key keeps
/// that listener's ADR-0218 default. `0` asks the kernel to assign the port.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawVsockSection {
    #[serde(rename = "beacon_port")]
    beacon: Option<u32>,
    #[serde(rename = "flow_stream_port")]
    flow_stream: Option<u32>,
    #[serde(rename = "flow_control_port")]
    flow_control: Option<u32>,
}

/// The whole file, read only for `[vsock]`; sibling sections belong to their
/// own parsers.
#[derive(Debug, Default, serde::Deserialize)]
struct RawNodeFile {
    #[serde(default)]
    vsock: RawVsockSection,
}

fn listen_port(configured: Option<u32>, default: VsockListenPort) -> VsockListenPort {
    match configured {
        None => default,
        Some(0) => VsockListenPort::KernelAssigned,
        Some(port) => VsockListenPort::Fixed(VsockPort::new(port)),
    }
}

fn vsock_validation(field: &str, message: String) -> ControlPlaneError {
    ControlPlaneError::Validation { message, field: Some(field.to_owned()) }
}

fn refused_field(error: &NodeVsockPortConfigError) -> String {
    match error {
        NodeVsockPortConfigError::Reserved { listener, .. }
        | NodeVsockPortConfigError::PortAny { listener } => {
            format!("vsock.{listener}_port")
        }
        NodeVsockPortConfigError::Collision { second, .. } => format!("vsock.{second}_port"),
        NodeVsockPortConfigError::Mixed => "vsock".to_owned(),
    }
}

/// Parse the `[vsock]` section into the node's listener ports.
///
/// An absent section, or an absent key, keeps the ADR-0218 default
/// (1234 / 1240 / 1243); `0` asks the kernel to assign the port.
///
/// # Errors
///
/// [`ControlPlaneError::Validation`] naming the `[vsock]` key at fault (the
/// section for a mixed set) when the text is not TOML, a key is unknown or of
/// the wrong type, or the ports are refused by [`NodeVsockPortConfig::new`].
pub fn parse_vsock_section(toml_input: &str) -> Result<NodeVsockPortConfig, ControlPlaneError> {
    let file: RawNodeFile =
        toml::from_str(toml_input).map_err(|e| vsock_validation("vsock", e.to_string()))?;
    let default = NodeVsockPortConfig::default();
    let raw = file.vsock;
    NodeVsockPortConfig::new(
        listen_port(raw.beacon, default.beacon()),
        listen_port(raw.flow_stream, default.flow_stream()),
        listen_port(raw.flow_control, default.flow_control()),
    )
    .map_err(|e| vsock_validation(&refused_field(&e), e.to_string()))
}
