use crate::agents::AgentTransport;
use crate::target::{AgentConnector, SessionTarget};
use foxfire_core::runtime::ReviewOverride;
use foxfire_ui::backend::{ConnectFailure, Opening, SessionLink};
use foxfire_ui::driver::{OpenedSession, RuntimeLease, drive, drive_embedded, open_runtime};
use std::sync::Arc;
use std::time::Instant;
use tracing::{Span, field};

pub(super) fn open(
    thread: usize,
    connector: Arc<AgentConnector>,
    mut target: SessionTarget,
    opening: Opening,
    lease: RuntimeLease,
) -> SessionLink {
    let span = tracing::debug_span!(target: "foxfire_startup", "thread_startup", thread, agent = target.label(), instance = field::Empty);
    if let Some(instance) = target.instance() {
        span.record("instance", instance);
    }
    let _entered = span.entered();
    if let SessionTarget::Agent { agent, .. } = &target
        && matches!(agent.config.transport, AgentTransport::Stdio(_))
    {
        return drive_embedded(connect(connector, target, opening));
    }
    drive(|launches| async move {
        let started = Instant::now();
        if let Some(launched) = connector.launch(&target).await? {
            Span::current().record("instance", launched.as_str());
            tracing::debug!(target: "foxfire_startup", elapsed_ms = started.elapsed().as_millis(), "Launch command finished");
            target.set_instance(launched.clone());
            launches.launched(launched);
        }
        if let Some(endpoint) = connector.runtime_endpoint(&target).await? {
            return open_runtime(endpoint, lease).await;
        }
        connect(connector, target, opening).await
    })
}

async fn connect(
    connector: Arc<AgentConnector>,
    target: SessionTarget,
    opening: Opening,
) -> Result<OpenedSession, ConnectFailure> {
    let session = connector.connect(&target, opening).await?;
    Ok(OpenedSession::from(session).reviewed_at(async move {
        let source = connector.review_override(&target).await;
        source.unwrap_or_else(|error| Some(ReviewOverride::Unavailable(error.to_string())))
    }))
}
