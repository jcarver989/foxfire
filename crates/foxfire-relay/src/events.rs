use foxfire_blocks::agent::{Activity, AgentState, LastTurn, PromptSource};
use foxfire_runtime::Watch;
use serde::Serialize;
use std::io::{self, Write};
use std::thread;
use tokio::sync::{mpsc, oneshot};

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ActivitySnapshot {
    session_id: String,
    activity: Activity,
    queued: usize,
    pending_requests: usize,
    completed_turns: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt: Option<PromptSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_turn: Option<LastTurn>,
}

impl From<&AgentState> for ActivitySnapshot {
    fn from(state: &AgentState) -> Self {
        Self {
            session_id: state.session_id.clone(),
            activity: state.activity,
            queued: state.queued.len(),
            pending_requests: state.pending.len(),
            completed_turns: state.completed_turns,
            prompt: state.prompt.clone(),
            last_turn: state.last_turn.clone(),
        }
    }
}

#[derive(Serialize)]
struct Event {
    seq: u64,
    #[serde(flatten)]
    snapshot: ActivitySnapshot,
}

/// The receiver resolves once the last event is written, or can no longer be.
pub(super) fn report(
    mut watch: Watch<AgentState>,
    mut sink: impl Write + Send + 'static,
) -> io::Result<oneshot::Receiver<()>> {
    let (written, finished) = oneshot::channel();
    let (send, mut receive) = mpsc::channel::<Vec<u8>>(64);
    thread::Builder::new().name("relay-events".into()).spawn(move || {
        while let Some(line) = receive.blocking_recv() {
            if let Err(error) = sink.write_all(&line).and_then(|()| sink.flush()) {
                tracing::warn!(%error, "stopped reporting agent activity");
                break;
            }
        }
        let _ = written.send(());
    })?;
    let mut event = Event { seq: 1, snapshot: ActivitySnapshot::from(&watch.current().state) };
    tokio::spawn(async move {
        loop {
            let mut line = match serde_json::to_vec(&event) {
                Ok(line) => line,
                Err(error) => return tracing::warn!(%error, "could not encode agent activity"),
            };
            line.push(b'\n');
            if send.send(line).await.is_err() {
                return;
            }
            loop {
                let Ok(next) = watch.changed().await else { return };
                let snapshot = ActivitySnapshot::from(&next.state);
                if snapshot != event.snapshot {
                    event = Event { seq: event.seq + 1, snapshot };
                    break;
                }
            }
        }
    });
    Ok(finished)
}
