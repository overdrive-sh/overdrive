//! A structured-event capture for composed tests of `restart-history-across-replacement`: a
//! `tracing` layer that records every event's name (`name: "..."` override) and its fields, so a test
//! asserts the events the design names (`stop.completion_overdue`, `exit.stop_claim_contradicted`,
//! `guest.report.rejected`, `history.reclaim.boot_failed`, `stop_intent.undecodable`) without reading
//! a log file.
//!
//! The layer is installed as the process's global default: a composed test runs `run_server` on a
//! multi-thread runtime, so a thread-local default would miss events emitted on its other worker
//! threads. Each test runs in its own process under nextest, so the one global default is the test's
//! own.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use tracing_subscriber::layer::SubscriberExt as _;

/// One captured event: its name and the `Debug` rendering of each field.
#[derive(Debug, Clone)]
pub struct CapturedEvent {
    /// `Metadata::name` (the macro's `name:` override; a `target:`-less event's default otherwise).
    pub name: String,
    /// The event's fields, rendered with `Debug` (a string field keeps its quotes).
    pub fields: BTreeMap<String, String>,
}

/// The capturing layer and its shared log.
#[derive(Clone, Default)]
pub struct EventCapture(Arc<Mutex<Vec<CapturedEvent>>>);

struct FieldRecorder<'a>(&'a mut BTreeMap<String, String>);

impl tracing::field::Visit for FieldRecorder<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.insert(field.name().to_owned(), format!("{value:?}"));
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for EventCapture {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut fields = BTreeMap::new();
        event.record(&mut FieldRecorder(&mut fields));
        self.0
            .lock()
            .expect("capture lock")
            .push(CapturedEvent { name: event.metadata().name().to_owned(), fields });
    }
}

impl EventCapture {
    /// Install a capture as the process's global default subscriber and return it.
    ///
    /// # Panics
    ///
    /// When a global default subscriber is already set in this process.
    #[must_use]
    pub fn install() -> Self {
        let capture = Self::default();
        let subscriber = tracing_subscriber::Registry::default().with(capture.clone());
        tracing::subscriber::set_global_default(subscriber)
            .expect("no other global tracing subscriber is set in this test process");
        capture
    }

    /// Every event captured so far, in order.
    ///
    /// # Panics
    ///
    /// When the capture's mutex is poisoned.
    #[must_use]
    pub fn events(&self) -> Vec<CapturedEvent> {
        self.0.lock().expect("capture lock").clone()
    }

    /// The captured events of one name, in order.
    #[must_use]
    pub fn named(&self, name: &str) -> Vec<CapturedEvent> {
        self.events().into_iter().filter(|event| event.name == name).collect()
    }
}
