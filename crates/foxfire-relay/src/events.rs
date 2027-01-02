use foxfire_blocks::agent::{Activity, AgentState, LastTurn, PromptSource};
use foxfire_runtime::Watch;
use serde::Serialize;
use serde_json::Map;
use std::io::{self, Write, stdout};
use std::thread;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ActivitySnapshot {
    activity: Activity,
    pending_requests: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt: Option<PromptSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_turn: Option<LastTurn>,
}

#[derive(Serialize)]
struct Event<'a> {
    seq: u64,
    #[serde(flatten)]
    snapshot: &'a ActivitySnapshot,
}

impl ActivitySnapshot {
    fn from_state(state: &AgentState, keys: &[String]) -> Self {
        let filtered = |prompt: &PromptSource| {
            let meta = prompt.meta.as_ref().and_then(|meta| {
                let selected: Map<_, _> =
                    keys.iter().filter_map(|key| Some((key.clone(), meta.get(key)?.clone()))).collect();
                (!selected.is_empty()).then_some(selected)
            });
            PromptSource { message_id: prompt.message_id.clone(), meta }
        };
        Self {
            activity: state.activity,
            pending_requests: state.pending.len(),
            prompt: state.prompt.as_ref().map(filtered),
            last_turn: state.last_turn.as_ref().map(|turn| LastTurn {
                number: turn.number,
                outcome: turn.outcome,
                prompt: turn.prompt.as_ref().map(filtered),
            }),
        }
    }
}

// A blocked stdout pipe must not stall agent supervision or runtime shutdown.
pub(super) fn report(mut state: Watch<AgentState>, keys: Vec<String>) -> io::Result<oneshot::Receiver<()>> {
    let (done, finished) = oneshot::channel();
    let runtime = Handle::current();
    thread::Builder::new().name("relay-events".into()).spawn(move || {
        let mut sink = stdout();
        let mut previous = None;
        let mut seq = 0;
        loop {
            let snapshot = ActivitySnapshot::from_state(&state.current().state, &keys);
            if previous.as_ref() != Some(&snapshot) {
                seq += 1;
                if let Err(error) = serde_json::to_writer(&mut sink, &Event { seq, snapshot: &snapshot })
                    .map_err(io::Error::other)
                    .and_then(|()| sink.write_all(b"\n"))
                    .and_then(|()| sink.flush())
                {
                    tracing::warn!(%error, "stopped reporting agent activity");
                    break;
                }
                previous = Some(snapshot);
            }
            if runtime.block_on(state.changed()).is_err() {
                break;
            }
        }
        let _ = done.send(());
    })?;
    Ok(finished)
}
