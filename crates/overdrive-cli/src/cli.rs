//! clap-derive argv surface for the `overdrive` binary.
//!
//! Kept in the library crate so integration tests can exercise argv
//! parsing via `Cli::try_parse_from([...])` without a subprocess —
//! see `crates/overdrive-cli/CLAUDE.md` (Exception: argv parsing for
//! the binary wrapper itself).
//!
//! Per ADR-0010 §R4 there is NO `--insecure` flag — an operator
//! invoking `overdrive --insecure ...` must be rejected as an unknown
//! argument. Clap's default behaviour does this; the test in
//! `tests/acceptance/insecure_rejected.rs` pins that behaviour
//! against future refactors.
//!
//! Per `fix-remove-phase-1-cluster-init` (#81), there is NO
//! `cluster init` subcommand in Phase 1 — it was a Phase 5 verb
//! shipped early that conflicted with `serve`'s own cert-mint path
//! (RCA: `docs/analysis/root-cause-analysis-cluster-init-cert-overwritten-by-serve.md`).
//! ADR-0010 §R5 (no cert persistence in the server process) makes
//! Phase 1 structurally incapable of honouring an init-produced cert.
//! The regression test in `tests/integration/cluster_init_removed.rs`
//! pins the deletion against future re-introduction before Phase 5.

use clap::{Parser, Subcommand};

/// Overdrive — a next-generation workload orchestration platform.
///
/// The operator config at `~/.overdrive/config` is the sole source of
/// the control-plane endpoint. `serve` writes the endpoint when it
/// binds its TLS listener; subsequent commands read it. There is NO
/// `--endpoint` flag and NO `OVERDRIVE_ENDPOINT` env var — an override
/// surface defeats the purpose of the config.
#[derive(Debug, Parser)]
#[command(author, version, about, long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Deploy a workload from a TOML spec file.
    Deploy {
        /// Path to a TOML spec file.
        spec: std::path::PathBuf,
        /// Wait only for the `IntentStore` commit; do not stream
        /// lifecycle events.
        ///
        /// When set, the CLI sends `Accept: application/json` and
        /// consumes the JSON ack only — the same wire shape Phase 1
        /// has shipped since slice 01. Exit code 0 on
        /// `Inserted`/`Unchanged`; exit code 2 on transport or
        /// server-validation error per ADR-0015. The NDJSON
        /// streaming consumer is bypassed regardless of stdout
        /// being a TTY.
        ///
        /// Reference class: `docker run -d`, `nomad job run --detach`.
        /// The companion auto-detect (`std::io::IsTerminal`) lands
        /// in slice 03 step 03-02; this is the explicit operator
        /// escape valve.
        #[arg(long)]
        detach: bool,
    },

    /// Open a TCP tunnel to a port of a VM Service instance; stdin and
    /// stdout carry the tunnelled bytes.
    ///
    /// The instance is the Running one on this node with the most recent
    /// update; ties go to the greatest allocation ID. `--alloc` pins one.
    Tunnel {
        /// The VM Service to tunnel into.
        workload: overdrive_core::id::WorkloadId,
        /// A declared TCP listen port of the Service.
        port: overdrive_core::net::ListenPort,
        /// Pin one instance by allocation ID.
        #[arg(long)]
        alloc: Option<overdrive_core::id::AllocationId>,
    },

    /// Job lifecycle — list, stop.
    #[command(subcommand)]
    Job(JobCommand),

    /// Workload lifecycle — restart, describe.
    #[command(subcommand)]
    Workload(WorkloadCommand),

    /// Public Route lifecycle — withdraw.
    #[command(subcommand)]
    Route(RouteCommand),

    /// Node inspection.
    #[command(subcommand)]
    Node(NodeCommand),

    /// Cluster bootstrap and membership.
    #[command(subcommand)]
    Cluster(ClusterCommand),

    /// Start the Phase 1 control-plane server on a TLS-bound listener.
    Serve {
        /// Socket address to bind (default `127.0.0.1:7001` per
        /// ADR-0008). Pass `127.0.0.1:0` to request an ephemeral port.
        #[arg(long, default_value = "127.0.0.1:7001")]
        bind: String,
        /// Data directory — parent of the redb file, per-primitive
        /// libSQL files, and the trust-triple config. Default:
        /// `dirs::data_dir()/overdrive` per ADR-0013 §5.
        #[arg(long)]
        data_dir: Option<std::path::PathBuf>,
        /// Public-ingress gateway: the host IPv4 address the fixed TCP/443
        /// listener binds. All four `--gateway-*` arguments are absent or all
        /// present.
        #[arg(long = "gateway-address", value_name = "IPV4")]
        gateway_address: Option<std::net::Ipv4Addr>,
        /// Public-ingress gateway: the certified-key identity the manual
        /// source installs.
        #[arg(long = "gateway-certified-key-id", value_name = "ID")]
        gateway_certified_key_id: Option<overdrive_core::id::PublicCertifiedKeyId>,
        /// Public-ingress gateway: the host-local leaf-first PEM certificate
        /// chain file.
        #[arg(long = "gateway-certificate-chain", value_name = "PATH")]
        gateway_certificate_chain: Option<std::path::PathBuf>,
        /// Public-ingress gateway: the host-local file holding exactly one
        /// PKCS#8 private key.
        #[arg(long = "gateway-private-key", value_name = "PATH")]
        gateway_private_key: Option<std::path::PathBuf>,
        /// The node configuration file (`[node]`, `[dataplane]`, `[vsock]`).
        /// No default path: without the flag `serve` reads no file.
        #[arg(long = "node-config", value_name = "PATH")]
        node_config: Option<std::path::PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum JobCommand {
    List,
    Stop { id: String },
}

#[derive(Debug, Subcommand)]
pub enum WorkloadCommand {
    /// Delete a declared workload: end its allocations and release what it
    /// held. Waits and streams progress until the workload is deleted;
    /// `--detach` returns once the delete is accepted. Routes naming the
    /// workload stay declared.
    Delete {
        id: String,
        /// Also erase the volume the workload used.
        #[arg(long)]
        volumes: bool,
        /// Return once the delete is accepted instead of waiting for it.
        #[arg(long)]
        detach: bool,
    },
    /// Replace a declared workload's backend instance with a fresh one.
    Restart { id: String },
    /// Read canonical `spec_digest` for a workload and the number of live
    /// allocations for it. Named after ADR-0014's `GET /v1/workloads/{id}`
    /// + `GET /v1/allocs` composition — the CLI surface is a single
    ///   command even though it spans two handlers.
    Describe { id: String },
}

// SCAFFOLD: true — the clap shape is pinned by the accepted design (DDD-5);
// the dispatch and handler behind it are RED scaffolds.
#[derive(Debug, Subcommand)]
pub enum RouteCommand {
    /// Withdraw the public Route with this id.
    Withdraw { id: String },
}

#[derive(Debug, Subcommand)]
pub enum NodeCommand {
    List,
}

#[derive(Debug, Subcommand)]
pub enum ClusterCommand {
    Upgrade {
        #[arg(long, value_parser = ["single", "ha"])]
        mode: String,
        #[arg(long, value_delimiter = ',')]
        peers: Vec<String>,
    },
    Status,
}
