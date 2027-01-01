//! Shared request/response types for the Phase 1 REST API.
//!
//! Per ADR-0014 (§Shared types), the CLI imports these same types
//! directly — they ARE the wire contract. The `OpenAPI` schema derived
//! via `utoipa` (ADR-0009) is a byproduct of these types, not a
//! parallel definition.
//!
//! The shapes pinned here are:
//! - Step 02-03 AC — exact field sets; renaming breaks the contract.
//! - ADR-0008 — endpoint table (`POST /v1/workloads`, `GET /v1/workloads/{id}`,
//!   `GET /v1/cluster/info`, `GET /v1/allocs`, `GET /v1/nodes`).
//! - ADR-0015 — `ErrorBody` shape `{error, message, field}`.
//!
//! Per ADR-0051 (Accepted 2026-05-15) the wire-side workload spec is
//! [`SubmitSpecInput`] — a `oneOf`-discriminated enum at
//! `overdrive_core::api::submit` carrying `Job` / `Service` /
//! `Schedule` arms. The CLI projects parsed TOML onto a
//! `SubmitSpecInput` variant; the server deserialises the same type
//! out of JSON; both route through the per-kind validating
//! constructors (`Job::from_submit` / `Service::from_submit` /
//! `Schedule::from_submit`) at the wire → intent boundary.

// The `utoipa::OpenApi` derive on `OverdriveApi` below expands to code
// using `.for_each(...)` on the collected schemas. The lint fires on
// the macro expansion rather than any source we wrote, and outer
// `#[allow]` attributes do not propagate into the derive. Scope the
// allow to this module, which contains exactly one `utoipa` derive.
#![allow(clippy::needless_for_each)]

use overdrive_core::TransitionReason;
pub use overdrive_core::aggregate::lineage::TeardownStage;
use overdrive_core::aggregate::{DriverInput, JobSpecInput, ResourcesInput};
use overdrive_core::api::describe::{DescribeSpecOutput, ScheduleSpecOutput, ServiceSpecOutput};
use overdrive_core::api::submit::{
    ListenerInput, ScheduleSpecInput, ServiceSpecInput, SubmitSpecInput,
};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::ca::issue_failure::{SvidIssueFailure, SvidIssueFailureCause};
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::id::{CertSerial, SpiffeId};
use overdrive_core::traits::driver::DriverType;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::transition_reason::StoppedBy;
use overdrive_core::wall_clock::UnixInstant;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Body of `POST /v1/workloads`. Carries the operator-submitted workload
/// spec verbatim per ADR-0051 (Accepted 2026-05-15); the server
/// dispatches on the [`SubmitSpecInput`] variant and routes each
/// arm through the per-kind validating constructor
/// (`Job::from_submit` / `Service::from_submit` /
/// `Schedule::from_submit`) to derive the intent key / digest.
///
/// Per ADR-0051 § 6 the wire-side `kind` tag inside `SubmitSpecInput`
/// is the SOLE workload-kind discriminator carrier — the previous
/// optional top-level `workload_kind: Option<String>` field was
/// deleted in step 02-03b. Legacy clients that sent
/// `workload_kind = "job"` migrate to `spec = { kind: "job", ... }`;
/// `kind` is required (not optional) and the JSON shape is
/// `oneOf`-discriminated.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SubmitWorkloadRequest {
    pub spec: SubmitSpecInput,
}

/// Response for `POST /v1/workloads`. Carries `workload_id`, the canonical
/// `spec_digest`, and the idempotency `outcome` per ADR-0008 and
/// ADR-0020.
///
/// Idempotency contract (ADR-0015 §4 amended by ADR-0020):
///
/// * Fresh insert → `outcome = IdempotencyOutcome::Inserted`, HTTP 200.
/// * Byte-identical resubmission of the same spec at the same key →
///   `outcome = IdempotencyOutcome::Unchanged`, HTTP 200. No write
///   occurred; `spec_digest` is stable across N retries.
/// * Different spec at the same key → HTTP 409 Conflict, no `outcome`
///   field on the wire (conflict is an HTTP-status concern, never an
///   enum value — see ADR-0015 §4 amendment via ADR-0020).
///
/// `workload_id` is rendered as a `String` at the wire boundary; the server
/// converts back to `overdrive_core::id::WorkloadId` in handlers.
/// `spec_digest` is the lowercase-hex SHA-256 of the canonical
/// rkyv-archived `Job` bytes (ADR-0002, development.md §Hashing); 64
/// characters.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SubmitWorkloadResponse {
    pub workload_id: String,
    pub spec_digest: String,
    pub outcome: IdempotencyOutcome,
    /// Service-issued VIP — populated for `WorkloadKind::Service`
    /// submissions per ADR-0049 (amended 2026-05-15). `None` for
    /// `Job` / `Schedule` submissions (those kinds carry no service-
    /// level VIP). Rendered as the canonical dotted-decimal IPv4
    /// form (e.g. `"10.96.0.2"`).
    ///
    /// Per the Q1.A resolution 2026-05-15: this is a top-level
    /// `Option<String>` rather than a per-kind discriminated oneOf
    /// response shape. The symmetric oneOf shape is deferred (would
    /// pull in Job / Schedule response migration not in this
    /// feature's scope).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vip: Option<String>,
}

/// Response for `POST /v1/workloads/{id}/stop`. Per ADR-0027 the body shape
/// is `{ workload_id, outcome }` where `outcome ∈ { "stopped",
/// "already_stopped" }`. 404 on unknown job (separate path).
///
/// `outcome` is wire-stringly-typed (lowercase JSON via
/// `#[serde(rename_all = "snake_case")]`) so future verbs (start,
/// restart, cancel) can extend the enum additively.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct StopWorkloadResponse {
    pub workload_id: String,
    pub outcome: StopOutcome,
}

/// Outcome of `POST /v1/workloads/{id}/stop` per ADR-0027.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum StopOutcome {
    /// First successful stop — the stop intent was newly recorded.
    Stopped,
    /// A stop intent was already on file for this job — no-op.
    AlreadyStopped,
}

/// Response for `POST /v1/workloads/{id}/restart`. Per ADR-0073 item 2 the
/// body shape is `{ workload_id, outcome }` where `outcome ∈
/// { "restarted", "resumed" }`. 404 on unknown workload (separate path).
///
/// `outcome` is a cosmetic, best-effort label classified from the
/// `/stop` presence at the handler's single check-exists read — the
/// *placement* decision is the reconciler's generation gate, never the
/// label (ADR-0073 item 1 race semantics).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RestartWorkloadResponse {
    pub workload_id: String,
    pub outcome: RestartOutcome,
}

/// Query of `DELETE /v1/workloads/{id}`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct DeleteWorkloadQuery {
    /// Whether the delete also erases the workload's volume. Absent reads as
    /// `false`.
    #[serde(default)]
    pub volumes: bool,
}

/// Response for `DELETE /v1/workloads/{id}`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DeleteWorkloadResponse {
    pub workload_id: String,
    pub outcome: DeleteOutcome,
    /// The `volumes` value the first accepted request recorded.
    pub volumes: bool,
}

/// Outcome of `DELETE /v1/workloads/{id}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeleteOutcome {
    /// This request moved the head to `Deleting`.
    Accepted,
    /// The head was already `Deleting`; nothing was written.
    AlreadyDeleting,
    /// The head was already `Deleted`; nothing was written.
    AlreadyDeleted,
}

/// One NDJSON line of `DELETE /v1/workloads/{id}` answered with
/// `Accept: application/x-ndjson`.
///
/// `accepted` is first, `progress` follows whenever `remaining` differs from
/// the previous line, and `deleted` is terminal. Disconnecting never cancels
/// the delete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum DeleteEvent {
    /// The request was accepted (or the delete was already under way or done).
    Accepted {
        workload_id: String,
        /// The `volumes` value the first accepted request recorded.
        volumes: bool,
    },
    /// The stages of the teardown that are still to finish.
    Progress { remaining: Vec<TeardownStage> },
    /// The teardown completed. Terminal.
    Deleted { workload_id: String },
}

/// Query of `GET /v1/workloads/{id}/tunnel` (operator-tcp-tunnel C2).
///
/// `port` is the raw wire value; the handler parses it through `ListenPort`
/// so a zero port answers a typed validation refusal. `alloc` pins one
/// instance by its `AllocationId`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TunnelQuery {
    pub port: u16,
    pub alloc: Option<String>,
}

/// Outcome of `POST /v1/workloads/{id}/restart` per ADR-0073 item 2.
///
/// The two-variant decision is PINNED. The variant is the rollout-restart
/// breadth observed at the handler's check-exists read; both correspond to
/// "the workload was (or is being) cycled toward the latest desired
/// generation" — the level-triggered coalescing contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RestartOutcome {
    /// The workload had no live stop intent at the check-exists read; its
    /// instance was ended and a fresh one will be placed (generation
    /// bumped + any stop sentinel cleared).
    Restarted,
    /// The workload was operator-stopped (a `/stop` sentinel was present at
    /// the check-exists read) and the restart resumes it (generation
    /// bumped + sentinel cleared).
    Resumed,
}

/// Outcome of an idempotent `POST /v1/workloads` submission.
///
/// Distinguishes "your spec landed fresh" from "your spec was already
/// there." Conflict (different spec at same key) is an HTTP-status
/// concern (409), never an enumeration value here — see ADR-0015 §4
/// amendment via ADR-0020.
///
/// Wire shape: `"inserted"` | `"unchanged"` (lowercase JSON via
/// `#[serde(rename_all = "lowercase")]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum IdempotencyOutcome {
    /// The handler took the insert branch — `IntentStore::put_if_absent`
    /// returned `PutOutcome::Inserted`.
    Inserted,
    /// The handler took the idempotency branch —
    /// `IntentStore::put_if_absent` returned
    /// `PutOutcome::KeyExists { existing }` and the candidate bytes
    /// were byte-equal to `existing`. No write occurred.
    Unchanged,
}

/// Response for `GET /v1/workloads/{id}`. Carries the re-hydrated spec and
/// the canonical spec digest per ADR-0014 and US-03 AC (amended by
/// ADR-0020).
///
/// `spec` is typed (`DescribeSpecOutput`), never `serde_json::Value` —
/// the CLI parses this response into a concrete type rather than a value
/// bag. Per ADR-0064 it is a kind-discriminated `oneOf` (the describe-side
/// inverse of the submit-side `SubmitSpecInput` per ADR-0051): `Job` carries
/// the verbatim `JobSpecInput` projection, `Service` carries
/// `ServiceSpecOutput` (with the platform-issued VIP the submit shape
/// structurally forbids), and `Schedule` carries `ScheduleSpecOutput`.
/// `spec_digest` equals the lowercase-hex SHA-256 of the rkyv-archived
/// bytes pulled out of the `IntentStore` — i.e. the same value the original
/// `POST /v1/workloads` returned for this `workload_id`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WorkloadDescription {
    pub spec: DescribeSpecOutput,
    pub spec_digest: String,
}

/// Response for `GET /v1/cluster/info`.
///
/// Carries mode, region, the reconciler registry, and the broker
/// counters per ADR-0013 and US-04 AC (amended by ADR-0020 — the
/// `commit_index` field is dropped, no replacement).
///
/// Activity-rate observability is provided by `broker.dispatched`
/// (heartbeat reconciler ticks) plus the `reconcilers` list (the
/// "did the runtime register?" wiring witness). A dedicated metrics
/// endpoint covers cluster-level commit-rate signals starting in
/// Phase 5; the dropped in-memory counter was not a substitute for
/// it. See ADR-0020 §Considered alternatives §D for the full
/// rationale.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ClusterStatus {
    pub mode: String,
    pub region: String,
    pub reconcilers: Vec<String>,
    pub broker: BrokerCountersBody,
}

/// Broker counters rendered inside `ClusterStatus`. Tracks the
/// evaluation-broker ingress / cancel / dispatch shape from ADR-0013.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, ToSchema)]
pub struct BrokerCountersBody {
    pub queued: u64,
    pub cancelled: u64,
    pub dispatched: u64,
}

/// Operator-legible summary of the CURRENT workload SVID for a running
/// allocation (built-in-ca #215 consumer-side, ADR-0067 #215-boundary).
/// Carries audit-row FACTS only — NO certificate PEM/DER bytes and NO
/// private key. This is EDD O05 (audit metadata), NOT an E03 chain proof.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
pub struct IssuedCertSummary {
    /// Serial of the issued leaf certificate.
    #[schema(value_type = String)]
    pub serial: CertSerial,
    /// SPIFFE identity the certificate was bound to.
    #[schema(value_type = String)]
    pub spiffe_id: SpiffeId,
    /// Serial of the issuing CA certificate (chain lineage).
    #[schema(value_type = String)]
    pub issuer_serial: CertSerial,
    /// End of the certificate validity window.
    #[schema(value_type = String)]
    pub not_after: UnixInstant,
}

/// Response for `GET /v1/allocs`.
///
/// Per ADR-0033 §1 amended 2026-04-30 / Slice 01 step 01-03 — the
/// envelope carries top-level identity (`workload_id`, `spec_digest`),
/// replica counts (`replicas_desired` / `replicas_running`) projected
/// from the `IntentStore` + observation rows, and a `restart_budget`
/// block hydrated from the `WorkloadLifecycle` reconciler view cache.
///
/// On the empty / 200 path with no rows the envelope still carries
/// `replicas_desired` (from the spec) so the CLI can render an
/// honest empty state — see step 01-03 task description and
/// `wave-decisions.md` [D2].
#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema)]
pub struct AllocStatusResponse {
    /// Canonical job id this snapshot describes. `None` is reserved
    /// for forward-compat (Phase 2 may add cluster-wide reads); Phase 1
    /// always populates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workload_id: Option<String>,
    /// SHA-256 (hex, 64 chars) of the canonical rkyv-archived `Job`
    /// bytes — see `WorkloadDescription::spec_digest`. Pinned per ADR-0002.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_digest: Option<String>,
    /// Desired replica count from `Job.spec.replicas`.
    #[serde(default)]
    pub replicas_desired: u32,
    /// Number of `rows` whose state is `Running`.
    #[serde(default)]
    pub replicas_running: u32,
    pub rows: Vec<AllocStatusRowBody>,
    /// Aggregate restart-budget block for the job — derived from the
    /// `WorkloadLifecycle` reconciler view cache. `max` is hard-coded to
    /// `RESTART_BACKOFF_CEILING` (5) in Phase 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart_budget: Option<RestartBudget>,
    /// Workload-kind discriminator per ADR-0047 §1 / step 02-02 [D4].
    /// The CLI render layer branches on this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<overdrive_core::aggregate::WorkloadKind>,
    /// Service-issued VIP — populated for `WorkloadKind::Service`
    /// reads per ADR-0049 (amended 2026-05-15). `None` for
    /// `Job` / `Schedule` reads. Resolved from the persistent
    /// allocator's content-addressed memo keyed by the workload's
    /// `WorkloadIntent::Service(_).spec_digest()`.
    ///
    /// Per the Q1.A resolution 2026-05-15: per-listener lines do
    /// NOT carry a per-listener VIP — listeners are `(port, protocol)`
    /// only; the Service-level VIP lives at this top-level field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vip: Option<String>,
    /// Operator-declared listeners in declaration order — `(port,
    /// protocol)` only, reusing the typed `overdrive_core::aggregate::
    /// Listener` wire shape. Populated for `WorkloadKind::Service` reads
    /// (projected from the persisted `WorkloadIntent::Service` aggregate's
    /// `listeners`); empty for `Job` / `Schedule` reads (those carry no
    /// listeners). The CLI render layer renders each as `<port>/<protocol>`
    /// so a UDP service's `Proto::Udp` is operator-visible.
    ///
    /// Additive-safe: `skip_serializing_if = "Vec::is_empty"` keeps the
    /// JSON wire backward-compatible for non-Service reads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub listeners: Vec<overdrive_core::aggregate::Listener>,
    /// Current issued-certificate summary per running alloc (built-in-ca
    /// #215 consumer-side, D-OC-7). The row whose SPIFFE identity matches
    /// the running alloc with the maximum monotonic issuance ordinal
    /// (`max_by_key(issuance_ordinal)`), NOT latest-by-`issued_at`: a
    /// fixed/seeded `SimClock` can tie two issuances on equal `issued_at`,
    /// so the strictly-increasing ordinal is the recency-correct selection
    /// key; `issued_at` is retained only as an audit fact. NO cert bytes,
    /// NO key. Additive + skip-if-empty: existing consumers see no change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issued_certificates: Vec<IssuedCertSummary>,
    /// Probe declarations carried by the persisted `WorkloadIntent::
    /// Service` aggregate. A TOML-parsed Service whose startup section
    /// is omitted carries D15's synthesized `GuestListeners` startup
    /// descriptor; raw-API omission, an empty raw-API vector, and an
    /// explicit empty TOML startup array remain opt-outs. Empty for
    /// `Job` / `Schedule` reads because probes are Service-only per
    /// US-07.
    ///
    /// Same convention as [`Self::listeners`]: an INTENT property
    /// projected verbatim from the typed core aggregate (the type
    /// already carries `Serialize`/`Deserialize`/`ToSchema`), rendered
    /// at ANY allocation count so a pre-convergence Service still
    /// surfaces its declared probes as `last=pending`.
    ///
    /// Ordered `(role, idx)` ascending — `startup_probes` then
    /// `readiness_probes` then `liveness_probes`, matching
    /// [`ProbeRole`](overdrive_core::observation::probe_result_row::ProbeRole)'s
    /// derived `Ord` and the deterministic iteration order
    /// `ObservationStore::list_probe_results_for_alloc` guarantees, so
    /// the CLI join is order-stable on both sides.
    ///
    /// Additive-safe: `skip_serializing_if = "Vec::is_empty"` keeps the
    /// JSON wire backward-compatible for non-Service reads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub probes: Vec<overdrive_core::aggregate::probe_descriptor::ProbeDescriptor>,
    /// Latest OBSERVED probe outcome per `(alloc_id, role, probe_idx)`
    /// across every allocation of this workload — the observation-side
    /// half that joins against [`Self::probes`].
    ///
    /// Projected from `ObservationStore::list_probe_results_for_alloc`
    /// per allocation (which returns exactly the LWW winner per
    /// `(role, probe_idx)`), in `Self::rows` order. A declared probe
    /// with NO row here has not yet ticked — row ABSENCE is the
    /// `pending` state per ADR-0054 §5; adapters never write a
    /// `Pending` status.
    ///
    /// Additive + skip-if-empty, same as [`Self::issued_certificates`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub probe_results: Vec<ProbeResultRowJson>,
    /// Present while this workload's start is blocked only by a node capacity
    /// limit (ADR-0336): the guest-network attachment pool is full, so the
    /// workload has no allocation row yet and placement resumes when a slot
    /// frees. Derived at read time from the workload's rows, the reconciler's
    /// View and the pool's occupancy; never persisted. Additive: absent when
    /// the workload is not waiting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity_wait: Option<CapacityWait>,
    /// True when no new allocation will be issued because the workload's
    /// allocation ordinals are exhausted. Derived at read time from the
    /// workload head's floor and its rows; never persisted. Additive: `false`
    /// when absent.
    #[serde(default)]
    pub ordinals_exhausted: bool,
    /// The node-local persistent volume the workload declares (GH #348,
    /// ADR-0310), projected at read time from the workload intent; never
    /// persisted. Additive: absent when the workload declares no volume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<VolumeBody>,
    /// The workload's lifecycle, read from its head. Always populated by the
    /// server; a response without it reads as `declared` (the pinned
    /// describe rendering treats an absent lifecycle as declared).
    #[serde(default)]
    #[schema(required = true)]
    pub lifecycle: WorkloadLifecycleBody,
}

/// A workload's lifecycle as the alloc-status response reports it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum WorkloadLifecycleBody {
    /// The workload is declared and not being deleted.
    #[default]
    Declared,
    /// A delete was accepted and teardown has not finished.
    Deleting {
        #[schema(value_type = String)]
        requested_at: UnixInstant,
        volumes: bool,
        remaining: Vec<TeardownStage>,
    },
    /// The delete finished.
    Deleted {
        #[schema(value_type = String)]
        deleted_at: UnixInstant,
    },
}

/// The declared volume of a workload, with its size in the canonical form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct VolumeBody {
    /// The declared size in its canonical `Display` spelling (for example
    /// `40GiB`).
    pub size: String,
}

/// The capacity limit a workload's start is waiting on (ADR-0336).
///
/// `held` counts retiring leases, which still occupy the cap (ADR-0133);
/// `cap` is `MAX_GUEST_NETWORK_ATTACHMENTS`. There is no start time and no
/// history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CapacityWait {
    /// The exhausted resource.
    pub resource: CapacityResource,
    /// Attachments held on the node.
    pub held: u32,
    /// The node's attachment cap.
    pub cap: u32,
}

/// A node capacity resource a workload can wait on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum CapacityResource {
    /// The node's guest-network attachment pool.
    GuestNetworkAttachments,
}

impl CapacityResource {
    /// The enum-owned kebab-case label (`"guest-network-attachments"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GuestNetworkAttachments => "guest-network-attachments",
        }
    }
}

/// Allocation-status row body — extended per ADR-0033 §1 / Slice 01
/// step 01-03.
///
/// `state` is the typed `AllocStateWire` (promoted from `String` per
/// [C9] greenfield single-cut — no parallel legacy field). `reason`
/// remains the typed `Option<TransitionReason>` from ADR-0032 §3
/// Amendment; the renderer calls `TransitionReason::human_readable()`
/// for display. New cause-class payloads carry their structured data
/// directly on the wire, and the row's `error` field carries the
/// verbatim driver detail string (mirrors `AllocStatusRow.detail`).
///
/// `last_transition` is `Option<TransitionRecord>` — populated when
/// the row's `reason` is set; the renderer reads it to produce the
/// `from → to reason: ... source: ... at: ...` block.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
pub struct AllocStatusRowBody {
    pub alloc_id: String,
    pub workload_id: String,
    pub node_id: String,
    pub state: AllocStateWire,
    /// Structured cause for this row's most recent transition.
    /// Source-of-truth pin: this enum is identical to the streaming
    /// `LifecycleTransition.reason` surface; byte-equality across
    /// surfaces is structural ([C6]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<overdrive_core::TransitionReason>,
    /// Resource envelope this allocation requested.
    pub resources: ResourcesBody,
    /// Canonical address of the workload endpoint, when the allocation owns
    /// one. For a VM allocation this is the guest NIC address from the guest
    /// `/30`, never the transit-veth forwarding address. Optional so older
    /// persisted/wire payloads remain deserializable and host-networked
    /// workloads keep their prior shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub workload_addr: Option<std::net::Ipv4Addr>,
    /// Logical-timestamp string of the row's first observed transition
    /// to a non-Pending state. `None` for never-started Pending rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    /// Phase 2+ — exit code observation. `None` in Phase 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// Last-transition structured record. `None` for never-transitioned
    /// rows (e.g. the very first Pending observation).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_transition: Option<TransitionRecord>,
    /// Verbatim driver / OS detail text — mirrors the underlying row's
    /// `detail: Option<String>`. This is the audit-preserving sidecar
    /// the typed `reason` payload cannot capture (e.g. raw `errno`
    /// strings).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Monotone count of observed restarts for this allocation
    /// (ADR-0078 § D3). `0` for an allocation that has never restarted.
    #[serde(default)]
    pub restart_count: u32,
    /// The most recent terminal observation this allocation survived
    /// (ADR-0078 § D1). `None` when the allocation has never been observed
    /// terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_terminated: Option<LastTerminatedBody>,
    /// Current terminal-condition claim carried by this allocation row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<overdrive_core::transition_reason::TerminalCondition>,
    /// Network cleanup for this allocation has not finished (D-295-R20).
    #[serde(default)]
    pub network_cleanup_pending: bool,
    /// Monotone count of failed SVID issuances for this allocation (first
    /// issue and `rotate-svid` reissue alike); `0` when none was recorded.
    #[serde(default)]
    pub svid_issue_failures: u64,
    /// Latest failed SVID issuance for this allocation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_svid_issue_failure: Option<SvidIssueFailureBody>,
}

/// Verbatim wire projection of the durable `AllocStatusRow.last_terminated`
/// (ADR-0078 § D1). `AllocState` → [`AllocStateWire`] and
/// `LogicalTimestamp` → the `(c=N,w=W)` string are the two conversions the
/// row body already performs elsewhere; every other field is byte-verbatim.
///
/// A separate wire type is REQUIRED, not gratuitous: `LastTerminated`
/// embeds `AllocState` and `LogicalTimestamp`, neither of which derives
/// serde or `ToSchema`. This mirrors the established projection; it does
/// not add a pattern.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
pub struct LastTerminatedBody {
    pub state: AllocStateWire,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<TransitionReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<overdrive_core::transition_reason::TerminalCondition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr_tail: Option<String>,
    /// Wall clock at which the TERMINATED generation reached Running.
    /// `UnixInstant` verbatim — the wire already carries this type directly
    /// (`IssuedCertSummary.not_after`) and the renderer already renders it
    /// via `Display`, so no new convention.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = String)]
    pub started_at: Option<UnixInstant>,
    /// `(c=<counter>,w=<writer>)` — the same coordinate shape
    /// `AllocStatusRowBody.started_at` already carries.
    pub terminated_at: String,
}

/// Response for `GET /v1/nodes`. Phase 1 always renders an empty
/// `rows` array per US-03 AC — node ingestion lands in a later phase.
#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema)]
pub struct NodeList {
    pub rows: Vec<NodeRowBody>,
}

/// Node row body. Phase 1 shape mirrors the observation `NodeHealthRow`
/// projected to the wire — minimal fields (`node_id`, `region`). Phase
/// 2+ adds columns additively.
#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema, PartialEq, Eq)]
pub struct NodeRowBody {
    pub node_id: String,
    pub region: String,
}

/// RFC-7807-compatible subset per ADR-0015.
///
/// The three fields — `error`, `message`, `field` — are pinned;
/// renaming breaks the contract surface the CLI and external clients
/// depend on. `field` is `Option<String>` because not every error class
/// maps to a single field (e.g. transport-layer errors).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ErrorBody {
    pub error: String,
    pub message: String,
    pub field: Option<String>,
}

// ---------------------------------------------------------------------------
// Public-ingress gateway wire surface (`POST /v1/routes`,
// `DELETE /v1/routes/{id}`, `GET /v1/gateway/status`).
//
// The `*Body` enums are exhaustive projections of the domain status enums with
// snake-case tagged wire labels; the domain enums are never serialized
// directly, and no body carries a path, key, ciphertext, nonce or salt.
// ---------------------------------------------------------------------------

/// `POST /v1/routes` response: the Route's ID, its generation and whether the
/// apply declared, replaced or left it unchanged.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SubmitRouteResponse {
    pub route_id: String,
    pub route_generation: String,
    pub outcome: overdrive_core::public_ingress::RouteApplyOutcome,
}

/// `DELETE /v1/routes/{id}` response.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WithdrawRouteResponse {
    pub route_id: String,
    pub outcome: overdrive_core::public_ingress::RouteWithdrawOutcome,
}

/// `GET /v1/gateway/status` response: enabled flag, configured bind, listener
/// state and the redacted application and custody projections.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GatewayStatusResponse {
    pub enabled: bool,
    #[schema(value_type = String)]
    pub configured_address: Option<std::net::SocketAddrV4>,
    pub listener_bound: bool,
    pub application: Option<GatewayApplicationStatusBody>,
    pub certified_key: Option<PublicCertifiedKeyStatusBody>,
}

/// The Gateway Application row as the operator sees it.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GatewayApplicationStatusBody {
    pub listener: GatewayListenerStatusBody,
    pub staged: Option<GatewayApplicationGenerationStatusBody>,
    pub current: Option<GatewayApplicationGenerationStatusBody>,
    pub draining: Vec<GatewayApplicationGenerationStatusBody>,
    pub unavailable: Option<GatewayApplicationUnavailableCauseBody>,
    pub gateway_identity: GatewayIdentityStatusBody,
    /// Monotone count of failed gateway SVID issuances; `0` when none.
    pub issue_failures: u64,
    /// Latest failed gateway SVID issuance, depth 1. Never carries CA or audit
    /// error text.
    pub last_issue_failure: Option<SvidIssueFailureBody>,
    pub connect_path: GatewayConnectPathStatusBody,
}

/// Failure class of a rejected SVID issuance on the wire (gateway and workload).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SvidIssueFailureCauseBody {
    Ca,
    Audit,
}

/// The latest failed SVID issuance on the wire: the cause class and the instant
/// the executor observed the failure.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
pub struct SvidIssueFailureBody {
    pub cause: SvidIssueFailureCauseBody,
    #[schema(value_type = String)]
    pub at: UnixInstant,
}

impl From<SvidIssueFailure> for SvidIssueFailureBody {
    fn from(failure: SvidIssueFailure) -> Self {
        let cause = match failure.cause {
            SvidIssueFailureCause::Ca => SvidIssueFailureCauseBody::Ca,
            SvidIssueFailureCause::Audit => SvidIssueFailureCauseBody::Audit,
        };
        Self { cause, at: failure.at }
    }
}

/// The public certified-key custody row as the operator sees it.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PublicCertifiedKeyStatusBody {
    pub id: String,
    pub state: PublicCertifiedKeyStateBody,
    pub last_install_failure: Option<CertifiedKeyFailureBody>,
}

/// One Gateway Application generation.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GatewayApplicationGenerationStatusBody {
    pub application_generation: String,
    pub route_id: String,
    pub route_generation: String,
    pub service_vip: String,
    pub service_port: u16,
    pub service_protocol: String,
}

/// Public listener state.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GatewayListenerStatusBody {
    Unbound,
    Bound { address: String },
}

/// Why no application generation is available.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GatewayApplicationUnavailableCauseBody {
    RouteAbsent,
    RouteUnreadable,
    CertifiedKeyAbsent,
    CertifiedKeyUnusable,
    FrontendUnresolved,
    GatewayIdentityUnusable,
    ConnectPathUnavailable,
    ListenerBindFailed,
    WatchGap,
}

/// Non-secret Gateway Identity state.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GatewayIdentityStatusBody {
    Absent,
    Current {
        epoch: u64,
        spiffe_id: String,
        serial: String,
        #[schema(value_type = String)]
        not_after: UnixInstant,
    },
    Unusable,
}

/// Connect-path trust.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GatewayConnectPathStatusBody {
    Unavailable,
    Ready,
}

/// Public certified-key custody state.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PublicCertifiedKeyStateBody {
    Absent,
    Usable {
        generation: String,
        certificate_fingerprint: String,
        hostname: String,
        #[schema(value_type = String)]
        not_before: UnixInstant,
        #[schema(value_type = String)]
        not_after: UnixInstant,
        provenance: CertifiedKeyProvenanceBody,
    },
    Unusable {
        generation: String,
        cause: CertifiedKeyUsabilityFailureBody,
    },
}

/// Who produced the certified key.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "producer", rename_all = "snake_case")]
pub enum CertifiedKeyProvenanceBody {
    Manual,
    Workflow { correlation: String },
}

/// Why a held certified key is unusable.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CertifiedKeyUsabilityFailureBody {
    NotYetValid,
    Expired,
}

/// The closed categories of a failed certified-key install.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CertifiedKeyFailureBody {
    SourceOpen,
    SourceMetadata,
    SourceOwnership,
    SourcePermissions,
    SourceBounds,
    PemShape,
    CertificateProfile,
    HostnameMismatch,
    KeyMismatch,
    Protection,
    Persistence,
    RustlsConfiguration,
}

impl From<overdrive_core::public_ingress::GatewayApplicationGenerationStatus>
    for GatewayApplicationGenerationStatusBody
{
    fn from(
        generation: overdrive_core::public_ingress::GatewayApplicationGenerationStatus,
    ) -> Self {
        use overdrive_core::dataplane::Proto;

        let key = generation.service_key;
        let service_protocol = match key.protocol() {
            Proto::Tcp => "tcp",
            Proto::Udp => "udp",
        };
        Self {
            application_generation: generation.application_generation.to_string(),
            route_id: generation.route_id.to_string(),
            route_generation: generation.route_generation.to_string(),
            service_vip: key.vip().to_string(),
            service_port: key.port().get(),
            service_protocol: service_protocol.to_owned(),
        }
    }
}

impl From<overdrive_core::public_ingress::GatewayApplicationStatusRowV1>
    for GatewayApplicationStatusBody
{
    fn from(row: overdrive_core::public_ingress::GatewayApplicationStatusRowV1) -> Self {
        use overdrive_core::public_ingress::{
            GatewayApplicationUnavailableCause as Cause, GatewayConnectPathStatus,
            GatewayIdentityStatus, GatewayListenerStatus,
        };

        Self {
            listener: match row.listener {
                GatewayListenerStatus::Unbound => GatewayListenerStatusBody::Unbound,
                GatewayListenerStatus::Bound { address } => {
                    GatewayListenerStatusBody::Bound { address: address.to_string() }
                }
            },
            staged: row.staged.map(GatewayApplicationGenerationStatusBody::from),
            current: row.current.map(GatewayApplicationGenerationStatusBody::from),
            draining: row
                .draining
                .into_iter()
                .map(GatewayApplicationGenerationStatusBody::from)
                .collect(),
            unavailable: row.unavailable.map(|cause| match cause {
                Cause::RouteAbsent => GatewayApplicationUnavailableCauseBody::RouteAbsent,
                Cause::RouteUnreadable => GatewayApplicationUnavailableCauseBody::RouteUnreadable,
                Cause::CertifiedKeyAbsent => {
                    GatewayApplicationUnavailableCauseBody::CertifiedKeyAbsent
                }
                Cause::CertifiedKeyUnusable => {
                    GatewayApplicationUnavailableCauseBody::CertifiedKeyUnusable
                }
                Cause::FrontendUnresolved => {
                    GatewayApplicationUnavailableCauseBody::FrontendUnresolved
                }
                Cause::GatewayIdentityUnusable => {
                    GatewayApplicationUnavailableCauseBody::GatewayIdentityUnusable
                }
                Cause::ConnectPathUnavailable => {
                    GatewayApplicationUnavailableCauseBody::ConnectPathUnavailable
                }
                Cause::ListenerBindFailed => {
                    GatewayApplicationUnavailableCauseBody::ListenerBindFailed
                }
                Cause::WatchGap => GatewayApplicationUnavailableCauseBody::WatchGap,
            }),
            gateway_identity: match row.gateway_identity {
                GatewayIdentityStatus::Absent => GatewayIdentityStatusBody::Absent,
                GatewayIdentityStatus::Unusable => GatewayIdentityStatusBody::Unusable,
                GatewayIdentityStatus::Current { epoch, spiffe_id, serial, not_after } => {
                    GatewayIdentityStatusBody::Current {
                        epoch: epoch.get().get(),
                        spiffe_id: spiffe_id.to_string(),
                        serial: serial.to_string(),
                        not_after,
                    }
                }
            },
            issue_failures: row.issue_failures,
            last_issue_failure: row.last_issue_failure.map(SvidIssueFailureBody::from),
            connect_path: match row.connect_path {
                GatewayConnectPathStatus::Unavailable => GatewayConnectPathStatusBody::Unavailable,
                GatewayConnectPathStatus::Ready => GatewayConnectPathStatusBody::Ready,
            },
        }
    }
}

impl From<overdrive_core::public_ingress::PublicCertifiedKeyStatusRowV1>
    for PublicCertifiedKeyStatusBody
{
    fn from(row: overdrive_core::public_ingress::PublicCertifiedKeyStatusRowV1) -> Self {
        use overdrive_core::public_ingress::{
            CertifiedKeyFailure as Failure, CertifiedKeyProvenance,
            CertifiedKeyUsabilityFailure as Usability, PublicCertifiedKeyStatusState,
        };

        let state = match row.state {
            PublicCertifiedKeyStatusState::Absent => PublicCertifiedKeyStateBody::Absent,
            PublicCertifiedKeyStatusState::Usable {
                generation,
                certificate_fingerprint,
                public_hostname,
                not_before,
                not_after,
                provenance,
            } => PublicCertifiedKeyStateBody::Usable {
                generation: generation.to_string(),
                certificate_fingerprint: certificate_fingerprint.to_string(),
                hostname: public_hostname.to_string(),
                not_before,
                not_after,
                provenance: match provenance {
                    CertifiedKeyProvenance::Manual => CertifiedKeyProvenanceBody::Manual,
                    CertifiedKeyProvenance::Workflow { correlation } => {
                        CertifiedKeyProvenanceBody::Workflow {
                            correlation: correlation.to_string(),
                        }
                    }
                },
            },
            PublicCertifiedKeyStatusState::Unusable { generation, cause } => {
                PublicCertifiedKeyStateBody::Unusable {
                    generation: generation.to_string(),
                    cause: match cause {
                        Usability::NotYetValid => CertifiedKeyUsabilityFailureBody::NotYetValid,
                        Usability::Expired => CertifiedKeyUsabilityFailureBody::Expired,
                    },
                }
            }
        };
        Self {
            id: row.certified_key_id.to_string(),
            state,
            last_install_failure: row.last_install_failure.map(|failure| match failure {
                Failure::SourceOpen => CertifiedKeyFailureBody::SourceOpen,
                Failure::SourceMetadata => CertifiedKeyFailureBody::SourceMetadata,
                Failure::SourceOwnership => CertifiedKeyFailureBody::SourceOwnership,
                Failure::SourcePermissions => CertifiedKeyFailureBody::SourcePermissions,
                Failure::SourceBounds => CertifiedKeyFailureBody::SourceBounds,
                Failure::PemShape => CertifiedKeyFailureBody::PemShape,
                Failure::CertificateProfile => CertifiedKeyFailureBody::CertificateProfile,
                Failure::HostnameMismatch => CertifiedKeyFailureBody::HostnameMismatch,
                Failure::KeyMismatch => CertifiedKeyFailureBody::KeyMismatch,
                Failure::Protection => CertifiedKeyFailureBody::Protection,
                Failure::Persistence => CertifiedKeyFailureBody::Persistence,
                Failure::RustlsConfiguration => CertifiedKeyFailureBody::RustlsConfiguration,
            }),
        }
    }
}

/// Root `OpenAPI` document per ADR-0009.
///
/// Every ADR-0008 handler path is listed in `paths(...)` and every
/// request/response DTO in `components(schemas(...))`. The schema is
/// derived by `utoipa` at compile time; `cargo openapi-gen`
/// writes the YAML rendering of `OverdriveApi::openapi()` to
/// `api/openapi.yaml`; `cargo openapi-check` diffs the live
/// render against the checked-in copy and fails on drift.
///
/// Adding a handler requires adding its path here; adding a DTO
/// requires adding its schema. Drift between code and the `OpenAPI`
/// doc is caught by the CI gate, not in review.
#[derive(utoipa::OpenApi)]
#[openapi(
    info(
        title = "Overdrive Control Plane",
        description = "Phase 1 single-mode control-plane REST API (ADR-0008).",
        version = "0.0.0",
    ),
    paths(
        crate::handlers::submit_workload,
        crate::handlers::describe_workload,
        crate::handlers::stop_workload,
        crate::handlers::restart_workload,
        crate::handlers::delete_workload,
        crate::handlers::tunnel_workload,
        crate::handlers::cluster_status,
        crate::handlers::alloc_status,
        crate::handlers::node_list,
        crate::handlers::submit_route,
        crate::handlers::withdraw_route,
        crate::handlers::gateway_status,
    ),
    components(schemas(
        SubmitWorkloadRequest,
        SubmitWorkloadResponse,
        IdempotencyOutcome,
        StopWorkloadResponse,
        StopOutcome,
        RestartWorkloadResponse,
        RestartOutcome,
        DeleteWorkloadResponse,
        DeleteOutcome,
        DeleteEvent,
        WorkloadDescription,
        // ADR-0064 describe-side wire shape — `DescribeSpecOutput` is the
        // kind-discriminated `oneOf` response now carried by
        // `WorkloadDescription.spec` (the describe-side inverse of
        // `SubmitSpecInput`). Per-variant payload schemas (Service /
        // Schedule) are registered explicitly so they appear in the
        // OpenAPI document's `components.schemas` section regardless of
        // the renderer's nested-resolution behavior. The Job arm reuses
        // `JobSpecInput`, already registered below.
        DescribeSpecOutput,
        ServiceSpecOutput,
        ScheduleSpecOutput,
        ClusterStatus,
        BrokerCountersBody,
        AllocStatusResponse,
        AllocStatusRowBody,
        NodeList,
        NodeRowBody,
        ErrorBody,
        JobSpecInput,
        ResourcesInput,
        DriverInput,
        // ADR-0051 wire-shape — `SubmitSpecInput` is the discriminated
        // `oneOf` body now carried by `SubmitWorkloadRequest.spec`.
        // Per-variant payload schemas (Service / Schedule) plus the
        // listener leaf are registered explicitly so they appear in the
        // OpenAPI document's `components.schemas` section regardless of
        // the renderer's nested-resolution behavior.
        SubmitSpecInput,
        ServiceSpecInput,
        ScheduleSpecInput,
        ListenerInput,
        // Slice 01 step 01-02 — wire types per DWD-03.
        AllocStateWire,
        RestartBudget,
        ResourcesBody,
        TransitionSource,
        TransitionRecord,
        // Cause-class enum re-exported from `overdrive-core` per
        // ADR-0032 §3 Amendment so its `ToSchema` derive registers in
        // the OpenAPI document. The streaming surface (slice 02) and
        // the snapshot surface (slice 01 step 01-03) both reference it.
        TransitionReason,
        // `DriverType` carries the new `ToSchema` derive (DWD-03 cross-
        // cutting derive change); the `TransitionSource::Driver`
        // variant references it inline so the schema must register.
        DriverType,
        // `StoppedBy` is carried by `ServiceSubmitEvent::Stopped.by`
        // and must be registered so the schema reference resolves.
        StoppedBy,
        // workload-kind-discriminator slice 06 — Service `[[listener]]`
        // spec types per ADR-0047 §1. Registered here so the OpenAPI
        // document carries `Listener` and `ServiceVip` schema references
        // for any future wire surface that names them.
        overdrive_core::aggregate::Listener,
        overdrive_core::aggregate::ServiceVip,
        // service-health-check-probes — the two halves of the
        // `AllocStatusResponse` probe surface. `ProbeDescriptor` (with
        // its `ProbeMechanic` / `ProbeIdx` / `ProbeRole` leaves) is the
        // intent side; `ProbeResultRowJson` (with `ProbeStatusJson`) is
        // the observation side. Registered explicitly — same discipline
        // as the `Listener` / `ServiceVip` leaves above — so the schema
        // references resolve in `components.schemas`.
        overdrive_core::aggregate::probe_descriptor::ProbeDescriptor,
        overdrive_core::aggregate::probe_descriptor::ProbeMechanic,
        overdrive_core::observation::probe_result_row::ProbeIdx,
        overdrive_core::observation::probe_result_row::ProbeRole,
        ProbeResultRowJson,
        ProbeStatusJson,
        // public-ingress gateway — the Route wire input, the two Route
        // responses and the redacted gateway status projection.
        overdrive_core::public_ingress::PublicRouteInput,
        overdrive_core::public_ingress::ServiceListenerReferenceInput,
        overdrive_core::public_ingress::RouteApplyOutcome,
        overdrive_core::public_ingress::RouteWithdrawOutcome,
        SubmitRouteResponse,
        WithdrawRouteResponse,
        GatewayStatusResponse,
        GatewayApplicationStatusBody,
        SvidIssueFailureBody,
        SvidIssueFailureCauseBody,
        PublicCertifiedKeyStatusBody,
        GatewayApplicationGenerationStatusBody,
        GatewayListenerStatusBody,
        GatewayApplicationUnavailableCauseBody,
        GatewayIdentityStatusBody,
        GatewayConnectPathStatusBody,
        PublicCertifiedKeyStateBody,
        CertifiedKeyProvenanceBody,
        CertifiedKeyUsabilityFailureBody,
        CertifiedKeyFailureBody,
    )),
    tags(
        (name = "workloads", description = "Workload lifecycle endpoints"),
        (name = "cluster", description = "Cluster status endpoints"),
        (name = "observation", description = "Observation-store read endpoints"),
        (name = "gateway", description = "Public ingress gateway Route and status endpoints"),
    ),
)]
pub struct OverdriveApi;

// ---------------------------------------------------------------------------
// Wire types — Slice 01 GREEN promotions per DWD-03
//
// The four scaffold types from DISTILL — `TerminalReason`, `AllocStateWire`,
// `RestartBudget`, `ResourcesBody` — are promoted to GREEN with full
// `Serialize`/`Deserialize`/`ToSchema`/`Debug`/`Clone`/`PartialEq` derives.
// `TransitionSource` and `TransitionRecord` are the deferred net-new types
// from DWD-03 — they require `ToSchema` on `DriverType` (a cross-cutting
// derive change in `overdrive-core::traits::driver`), which lands in this
// same step.
//
// The streaming-event declarations (which carry the same
// `TransitionSource` chain) are deferred to slice 02 step 02-02 so they can
// land in lockstep with the broadcast-channel wiring in `AppState` and
// the NDJSON streaming handler. Both surfaces share the SAME
// `TransitionReason` enum re-exported from `overdrive-core` —
// byte-equality across surfaces is structural, not discipline.
// ---------------------------------------------------------------------------

/// Wire-shaped projection of the internal `AllocState` enum.
///
/// The internal `AllocState` (in `overdrive-core::traits::observation_store`)
/// derives `rkyv::*` for the observation store. The wire shape needs
/// `Serialize`/`Deserialize`/`ToSchema` and a stable lowercase string repr.
/// Adding all those derives to the internal type would entangle storage
/// and wire concerns, so this mirror enum exists for the wire surface
/// (ADR-0032 §3, reuse-analysis CREATE NEW rationale).
///
/// `Failed` per ADR-0032 §5 — the action shim, when handling
/// `DriverError::StartRejected`, writes `state: Failed` (instead of
/// `Terminated`). The internal `AllocState::Failed` variant landed in
/// step 01-01; this wire type's `Failed` variant projects it.
///
/// Conversion is mechanical via [`From<AllocState>`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum AllocStateWire {
    Pending,
    Running,
    Draining,
    Suspended,
    Terminated,
    /// Per ADR-0032 §5 — distinguishes "operator stopped" from
    /// "driver could not start".
    Failed,
}

impl From<AllocState> for AllocStateWire {
    fn from(state: AllocState) -> Self {
        match state {
            AllocState::Pending => Self::Pending,
            AllocState::Running => Self::Running,
            AllocState::Draining => Self::Draining,
            AllocState::Suspended => Self::Suspended,
            AllocState::Terminated => Self::Terminated,
            AllocState::Failed => Self::Failed,
        }
    }
}

/// Snapshot's restart-budget block per ADR-0033 §1.
///
/// `exhausted` is redundant with `used >= max`; carried explicitly on the
/// wire so a CLI that wants to render the `(backoff exhausted)` annotation
/// does not have to compare two integers each time.
///
/// Phase 1: `max` is hard-coded to 5 (matching the existing
/// `RESTART_BUDGET_MAX` constant in `WorkloadLifecycle::reconcile`); Phase 2+
/// makes it per-job-config (DESIGN [D7]).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
pub struct RestartBudget {
    pub used: u32,
    pub max: u32,
    pub exhausted: bool,
}

/// Snapshot's per-row `resources` block per ADR-0033 §1.
///
/// Mirrors the internal `overdrive_core::traits::driver::Resources` shape
/// for the wire. Conversion is mechanical via [`From<&Resources>`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ResourcesBody {
    /// CPU quantity as its canonical string, e.g. `500m` or `2`.
    #[schema(value_type = String, example = "500m")]
    pub cpu: CpuQuantity,
    /// Memory size as its canonical string, e.g. `128MiB`.
    #[schema(value_type = String, example = "128MiB")]
    pub memory: ByteSize,
}

impl From<&overdrive_core::traits::driver::Resources> for ResourcesBody {
    fn from(r: &overdrive_core::traits::driver::Resources) -> Self {
        Self { cpu: r.cpu, memory: r.memory }
    }
}

/// Source of a lifecycle transition — who/what produced the row write.
///
/// Phase 1 has two variants:
///
/// | Variant | When emitted |
/// |---|---|
/// | `Reconciler` | the `WorkloadLifecycle` reconciler converged a state and emitted an `Action::*` that the action shim materialised into an `AllocStatusRow` write |
/// | `Driver(DriverType)` | the action shim observed a driver `start`/`stop`/`status` result and wrote the row directly (post-spawn settle, immediate failure, etc.) |
///
/// The `Driver(DriverType)` carries the driver kind so a CLI rendering
/// the snapshot can say `from driver=exec` without round-tripping
/// through cluster-info to look up the active drivers. Phase 2+ may add
/// more variants (operator action, gateway redirect, sidecar) — the
/// enum is `#[non_exhaustive]` to make additions additive.
///
/// Wire shape via `#[serde(tag = "kind", content = "data", rename_all =
/// "snake_case")]` — `{"kind": "reconciler"}` for the unit variant,
/// `{"kind": "driver", "data": "exec"}` for the typed variant
/// (`DriverType` itself serialises as a kebab-case string per its own
/// `#[serde(rename_all = "kebab-case")]`).
pub use overdrive_core::traits::observation_store::TransitionSource;

/// Lifecycle-transition record carried inside the snapshot's
/// `last_transition` block per ADR-0033 §1 and on the streaming
/// `LifecycleEvent` broadcast payload per ADR-0032 §3.
///
/// Both surfaces share the SAME `TransitionRecord` shape — the
/// type-identity assertion in
/// `tests/acceptance/transition_reason_type_identity.rs` (S-AS-02)
/// pins this at compile time so byte-equality across surfaces is
/// structural rather than discipline.
///
/// `from` is `None` for the very first transition emitted for an
/// allocation (there is no prior state); subsequent transitions carry
/// the previous wire-state. `to` is always populated.
///
/// `at` is the logical-timestamp string from `LogicalTimestamp::Display`
/// (Phase 1: `(counter, writer)` rendered via the existing observation
/// timestamp shape). The wire keeps it stringly-typed because the CLI
/// renders it verbatim and never round-trips it through arithmetic; a
/// future phase that needs structured wall-clock can split into
/// `at_logical` + `at_wallclock` fields additively.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TransitionRecord {
    /// Wire-state the allocation was in before this transition.
    /// `None` for the first transition emitted for an alloc id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<AllocStateWire>,
    /// Wire-state the allocation moved to.
    pub to: AllocStateWire,
    /// Structured cause for this transition. SAME enum as the streaming
    /// `LifecycleEvent.reason` — pinned by
    /// S-AS-02's compile-time witness.
    pub reason: TransitionReason,
    /// Who/what produced this row write.
    pub source: TransitionSource,
    /// Logical-timestamp string for this transition. Stringly-typed on
    /// the wire — see struct-level docs.
    pub at: String,
}

// ---------------------------------------------------------------------------
// Service-health-check-probes wire types — step 01-03e (ADR-0056 / DDD-11).
// ---------------------------------------------------------------------------
//
// `ProbeWitnessWire` / `ServiceFailureReasonWire` are typed aliases to the
// typed `overdrive-core::transition_reason::{ProbeWitness,
// ServiceFailureReason}`. The aliases are the load-bearing structural
// guarantee: every typed variant has a wire projection by construction —
// adding a new variant to either typed enum/struct without updating the
// wire is a compile-time impossibility (the alias forces exhaustive
// coverage). Property-tested at byte-equality in
// `tests/acceptance/service_submit_event_v2.rs` (S-SHCP-WIRE-03,
// S-SHCP-PURITY-03).
//
// `ProbeResultRowJson` is a wire-only mirror of
// `overdrive-core::observation::probe_result_row::ProbeResultRow` (which
// is rkyv-persisted and therefore carries `rkyv::*` derives the wire
// types must NOT inherit). Operator-facing surfaces (HTTP snapshot,
// streaming probe-observation lane in future slices) project from the
// typed row into this struct via `From<&ProbeResultRow>`.

/// Wire projection of `overdrive-core::ProbeWitness` — typed alias.
///
/// `ProbeWitness` already carries `Serialize + Deserialize + ToSchema`
/// (declared in `overdrive-core::transition_reason`). The wire alias
/// pins the structural invariant per ADR-0056 / DDD-10: every typed
/// variant has a wire projection by construction. Renaming /
/// re-shaping the typed `ProbeWitness` updates the wire shape in
/// lockstep — no manual sync required.
pub type ProbeWitnessWire = overdrive_core::transition_reason::ProbeWitness;

/// Wire projection of `overdrive-core::ServiceFailureReason` — typed
/// alias.
///
/// Same shape as `ProbeWitnessWire`: the typed enum already serialises
/// to the wire shape (`tag = "reason", content = "data", rename_all =
/// "snake_case"`); the alias preserves the lockstep guarantee per
/// ADR-0056 §4 / DDD-10. Adding a new variant to `ServiceFailureReason`
/// without adding the wire projection is a compile-time impossibility.
pub type ServiceFailureReasonWire = overdrive_core::transition_reason::ServiceFailureReason;

/// Wire-only mirror of
/// `overdrive-core::observation::probe_result_row::ProbeResultRow`.
///
/// `ProbeResultRow` is rkyv-persisted (carries `rkyv::Archive` /
/// `rkyv::Serialize` / `rkyv::Deserialize`); this wire struct carries
/// only the JSON-shape derives (`Serialize` / `Deserialize` /
/// `ToSchema`) and projects from the typed row via
/// [`From<&ProbeResultRow>`].
///
/// Per ADR-0048: rkyv-persisted types follow the per-type versioned
/// envelope discipline; wire-only types use serde directly. This
/// separation keeps storage and wire concerns decoupled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ProbeResultRowJson {
    /// Allocation this probe targets.
    pub alloc_id: String,
    /// 0-indexed position within the role array.
    pub probe_idx: u32,
    /// Which role this probe is (`startup` / `readiness` / `liveness`).
    pub role: String,
    /// Latest observed outcome — `pass` or `fail` with last_fail_reason.
    pub status: ProbeStatusJson,
    /// Wall-clock at which the probe attempt completed. UNIX-epoch
    /// milliseconds; sourced from the ProbeRunner's injected clock.
    pub last_observed_at_unix_ms: u64,
}

/// Wire projection of `overdrive-core::observation::probe_result_row::
/// ProbeStatus` — `pass` / `fail { last_fail_reason }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case", tag = "status", content = "data")]
pub enum ProbeStatusJson {
    Pass,
    Fail { last_fail_reason: String },
}

impl From<&overdrive_core::observation::probe_result_row::ProbeResultRow> for ProbeResultRowJson {
    fn from(row: &overdrive_core::observation::probe_result_row::ProbeResultRow) -> Self {
        use overdrive_core::observation::probe_result_row::ProbeStatus;
        let status = match &row.status {
            ProbeStatus::Pass => ProbeStatusJson::Pass,
            ProbeStatus::Fail { last_fail_reason } => {
                ProbeStatusJson::Fail { last_fail_reason: last_fail_reason.clone() }
            }
        };
        // Role projection delegates to `ProbeRole::as_str()` — the enum
        // owns its own string representation per
        // `.claude/rules/development.md` § "Label enums own their string
        // representation". A local `match` here would be a second copy
        // of that mapping and would silently drift from the
        // `#[serde(rename_all = "snake_case")]` shape the CLI join
        // compares against.
        let role = row.role.as_str().to_owned();
        Self {
            alloc_id: row.alloc_id.to_string(),
            probe_idx: row.probe_idx.get(),
            role,
            status,
            last_observed_at_unix_ms: row.last_observed_at_unix_ms,
        }
    }
}

/// How an allocation's process ended, as the history body carries it (feature
/// `restart-history-across-replacement`, feature-delta section 3.7.4):
/// `{"kind":"clean_exit"}` or `{"kind":"crashed","exit_code":N,"signal":S}`, each `Option` field
/// omitted when absent. It converts from `ExitKind` one to one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExitKindBody {
    /// The process exited with status 0.
    CleanExit,
    /// The process exited non-zero or was signalled.
    Crashed {
        /// The exit code, when the process exited.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        /// The terminating signal, when it was signalled.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signal: Option<i32>,
    },
}

impl From<overdrive_core::traits::driver::ExitKind> for ExitKindBody {
    fn from(kind: overdrive_core::traits::driver::ExitKind) -> Self {
        match kind {
            overdrive_core::traits::driver::ExitKind::CleanExit => Self::CleanExit,
            overdrive_core::traits::driver::ExitKind::Crashed { exit_code, signal } => {
                Self::Crashed { exit_code, signal }
            }
        }
    }
}

/// Who decided an allocation's stop: the eight words of the class of the decider that committed the
/// end (feature-delta sections 3.4e and 3.7.4). Projected from the intent's `decider` and from
/// nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum StopCauseBody {
    /// The operator's stop.
    Operator,
    /// The `Deleting` teardown's stop.
    System,
    /// The replacement stop of a newer generation.
    Replacement,
    /// A liveness probe's kill.
    LivenessProbe,
    /// A startup probe's kill.
    StartupProbe,
    /// The platform reclaimed the allocation.
    PlatformReclaimed,
    /// A launch ended by its failing site or `EndLaunch`.
    LaunchEnded,
    /// A fail-closed install helper ended it.
    FailClosed,
}

impl From<&overdrive_core::traits::stop_intent::IntendedEnd> for StopCauseBody {
    // SCAFFOLD (restart-history-across-replacement): the projection is total and pinned; this body
    // answers `Operator` for every end, so a wire test over the other seven words fails for the
    // semantic reason until DELIVER maps the decider one to one.
    fn from(_end: &overdrive_core::traits::stop_intent::IntendedEnd) -> Self {
        Self::Operator
    }
}
