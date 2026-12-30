# foxfire-relay

Host one Foxfire runtime at `ws://127.0.0.1:7777/blocks/v1`. Both modes start a runtime-owned `foxfire.workspace` with the key `workspace`. Clients share the workspace but can open private, session-owned reviews. ACP is used only over stdio between the host and its agent, never as a client transport.

## Shared agent and workspace blocks

```sh
foxfire-relay serve --cwd . -- aether acp
```

This starts a JSON-RPC listener at `ws://127.0.0.1:7777/blocks/v1` with one runtime-owned `foxfire.agent` named `agent/default`. Only the host chooses the command. Clients share control of the conversation, including permission responses. If the agent exits, its block disappears but the workspace blocks and listener remain available.

```sh
export FOXFIRE_RUNTIME=ws://127.0.0.1:7777/blocks/v1
agent=$(foxfire block list --json | jq -r '.[] | select(.key == "agent/default") | .id')
foxfire block call "$agent" prompt '{"text":"Describe this workspace"}'
foxfire block state "$agent"
foxfire block call "$agent" history '{}'
```

Run `foxfire block watch "$agent"` in another terminal for current activity and pending requests, or add `--event foxfire.agent.transcript_delta` for live edits. To select a permission, use the actual request and choice IDs from `pending`, for example `foxfire block call "$agent" answer '{"requestId":1,"answer":{"choose":"allow"}}'`. Use `foxfire block call "$agent" cancel '{}'` to stop a turn. Disconnecting a client does not cancel it.

Artifact bytes are separate from agent state. Open a `foxfire.artifact` for each
transcript and digest and page through it with `read`. Clients choose how to render
that content. `foxfire.review` retains a submitted review until acknowledged;
the application decides which reviews to forward, not the relay.

## Workspace blocks without an agent

```sh
foxfire-relay --blocks-only --cwd .
```

This serves `foxfire.workspace`, `foxfire.file_tree`, `foxfire.diff` and `foxfire.review` at `ws://127.0.0.1:7777/blocks/v1`. Send one JSON-RPC request per text message, starting with `runtime.info`. There is no ACP listener or agent in this mode. Sessions have a 30-second reconnect grace period by default. Set `resumable: false` in `runtime.info` to release the session on disconnect.

Both blocks modes default to loopback. Admitted clients share workspace access. The relay denies direct Git repository actions such as staging via `foxfire.diff`; this does not limit what the upstream agent can do. If you bind to a non-loopback address, restrict direct access to the listener and put authentication and TLS at the proxy. Use `wss://` for remote connections. The proxy must handle any deployment-specific headers or WebSocket subprotocol negotiation; the relay does not inspect credentials or select a subprotocol.

Browser connections are denied by default. To allow a browser application, set `--allow-origin https://app.example.com` (exact origin, no trailing slash) and preserve the `Origin` header at the proxy. This check is not authentication: native clients can omit `Origin`.

## Validating startup

```sh
foxfire-relay validate ws://127.0.0.1:7777/blocks/v1
foxfire-relay validate ws://127.0.0.1:7777/blocks/v1 --require-agent
```

The first command checks the runtime handshake and reads the runtime-owned `workspace`. The second also reads `agent/default`. Neither creates blocks, retains a session lease, nor sends prompts. A busy agent is ready. After agent exit only the workspace check succeeds. The URL defaults to the local endpoint above. `--timeout` bounds the whole check in seconds (default 30); only connection setup is retried.

## Activity events

```sh
foxfire-relay serve --events - --cwd . -- aether acp
```

The relay watches the shared agent block even when no clients are connected. It writes an initial snapshot and subsequent activity changes as JSON Lines to stdout. For example:

```jsonl
{"seq":1,"sessionId":"s1","activity":"idle","queued":0,"pendingRequests":0,"completedTurns":0}
{"seq":2,"sessionId":"s1","activity":"working","queued":0,"pendingRequests":0,"completedTurns":0}
{"seq":3,"sessionId":"s1","activity":"requires_action","queued":0,"pendingRequests":1,"completedTurns":0}
{"seq":4,"sessionId":"s1","activity":"idle","queued":0,"pendingRequests":0,"completedTurns":1}
```

`pendingRequests` counts outstanding permissions and other questions, including those from child sessions. `completedTurns` counts finished (not cancelled) turns for the lifetime of the agent block, including fast turns between snapshots. `seq` counts output lines, not turns. This is a current-state watch, not a lossless turn log: rapid intermediate changes can coalesce. No prompt content, permission details, message metadata or ACP stop reasons are included. A slow reader does not block the runtime; a broken output stream stops reporting, not serving.

## Configuration

`--listen` and `--cwd` default to `127.0.0.1:7777` and the current directory. Set `FOXFIRE_RELAY_LISTEN` or `FOXFIRE_RELAY_CWD` to override those defaults. `FOXFIRE_RELAY_EVENTS=-` enables activity reporting for `serve`. Logs go to stderr; set `RUST_LOG` to change the level.

## License

MIT
