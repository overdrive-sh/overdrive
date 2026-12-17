//! Acceptance — a workflow body that returns `Err(TerminalError::explicit(..))` fails the workflow
//! with `WorkflowStatus::Failed { terminal: Explicit }`, and the SAME status reaches both the
//! durable journal `Terminal` command and the `WorkflowTerminal` observation row, byte-equal
//! (ADR-0065 §3, D3 lossless projection).
//!
//! Destination of the DST check `workflow-terminal-status-projection`, which leaves the catalogue
//! (ADR-0393): the property is one run with one outcome, no schedule. The sibling
//! `workflow_step_terminal_short_circuits` covers a step-authored terminal and reads only the
//! observation row; this test covers the body-authored terminal and the journal-versus-observation
//! equality that nothing else asserts.
//!
//! Port-to-port: the driving port is `WorkflowEngine::start`; the oracles are the
//! `ObservationStore` terminal row and the `JournalStore` journal. Evidence tier: Tier 1, default
//! lane, `Sim*` ports. It passes on arrival: it moves a working property out of DST.
//! CONTRACT_SHAPE: bounded-change.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::sync::Arc;

use async_trait::async_trait;

use overdrive_control_plane::journal::{JournalCommand, JournalStore, LoadedEntry, WorkflowId};
use overdrive_control_plane::workflow_runtime::{WorkflowEngine, WorkflowRegistry};

use overdrive_core::id::{ContentHash, CorrelationKey, NodeId};
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_core::traits::{Clock, Entropy, Transport};
use overdrive_core::workflow::{
    TerminalError, TerminalErrorKind, Workflow, WorkflowCtx, WorkflowName, WorkflowStart,
    WorkflowStatus,
};

use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::entropy::SimEntropy;
use overdrive_sim::adapters::journal::SimJournalStore;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::transport::SimTransport;

use overdrive_testing::placement;

placement!(host_pure);

const TERMINAL_DETAIL: &str = "authored terminal failure (body-authored)";

/// A workflow whose body returns an explicit terminal failure unconditionally.
struct AlwaysExplicitFailure;

impl AlwaysExplicitFailure {
    const WORKFLOW_NAME: &'static str = "body-authored-terminal-wf";

    fn spec() -> WorkflowStart {
        let mut input: Vec<u8> = Vec::new();
        ciborium::into_writer(&(), &mut input).expect("CBOR-encode unit");
        WorkflowStart {
            name: WorkflowName::new(Self::WORKFLOW_NAME).expect("valid kebab name"),
            input,
        }
    }
}

#[async_trait]
impl Workflow for AlwaysExplicitFailure {
    type Output = ();
    type Input = ();

    async fn run(&self, _ctx: &WorkflowCtx, _input: ()) -> Result<(), TerminalError> {
        Err(TerminalError::explicit(TERMINAL_DETAIL))
    }
}

fn cbor(status: &WorkflowStatus) -> Vec<u8> {
    let mut bytes = Vec::new();
    ciborium::into_writer(status, &mut bytes).expect("CBOR-encoding WorkflowStatus is total");
    bytes
}

#[tokio::test]
async fn a_body_authored_terminal_projects_failed_and_journal_and_observation_agree_byte_for_byte()
{
    let journal: Arc<dyn JournalStore> = Arc::new(SimJournalStore::new());
    let clock: Arc<dyn Clock> = Arc::new(SimClock::new());
    let transport: Arc<dyn Transport> = Arc::new(SimTransport::new());
    let entropy: Arc<dyn Entropy> = Arc::new(SimEntropy::new(0x5eed));
    let obs: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("node id"), 0));
    let mut registry = WorkflowRegistry::new();
    registry.register(AlwaysExplicitFailure::spec().name, || AlwaysExplicitFailure);
    let engine = WorkflowEngine::new(
        Arc::clone(&journal),
        clock,
        transport,
        entropy,
        registry,
        Arc::clone(&obs),
    );
    let spec = AlwaysExplicitFailure::spec();
    let correlation = CorrelationKey::derive(
        "wf-body-terminal-0001",
        &ContentHash::of(spec.name.as_str().as_bytes()),
        "start-workflow",
    );
    let workflow_id = WorkflowId::new("wf-body-terminal-0001").expect("valid instance id");

    engine.start(&spec, &correlation, &workflow_id).await.expect("engine start succeeds");
    engine.join_all().await;

    let terminals = obs.workflow_terminal_rows().await.expect("read terminal rows");
    let (_, observed) = terminals
        .iter()
        .find(|(corr, _)| *corr == correlation)
        .expect("a terminal body must write a WorkflowTerminal row");
    assert!(
        matches!(
            observed,
            WorkflowStatus::Failed { terminal }
                if terminal.kind() == TerminalErrorKind::Explicit
                    && terminal.detail() == TERMINAL_DETAIL
        ),
        "an authored Err(TerminalError::explicit) projects Failed{{Explicit}} with its detail, \
         got {observed:?}"
    );

    let loaded = journal.load_journal(&workflow_id).await.expect("load journal");
    let durable = loaded
        .iter()
        .find_map(|entry| match entry {
            LoadedEntry::Command(JournalCommand::Terminal { status }) => Some(status),
            _ => None,
        })
        .expect("the journal carries a Terminal command after the run");
    assert_eq!(durable, observed, "the durable and the observable terminal are the same status");
    assert_eq!(cbor(durable), cbor(observed), "and they are byte-equal on the wire (D3)");
}
