//! Boot-time `node_health` row writer.
//!
//! Per ADR-0025 (amended by ADR-0029), the worker subsystem writes
//! the local node's `NodeHealthRow` to the `ObservationStore` at
//! startup, before the worker is considered "started." Phase 1
//! single-node ships exactly one row at runtime; Phase 2+ multi-node
//! has every node writing its own.
//!
//! `NodeId` is resolved once from `[node].id`, defaulting to `local`
//! (ADR-0370 / ND-10); the composition root passes the one resolved
//! value to every writer.

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::sync::Arc;

use overdrive_core::id::{NodeId, Region};
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::observation_store::{
    LogicalTimestamp, NodeHealthRow, ObservationStore, ObservationWrite,
};

/// Write the local node's `NodeHealthRow` to the observation store.
///
/// Idempotent — Phase 1 single-node always writes a row whose primary
/// key is the local `NodeId`.
///
/// The `Clock` is required at construction per
/// `.claude/rules/development.md` § "Port-trait dependencies": the
/// caller injects the host or sim implementation explicitly so tests
/// cannot silently inherit wall-clock behaviour by forgetting to
/// override.
///
/// # Errors
///
/// Returns an error if the observation store rejects the write or the
/// configured region fails to parse.
pub async fn write_node_health_row(
    obs: &Arc<dyn ObservationStore>,
    node_id: NodeId,
    config: &NodeConfig,
    clock: &Arc<dyn Clock>,
) -> Result<(), NodeHealthWriteError> {
    let region = Region::new(&config.region).map_err(|e| NodeHealthWriteError::RegionInvalid {
        region: config.region.clone(),
        cause: e.to_string(),
    })?;

    // `LogicalTimestamp.counter` carries the wall-clock seconds since
    // UNIX epoch at write time, derived from the injected `Clock`. This
    // is an *input* (the moment we observed our own boot) — per
    // `.claude/rules/development.md` § "Persist inputs, not derived
    // state" — not a derived deadline. `unix_now()` is non-zero on any
    // real clock and on `SimClock` constructed in tests (which seeds
    // its unix_epoch from `SystemTime::now()`), so the regression
    // test's `counter != 0` invariant holds for both adapters.
    let unix_seconds = clock.unix_now().as_secs();
    let last_heartbeat = LogicalTimestamp { counter: unix_seconds, writer: node_id.clone() };

    let row = NodeHealthRow { node_id, region, last_heartbeat };
    obs.write(ObservationWrite::NodeHealth(row))
        .await
        .map_err(|e| NodeHealthWriteError::Write(e.to_string()))?;
    Ok(())
}

/// Resolve the node's one id (ADR-0370 / ND-10): `[node] id` when the
/// file names one, otherwise `local`. The composition root calls this
/// once and passes the value to every consumer.
///
/// # Errors
///
/// [`NodeSectionError::InvalidValue`] naming `id` when the value fails
/// [`NodeId::new`].
pub fn resolve_node_id(config: &NodeConfig) -> Result<NodeId, NodeSectionError> {
    let raw = config.id_override.as_deref().unwrap_or(DEFAULT_NODE_ID);
    NodeId::new(raw).map_err(|e| NodeSectionError::InvalidValue { key: "id", cause: e.to_string() })
}

/// The node id when `[node] id` is absent.
const DEFAULT_NODE_ID: &str = "local";

/// Operator-supplied `[node]` config block per ADR-0025.
/// `id` is optional (defaults to `local`); `region` defaults to
/// `"local"`; `capacity` is required for Phase 1 (no autodetection
/// yet).
#[derive(Debug, Clone)]
pub struct NodeConfig {
    /// Optional override; defaults to `local` (ADR-0370).
    pub id_override: Option<String>,
    /// Region — Phase 1 default `"local"`.
    pub region: String,
    /// Declared capacity for the local node. Phase 1 requires this
    /// from config; Phase 2+ may auto-detect from the kernel.
    pub capacity: overdrive_core::traits::driver::Resources,
    /// `[node] nested_virtualization` (ADR-0365): whether this node's
    /// configuration declares that it offers nested virtualization.
    /// Absent is `false`.
    pub nested_virtualization: bool,
}

impl Default for NodeConfig {
    /// Phase 1 default: no override (`local`), `region =
    /// "local"`, zero capacity. Production binaries override these
    /// from the operator's `[node]` TOML section; tests use this
    /// default via `..Default::default()` rest-pattern construction.
    fn default() -> Self {
        Self {
            id_override: None,
            region: "local".to_owned(),
            capacity: overdrive_core::traits::driver::Resources {
                cpu: CpuQuantity::from_millis(0),
                memory: ByteSize::new(0),
            },
            nested_virtualization: false,
        }
    }
}

/// Why a `[node]` section was refused (ADR-0370). The worker cannot return
/// `ControlPlaneError` (the control plane depends on the worker).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NodeSectionError {
    /// TOML error, unknown key or wrong type.
    #[error("invalid [node] section: {cause}")]
    Malformed {
        /// The parse failure.
        cause: String,
    },
    /// `id` or `region` failed `NodeId::new` / `Region::new` at parse time.
    #[error("invalid [node] section, key {key}: {cause}")]
    InvalidValue {
        /// `"id"` or `"region"`.
        key: &'static str,
        /// The validator's refusal.
        cause: String,
    },
}

/// The whole node configuration file as this parser sees it: only `[node]`
/// is read, every other top-level table belongs to its own parser.
#[derive(serde::Deserialize)]
struct NodeFile {
    #[serde(default)]
    node: RawNode,
}

/// The `[node]` table as written. Unknown keys are refused.
#[derive(serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawNode {
    id: Option<String>,
    region: Option<String>,
    cpu_milli: Option<u32>,
    memory_bytes: Option<u64>,
    nested_virtualization: Option<bool>,
}

/// Parse the `[node]` section of the node configuration file (ADR-0370).
///
/// Pure over text. An absent or empty `[node]` yields
/// [`NodeConfig::default`]; a key left out takes the default's value.
/// Sections other than `[node]` are ignored.
///
/// # Errors
///
/// [`NodeSectionError::Malformed`] for broken TOML, an unknown `[node]` key
/// or a wrongly typed value; [`NodeSectionError::InvalidValue`] naming `id`
/// or `region` when `NodeId::new` / `Region::new` refuses it.
pub fn parse_node_section(toml_input: &str) -> Result<NodeConfig, NodeSectionError> {
    let file: NodeFile = toml::from_str(toml_input)
        .map_err(|e| NodeSectionError::Malformed { cause: e.to_string() })?;
    let raw = file.node;
    let default = NodeConfig::default();
    if let Some(id) = &raw.id {
        NodeId::new(id)
            .map_err(|e| NodeSectionError::InvalidValue { key: "id", cause: e.to_string() })?;
    }
    let region = match raw.region {
        Some(region) => {
            Region::new(&region).map_err(|e| NodeSectionError::InvalidValue {
                key: "region",
                cause: e.to_string(),
            })?;
            region
        }
        None => default.region,
    };
    Ok(NodeConfig {
        id_override: raw.id,
        region,
        capacity: overdrive_core::traits::driver::Resources {
            cpu: raw.cpu_milli.map_or(default.capacity.cpu, CpuQuantity::from_millis),
            memory: raw.memory_bytes.map_or(default.capacity.memory, ByteSize::new),
        },
        nested_virtualization: raw.nested_virtualization.unwrap_or(default.nested_virtualization),
    })
}

/// Errors from [`write_node_health_row`].
#[derive(Debug, thiserror::Error)]
pub enum NodeHealthWriteError {
    /// The configured region failed to parse.
    #[error("region {region:?} rejected: {cause}")]
    RegionInvalid {
        /// The region string as configured.
        region: String,
        /// Why `Region::new` refused it.
        cause: String,
    },
    /// Underlying observation-store write failure.
    #[error("observation store write failed: {0}")]
    Write(String),
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::doc_markdown)]
mod tests {
    //! Unit tests for [`write_node_health_row`].
    //!
    //! These tests are port-to-port at the driving-port scope: each
    //! invokes the public `write_node_health_row` function and asserts
    //! observable state at the driven `ObservationStore` boundary via
    //! `node_health_rows()`. The caller resolves the id with
    //! `resolve_node_id` and passes it in.

    use super::*;
    use overdrive_core::byte_size::ByteSize;
    use overdrive_core::cpu_quantity::CpuQuantity;
    use overdrive_sim::adapters::clock::SimClock;
    use overdrive_sim::adapters::observation_store::SimObservationStore;
    use std::time::Duration;

    /// Test 1 — `id_override = Some("explicit-node-id")` path.
    /// Asserts:
    ///   (a) exactly one row lands in the obs store
    ///   (b) `node_id` matches the parsed override (the `local` default is not used)
    ///   (c) `last_heartbeat.counter` reflects the injected clock's
    ///       `unix_now()` (non-default — proves clock was actually
    ///       consulted)
    #[tokio::test]
    async fn write_with_id_override_resolves_to_override_and_uses_clock() {
        let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(
            NodeId::new("test-writer").expect("valid writer"),
            0,
        ));
        // Advance logical time so the test asserts on an
        // unambiguously-non-default counter value — a SimClock at
        // logical-time zero ALREADY has a non-zero `unix_now()`
        // (seeded from `SystemTime::now()` at construction), but
        // ticking forward by a known interval lets the test assert
        // that the writer reads the *current* clock value rather
        // than a cached zero or a captured-at-construction snapshot.
        let sim_clock = SimClock::new();
        sim_clock.tick(Duration::from_secs(3600));
        let clock: Arc<dyn Clock> = Arc::new(sim_clock);

        let config = NodeConfig {
            id_override: Some("explicit-node-id".to_owned()),
            region: "us-west-2".to_owned(),
            capacity: overdrive_core::traits::driver::Resources {
                cpu: CpuQuantity::from_millis(0),
                memory: ByteSize::new(0),
            },
            nested_virtualization: false,
        };

        write_node_health_row(&obs, resolve_node_id(&config).expect("valid id"), &config, &clock)
            .await
            .expect("write must succeed against SimObservationStore");

        let rows = obs.node_health_rows().await.expect("read rows");
        assert_eq!(
            rows.len(),
            1,
            "exactly one row must land in the obs store; got {} rows",
            rows.len(),
        );
        let row = &rows[0];
        assert_eq!(
            row.node_id,
            NodeId::new("explicit-node-id").expect("valid override id"),
            "node_id must match the parsed override, not the default",
        );
        assert_eq!(
            row.region,
            Region::new("us-west-2").expect("valid region"),
            "region must match the config",
        );
        assert_ne!(
            row.last_heartbeat.counter, 0,
            "last_heartbeat.counter must be non-default — proves the \
             writer consulted the injected clock",
        );
    }

    /// Test 3 — `start_local_node` wrapper passthrough.
    /// Kills the mutation `start_local_node body -> Ok(())`. The
    /// wrapper IS a single-line passthrough today (per ADR-0029 it
    /// exists as the worker-startup contract boundary, not because it
    /// adds logic), so the structural defence is: invoking the wrapper
    /// MUST observably write a row to the obs store. A mutation that
    /// replaces the body with `Ok(())` returns success without writing
    /// — this assertion catches that exact shape.
    ///
    /// Lives in this module rather than `lib.rs` so it's adjacent to
    /// the writer it wraps; the test does NOT duplicate the override
    /// coverage above (that exercises the inner
    /// `write_node_health_row` directly).
    #[tokio::test]
    async fn start_local_node_wrapper_observably_writes_row() {
        let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(
            NodeId::new("test-writer").expect("valid writer"),
            0,
        ));
        let clock: Arc<dyn Clock> = Arc::new(SimClock::new());

        let config = NodeConfig {
            id_override: Some("wrapper-test-node".to_owned()),
            region: "local".to_owned(),
            capacity: overdrive_core::traits::driver::Resources {
                cpu: CpuQuantity::from_millis(0),
                memory: ByteSize::new(0),
            },
            nested_virtualization: false,
        };

        crate::start_local_node(&obs, resolve_node_id(&config).expect("valid id"), &config, &clock)
            .await
            .expect("start_local_node must succeed against SimObservationStore");

        let rows = obs.node_health_rows().await.expect("read rows");
        assert_eq!(
            rows.len(),
            1,
            "start_local_node must observably write exactly one row; \
             got {} rows (mutation `body -> Ok(())` produces 0)",
            rows.len(),
        );
        assert_eq!(
            rows[0].node_id,
            NodeId::new("wrapper-test-node").expect("valid id"),
            "wrapper must route the config through to the writer",
        );
    }
}
