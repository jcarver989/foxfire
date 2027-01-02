# foxfire-relay

Host one Foxfire runtime at `ws://127.0.0.1:7777/blocks/v1`. Use `foxfire-relay serve` for workspace blocks alone or append `--` followed by an agent command to share a conversation. Both modes start a runtime-owned `foxfire.workspace` with the key `workspace`. Clients share the workspace but can open private, session-owned reviews. ACP is used only over stdio between the host and its agent, never as a client transport.

## Shared agent and workspace blocks

```sh
foxfire-relay serve --cwd . -- aether acp
```

This starts the agent and, once it is ready, a JSON-RPC listener at `ws://127.0.0.1:7777/blocks/v1` with one runtime-owned `foxfire.agent` named `agent/default`. Until then connections are refused, so clients can simply retry. Only the host chooses the command. Clients share control of the conversation, including permission responses. If the agent exits, the relay exits with an error, so that a supervisor can restart both.

A restarted relay resumes the workspace's most recently updated session with its full history. It starts a new session only if there is none, or if the agent cannot list or replay sessions. If the agent refuses to resume the session, the relay stops with an error instead of presenting a blank conversation.

**Only allow trusted clients.** Every client can read the full transcript, including tool inputs and outputs, embedded files and private metadata such as a prompt's author. Items too large for one message are visibly shortened.

```sh
url=ws://127.0.0.1:7777/blocks/v1
agent=$(foxfire --runtime "$url" block list --json | jq -r '.[] | select(.key == "agent/default") | .id')
foxfire --runtime "$url" block call "$agent" prompt '{"text":"Describe this workspace"}'
foxfire --runtime "$url" block state "$agent"
foxfire --runtime "$url" block call "$agent" history '{}'
```

Run `foxfire --runtime "$url" block watch "$agent"` in another terminal with the same `url` and `agent` values for current activity and pending requests, or add `--event foxfire.agent.transcript_delta` for live edits. To select a permission, use the actual request and choice IDs from `pending`, for example `foxfire --runtime "$url" block call "$agent" answer '{"requestId":1,"answer":{"choose":"allow"}}'`. Use `foxfire --runtime "$url" block call "$agent" cancel '{}'` to stop a turn. Disconnecting a client does not cancel it.

Artifact bytes are separate from agent state. Open a `foxfire.artifact` for each
transcript and digest and page through it with `read`. Clients choose how to render
that content. `foxfire.review` retains a submitted review until acknowledged;
the application decides which reviews to forward, not the relay.

## Workspace blocks without an agent

```sh
foxfire-relay serve --cwd .
```

This serves `foxfire.workspace`, `foxfire.file_tree`, `foxfire.diff` and `foxfire.review` at `ws://127.0.0.1:7777/blocks/v1`. Send one JSON-RPC request per text message, starting with `runtime.info`. There is no ACP listener or agent in this mode. Sessions have a 30-second reconnect grace period by default. Set `resumable: false` in `runtime.info` to release the session on disconnect.

For a remote command that speaks over pipes, run `foxfire-relay stdio --cwd .` instead. It serves one client with the same workspace grants, no agent and no network listener. Each line on stdin and stdout is one JSON-RPC message. Diagnostics go to stderr. The relay exits on EOF.

Both WebSocket modes default to loopback. Admitted clients share workspace access. The relay denies direct Git repository actions such as staging via `foxfire.diff`; this does not limit what the upstream agent can do. If you bind to a non-loopback address, restrict direct access to the listener and put authentication and TLS at the proxy. Use `wss://` for remote connections. The proxy must handle any deployment-specific headers or WebSocket subprotocol negotiation; the relay does not inspect credentials or select a subprotocol.

Browser connections are denied by default. To allow a browser application, set `--allow-origin https://app.example.com` (exact origin, no trailing slash; repeat the option to allow several) and preserve the `Origin` header at the proxy. This check is not authentication: native clients can omit `Origin`.

## Validating startup

```sh
foxfire-relay validate ws://127.0.0.1:7777/blocks/v1
foxfire-relay validate ws://127.0.0.1:7777/blocks/v1 --require-agent
```

The first command checks the runtime handshake and reads the runtime-owned `workspace`. The second also reads `agent/default`. Neither creates blocks, retains a session lease, nor sends prompts. A busy agent is ready. The URL defaults to the local endpoint above. `--timeout` bounds the whole check in seconds (default 30); only connection setup is retried.

## Activity events

```sh
foxfire-relay serve --events --cwd . -- aether acp
```

With an agent command, `--events` enables activity reporting. The relay watches the shared agent block even when no clients are connected. It writes an initial snapshot and subsequent activity changes as JSON Lines to stdout. For example:

```jsonl
{"seq":1,"activity":"idle","pendingRequests":0}
{"seq":2,"activity":"working","pendingRequests":0,"prompt":{"messageId":"m1","meta":null}}
{"seq":3,"activity":"requires_action","pendingRequests":1,"prompt":{"messageId":"m1","meta":null}}
{"seq":4,"activity":"idle","pendingRequests":0,"prompt":{"messageId":"m1","meta":null},"lastTurn":{"number":1,"outcome":"completed","prompt":{"messageId":"m1","meta":null}}}
```

`pendingRequests` counts outstanding permissions and other questions, including those from child sessions. `prompt` identifies the latest prompt to reach this session. `lastTurn` describes the latest turn to end: its `outcome` is `completed`, `cancelled` or `failed`, and its `number` counts all of them, so a gap means that a turn went unreported. Replayed turns from a resumed session do not count. `seq` counts output lines, not turns. Both counters restart with the relay. This is a current-state watch, not a lossless turn log: rapid intermediate changes can coalesce. No prompt content or permission details are included. A slow reader does not block the runtime; a broken output stream stops reporting, not serving.

Prompt metadata is **opt-in on stdout only**. By default `prompt.meta` and `lastTurn.prompt.meta` are `null` in activity events. To include author attribution on stdout:

```sh
foxfire-relay serve --events --events-message-meta contextbridge/prompt --cwd . -- aether acp
```

Repeat `--events-message-meta KEY` for more exact, case-sensitive top-level keys. Each selected value is included whole, e.g. `"meta":{"contextbridge/prompt":{"authorId":"ada"}}`. No matching keys means `null`. The option requires `--events` and does not limit what clients see in the full transcript. Treat stdout as sensitive and the values as client-supplied, not authenticated identities. Use `lastTurn.prompt` to attribute a finished turn because `prompt` may already refer to a newer one.

## Configuration

Use `--listen` and `--cwd` to override the default address (`127.0.0.1:7777`) and workspace (current directory). Logs go to stderr; set `RUST_LOG` to change the level.

## License

MIT
