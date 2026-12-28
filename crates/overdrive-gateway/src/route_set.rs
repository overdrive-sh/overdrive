//! Serialized singleton public Route-set owner.
//!
//! One task owns the one store key `public-ingress/route-set`; every command
//! reads the slot, decides and writes inside that task's turn, so two
//! competing Route IDs cannot both claim the slot.

use std::num::NonZeroU16;
use std::sync::Arc;

use overdrive_core::aggregate::IntentKey;
use overdrive_core::codec::envelope::EnvelopeError;
use overdrive_core::dataplane::Proto;
use overdrive_core::id::WorkloadId;
use overdrive_core::public_ingress::{
    PublicRouteSetV1, Route, RouteApplyOutcome, RouteCodecError, RouteId, RouteWithdrawOutcome,
};
use overdrive_core::traits::IntentStore;
use overdrive_core::traits::intent_store::{IntentStoreError, PutOutcome, TxnOp, TxnOutcome};
use thiserror::Error;
use tokio::sync::{mpsc, oneshot};
use tokio_util::bytes::Bytes;
use tokio_util::sync::CancellationToken;

use crate::frontend::{FrontendClass, FrontendReadError, read_service_frontend};

/// Command channel depth: commands are small and answered one at a time.
const COMMAND_CAPACITY: usize = 16;

enum RouteSetCommand {
    Apply {
        route: Route,
        reply: oneshot::Sender<Result<RouteApplyOutcome, PublicRouteSetError>>,
    },
    Withdraw {
        route_id: RouteId,
        reply: oneshot::Sender<Result<RouteWithdrawOutcome, PublicRouteSetError>>,
    },
}

/// Clone-safe command capability of the one Route Set owner task.
#[derive(Clone)]
pub struct PublicRouteSetHandle {
    commands: mpsc::Sender<RouteSetCommand>,
}

impl PublicRouteSetHandle {
    /// Declare, replace or replay the one Route.
    ///
    /// # Errors
    /// `OccupiedByDifferentRoute` when the slot holds another Route ID;
    /// `TargetRefused` when the named workload is not a Declared Service
    /// exposing the listener; `Intent` / `Decode` for store failures; `OwnerUnavailable` when the
    /// owner task is gone.
    pub async fn apply(&self, route: Route) -> Result<RouteApplyOutcome, PublicRouteSetError> {
        let (reply, answer) = oneshot::channel();
        self.commands
            .send(RouteSetCommand::Apply { route, reply })
            .await
            .map_err(|_| PublicRouteSetError::OwnerUnavailable)?;
        answer.await.map_err(|_| PublicRouteSetError::OwnerUnavailable)?
    }

    /// Withdraw the Route with `route_id`.
    ///
    /// # Errors
    /// `WithdrawIdMismatch` when the slot holds another Route ID; `Intent` /
    /// `Decode` for store failures; `OwnerUnavailable` when the owner task is
    /// gone.
    pub async fn withdraw(
        &self,
        route_id: RouteId,
    ) -> Result<RouteWithdrawOutcome, PublicRouteSetError> {
        let (reply, answer) = oneshot::channel();
        self.commands
            .send(RouteSetCommand::Withdraw { route_id, reply })
            .await
            .map_err(|_| PublicRouteSetError::OwnerUnavailable)?;
        answer.await.map_err(|_| PublicRouteSetError::OwnerUnavailable)?
    }
}

/// Why a Route's target is not admissible. Server-side only: the wire carries
/// the single code `route_target_refused`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteTargetRefusal {
    NeverDeclared,
    Deleting,
    Deleted,
    NotAService,
    ListenerNotExposed { port: NonZeroU16, protocol: Proto },
}

#[derive(Debug, Error)]
pub enum PublicRouteSetError {
    #[error("Route target {service} refused: {refusal:?}")]
    TargetRefused { service: WorkloadId, refusal: RouteTargetRefusal },
    #[error("Route intent operation failed: {0}")]
    Intent(IntentStoreError),
    #[error("Route decode failed: {0}")]
    Decode(RouteCodecError),
    #[error("Route encode failed: {0}")]
    Encode(EnvelopeError),
    #[error("Route slot is occupied by {current}; attempted {attempted}")]
    OccupiedByDifferentRoute { current: RouteId, attempted: RouteId },
    #[error("Route withdrawal ID {attempted} does not match {current}")]
    WithdrawIdMismatch { current: RouteId, attempted: RouteId },
    #[error("Route owner unavailable")]
    OwnerUnavailable,
}

/// The Route Set owner: opened at builder construction (which persists the
/// canonical empty slot when absent), run as one task at start.
pub(crate) struct PublicRouteSetOwner {
    intent: Arc<dyn IntentStore>,
    commands: mpsc::Receiver<RouteSetCommand>,
}

impl PublicRouteSetOwner {
    /// Persist the canonical empty set when the key is absent and return the
    /// owner with its command handle.
    pub(crate) async fn open(
        intent: Arc<dyn IntentStore>,
    ) -> Result<(Self, PublicRouteSetHandle), PublicRouteSetError> {
        let empty = Self::encode(&PublicRouteSetV1 { route: None })?;
        match intent
            .put_if_absent(IntentKey::public_route_set().as_bytes(), empty.as_ref())
            .await
            .map_err(PublicRouteSetError::Intent)?
        {
            PutOutcome::Inserted => {}
            PutOutcome::KeyExists { .. } => {
                Self::read(intent.as_ref()).await?;
            }
        }
        let (sender, commands) = mpsc::channel(COMMAND_CAPACITY);
        Ok((Self { intent, commands }, PublicRouteSetHandle { commands: sender }))
    }

    fn encode(set: &PublicRouteSetV1) -> Result<Vec<u8>, PublicRouteSetError> {
        set.archive_for_store()
            .map(|bytes| bytes.as_slice().to_vec())
            .map_err(PublicRouteSetError::Encode)
    }

    /// The persisted slot; an absent key reads as the empty set.
    pub(crate) async fn read(
        intent: &dyn IntentStore,
    ) -> Result<Option<Route>, PublicRouteSetError> {
        let Some(bytes) = intent
            .get(IntentKey::public_route_set().as_bytes())
            .await
            .map_err(PublicRouteSetError::Intent)?
        else {
            return Ok(None);
        };
        let decoded = PublicRouteSetV1::from_store_bytes(&bytes);
        match decoded {
            Ok(set) => Ok(set.route),
            Err(source) => {
                let key = IntentKey::public_route_set();
                tracing::error!(
                    name: "gateway.route_set.decode_failed",
                    key = key.as_str(),
                    error = ?source,
                );
                Err(PublicRouteSetError::Decode(source))
            }
        }
    }

    async fn write(&self, route: Option<Route>) -> Result<(), PublicRouteSetError> {
        let bytes = Self::encode(&PublicRouteSetV1 { route })?;
        self.intent
            .put(IntentKey::public_route_set().as_bytes(), bytes.as_slice())
            .await
            .map_err(PublicRouteSetError::Intent)
    }

    /// Admit the Route's target through the shared Declared-Service read, then
    /// commit the Route set requiring the head bytes that read returned. A
    /// `Conflict` means the head moved (or a delete committed): re-read and
    /// re-decide.
    async fn apply(&self, route: Route) -> Result<RouteApplyOutcome, PublicRouteSetError> {
        loop {
            let current = Self::read(self.intent.as_ref()).await?;
            if let Some(current) = &current {
                if current.route_id() != route.route_id() {
                    return Err(PublicRouteSetError::OccupiedByDifferentRoute {
                        current: current.route_id().clone(),
                        attempted: route.route_id().clone(),
                    });
                }
                if *current == route {
                    return Ok(RouteApplyOutcome::Unchanged);
                }
            }
            let reference = route.service_listener();
            let service = reference.service();
            let (head, class) = read_service_frontend(self.intent.as_ref(), reference)
                .await
                .map_err(Self::read_fault)?;
            let refusal = match class {
                FrontendClass::Declared(_) => None,
                FrontendClass::NeverDeclared => Some(RouteTargetRefusal::NeverDeclared),
                FrontendClass::Deleting => Some(RouteTargetRefusal::Deleting),
                FrontendClass::Deleted => Some(RouteTargetRefusal::Deleted),
                FrontendClass::NotAService => Some(RouteTargetRefusal::NotAService),
                FrontendClass::ListenerNotExposed { port, protocol } => {
                    Some(RouteTargetRefusal::ListenerNotExposed { port, protocol })
                }
            };
            if let Some(refusal) = refusal {
                return Err(PublicRouteSetError::TargetRefused {
                    service: service.clone(),
                    refusal,
                });
            }
            let bytes = Self::encode(&PublicRouteSetV1 { route: Some(route.clone()) })?;
            let outcome = self
                .intent
                .txn(vec![
                    TxnOp::Require {
                        key: Bytes::copy_from_slice(
                            IntentKey::for_workload_head(service).as_bytes(),
                        ),
                        expected: head,
                    },
                    TxnOp::Put {
                        key: Bytes::copy_from_slice(IntentKey::public_route_set().as_bytes()),
                        value: Bytes::from(bytes),
                    },
                ])
                .await
                .map_err(PublicRouteSetError::Intent)?;
            match outcome {
                TxnOutcome::Committed if current.is_some() => {
                    return Ok(RouteApplyOutcome::Replaced);
                }
                TxnOutcome::Committed => return Ok(RouteApplyOutcome::Declared),
                TxnOutcome::Conflict => {}
            }
        }
    }

    fn read_fault(error: FrontendReadError) -> PublicRouteSetError {
        match error {
            FrontendReadError::Intent(source) => PublicRouteSetError::Intent(source),
            FrontendReadError::Decode(source) => {
                PublicRouteSetError::Decode(RouteCodecError::Envelope(source))
            }
        }
    }

    async fn withdraw(
        &self,
        route_id: RouteId,
    ) -> Result<RouteWithdrawOutcome, PublicRouteSetError> {
        let Some(current) = Self::read(self.intent.as_ref()).await? else {
            return Ok(RouteWithdrawOutcome::Unchanged);
        };
        if *current.route_id() != route_id {
            return Err(PublicRouteSetError::WithdrawIdMismatch {
                current: current.route_id().clone(),
                attempted: route_id,
            });
        }
        self.write(None).await?;
        Ok(RouteWithdrawOutcome::Withdrawn)
    }

    /// Serve commands until `shutdown`; a dropped reply channel is ignored.
    pub(crate) async fn run(mut self, shutdown: CancellationToken) {
        loop {
            let command = tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                command = self.commands.recv() => command,
            };
            match command {
                None => return,
                Some(RouteSetCommand::Apply { route, reply }) => {
                    let _ = reply.send(self.apply(route).await);
                }
                Some(RouteSetCommand::Withdraw { route_id, reply }) => {
                    let _ = reply.send(self.withdraw(route_id).await);
                }
            }
        }
    }
}
