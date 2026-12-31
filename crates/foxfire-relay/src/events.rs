use foxfire_blocks::agent::{Activity, AgentHost, LastTurn, PromptSource};
use serde::Serialize;
use std::io::{self, Write};
use std::sync::Arc;
use std::thread;
use tokio::runtime::Handle;
use tokio::sync::{oneshot, watch};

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

pub(super) fn attach(
    host: AgentHost,
    keys: Vec<String>,
    mut sink: impl Write + Send + 'static,
) -> io::Result<(AgentHost, Reporter)> {
    let (send, mut snapshots) = watch::channel(None);
    let host = host.observe_activity(keys, move |state, prompt, last_turn| {
        let snapshot = ActivitySnapshot {
            session_id: state.session_id.clone(),
            activity: state.activity,
            queued: state.queued.len(),
            pending_requests: state.pending.len(),
            completed_turns: state.completed_turns,
            prompt: prompt.cloned(),
            last_turn: last_turn.cloned(),
        };
        send.send_if_modified(|current| {
            if current.as_deref() == Some(&snapshot) {
                return false;
            }
            *current = Some(Arc::new(snapshot));
            true
        });
    });
    let (stop, mut stopped) = oneshot::channel();
    let (written, finished) = oneshot::channel();
    let runtime = Handle::current();
    // A blocked output pipe must not stall either the actor or runtime shutdown.
    thread::Builder::new().name("relay-events".into()).spawn(move || {
        for seq in 1.. {
            let changed = runtime.block_on(async {
                tokio::select! {
                    biased;
                    result = snapshots.changed() => result.is_ok(),
                    _ = &mut stopped => false,
                }
            });
            if !changed {
                break;
            }
            let Some(snapshot) = snapshots.borrow_and_update().clone() else { break };
            let event = Event { seq, snapshot: &snapshot };
            if let Err(error) = serde_json::to_writer(&mut sink, &event)
                .map_err(io::Error::other)
                .and_then(|()| sink.write_all(b"\n"))
                .and_then(|()| sink.flush())
            {
                tracing::warn!(%error, "stopped reporting agent activity");
                break;
            }
        }
        let _ = written.send(());
    })?;
    Ok((host, Reporter { stop, finished }))
}

#[derive(Serialize)]
struct Event<'a> {
    seq: u64,
    #[serde(flatten)]
    snapshot: &'a ActivitySnapshot,
}

pub(super) struct Reporter {
    stop: oneshot::Sender<()>,
    finished: oneshot::Receiver<()>,
}

impl Reporter {
    pub(super) async fn finish(self) {
        let _ = self.stop.send(());
        let _ = self.finished.await;
    }
}
