# foxfire-relay

foxfire-relay runs an [ACP](https://agentclientprotocol.com/) agent over stdio and lets multiple Foxfire clients connect to it over WebSocket. All clients share one live session. The relay also answers Foxfire's diff and workspace status requests, so a client needs no other connection to the workspace.

```sh
foxfire-relay --listen 0.0.0.0:7777 --cwd /workspace -- my-agent acp
```

Clients use ACP v2. The relay also adapts agents that negotiate ACP v1.

The relay does not authenticate clients in any mode. Run it only on a network that restricts access, such as a sandbox behind an authenticated proxy.

## Shared agent and workspace blocks

```sh
foxfire-relay serve --cwd . -- aether acp
```

This starts a JSON-RPC listener at `ws://127.0.0.1:7777/blocks/v1` with one runtime-owned `foxfire.agent` named `agent/default`. Only the host chooses the command. Clients share control of the conversation, including permission responses. If the agent exits, its block disappears but the workspace blocks and listener remain available. The ACP invocation above is a separate host for existing applications, not another route into this conversation.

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

Both blocks modes default to loopback. All admitted clients share full workspace access. If you bind to a non-loopback address, restrict direct access to the listener and put authentication and TLS at the proxy. Use `wss://` for remote connections. The proxy must handle any deployment-specific headers or WebSocket subprotocol negotiation; the relay does not inspect credentials or select a subprotocol.

Browser connections are denied by default. To allow a browser application, set `--allow-origin https://app.example.com` (exact origin, no trailing slash) and preserve the `Origin` header at the proxy. This check is not authentication: native clients can omit `Origin`.

The following sections apply to ACP mode.

## Validating startup

```sh
foxfire-relay validate ws://127.0.0.1:7777/ --timeout 240
```

This waits for a running relay, initializes an ACP client, requests `session/new` in the workspace the relay reports, and disconnects without prompting. It can create a session. Only the WebSocket handshake is retried. The URL defaults to `ws://127.0.0.1:7777/` and the entire check defaults to 30 seconds.

## Connecting Foxfire

Set a remote's `acp.websocket` command to one that prints the relay's endpoint as JSON:

```json
{ "url": "wss://sandbox.example.com/", "headers": {} }
```

The remote does not need a `diff` channel or `acp.cwd`, because the relay provides both. While a dynamic remote starts, Foxfire retries refused connections.

## The live session

The first session a client opens becomes the relay's live session, and it stays live after every client leaves.

- A client that connects later is told of it and joins it with its history. So does a client that asks for a new session, which means `/clear` rejoins the live session rather than starting over.
- A client may resume a different session, which then becomes the live one, only while no other client is using the current one.
- When the relay starts, it adopts the workspace's most recently updated session as the live one and resumes it once a client joins.
- If the agent no longer knows the live session, the client that tried to join gets the agent's error, and the next one to open a session creates a new one.

## Enqueue a prompt

Use `_foxfire/enqueue_prompt` to submit a prompt to an open session without joining it or loading its history. After `initialize`, check that `result.capabilities.session.prompt._meta.foxfire.enqueuePrompt` is `true`.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":2,"info":{"name":"sender","version":"1"},"capabilities":{}}}
{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"agent","version":"1"},"capabilities":{"session":{"prompt":{"_meta":{"foxfire":{"enqueuePrompt":true}}}}}}}
```

Send the same parameters as [`session/prompt`](https://agentclientprotocol.com/protocol/v2/prompt-lifecycle). You can disconnect when the relay returns `{}`. Use `session/prompt` instead if you need confirmation that the agent inserted the message.

```jsonl
{"jsonrpc":"2.0","id":2,"method":"_foxfire/enqueue_prompt","params":{"sessionId":"sess_1","idempotencyKey":"3836533d-646b-48bb-976f-e82b929d2563","prompt":[{"type":"text","text":"Check the tests"}]}}
{"jsonrpc":"2.0","id":2,"result":{}}
```

The relay returns an error if it cannot accept the prompt:

```jsonl
{"jsonrpc":"2.0","id":2,"error":{"code":-32600,"message":"Invalid request","data":"initialize before enqueueing a prompt"}}
{"jsonrpc":"2.0","id":2,"error":{"code":-32602,"message":"Invalid params","data":"sessionId and prompt must not be empty"}}
{"jsonrpc":"2.0","id":2,"error":{"code":-32002,"message":"Resource not found","data":{"sessionId":"sess_1"}}}
{"jsonrpc":"2.0","id":2,"error":{"code":-32603,"message":"Internal error","data":"agent unavailable"}}
```

The relay logs later failures to stderr. Pending prompts can be lost if the relay exits. If you lose the response, do not retry automatically. The relay deduplicates pending requests by session and `idempotencyKey`. After insertion, [retry protection](https://agentclientprotocol.com/protocol/v2/prompt-lifecycle#retrying-a-prompt) depends on the agent. ACP v1 does not support it.

Run the [Python example](examples/enqueue_prompt.py) with `websockets` installed:

```sh
python examples/enqueue_prompt.py ws://127.0.0.1:7777/ sess_1 'Check the tests'
```

## Artifacts

The relay gives the agent a `submit_artifact` tool, so that it can show people something it made inline in the conversation. It does this with `foxfire_artifacts::ArtifactHost`, which the desktop app also puts in front of an agent it runs itself. The SDK attaches the tool to each new or resumed session. It uses MCP over ACP natively, or authenticated loopback HTTP for agents that support MCP 2026-07-28 over HTTP.

- The agent submits an ordered `artifacts` list of HTML pages or PNG, JPEG, GIF or WebP images. One submission is one transcript item: a card for a single file, a comparison board for several. Resubmitting any member updates it in place. New files submitted alongside an existing member append to its set; a submission cannot merge separate sets. The relay copies it, so a later edit does not change what was shown. Submitting the file again after it changed makes the next version of the same artifact, which takes the place of the one before in the conversation. An artifact belongs to the session whose tool submitted it, and each session counts its own versions.
- Clients receive the complete ordered set in `_foxfire/artifact` (`artifact` followed by optional `related` members), with a stable opaque slot per file and the comment threads on each, and fetch the content of any of its versions with `_foxfire/artifact_fetch`. The relay forwards fetches to the artifact host rather than answering them, so its history holds only the announcements. There is no limit on how many a session submits.
- People comment on an artifact's page in their prompts, as `foxfire_acp::artifact::comment` blocks numbered within the session. The artifact host keeps each comment's thread, renumbering one sent under a number already taken, and the agent answers comments by number in `submit_artifact`'s `replies`. When a thread changes, its set is announced again. Clients resolve or reopen a thread with `_foxfire/artifact_comment_resolve`, which the relay forwards to the host.
- Clients that join later are shown what was submitted before. When everyone has left and the agent replays the session, the newest version of each artifact follows its replay, so they are shown at the end, not where they were made.
- Copies and comment threads are kept in a temporary directory and in memory, so they are gone after a restart.
- An agent advertising neither supported transport is not given the tool.

## Activity events

With `--events -`, the relay writes what it sees of the live session to standard output, one JSON object to a line, whether or not a client is connected. A process that starts the relay can read these to follow the agent without connecting a client of its own. Without the flag, the relay writes nothing to standard output.

```json
{"seq":4,"sessionId":"sess_1","stateUpdate":{"sessionUpdate":"state_update","state":"running"},"messageId":"msg_1","pendingRequests":0}
{"seq":5,"sessionId":"sess_1","stateUpdate":{"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn"},"messageId":"msg_1","pendingRequests":0}
```

- The first line is written when the relay is ready for clients, and another follows each change. Every line holds all five fields. `seq` counts lines from 1 since the relay started, so a reader can tell that it missed none.
- `stateUpdate` is the last [`state_update`](https://agentclientprotocol.com/protocol/v2/prompt-lifecycle#session-states) the agent sent for the live session, as the agent sent it. It is `null` until the agent sends one, and ACP treats a session as idle until then. The relay leaves its meaning to the reader: a turn ends when `state` changes to `idle`, and `stopReason` says why.
- `messageId` is the ID of the last user message the agent reported, the one it answers that message's `session/prompt` with. It stays until the next user message. An agent can take several messages before it goes idle, and can run again without a new one.
- `pendingRequests` counts the requests from the agent that no client has answered, such as permissions and elicitations, including those of the session's subagents.
- What the agent replays while it resumes a session is left out, apart from the state it ends on. So are the states of subagents.
- When another session becomes the live one, `stateUpdate` and `messageId` go back to `null`.
- Lines wait in memory for a slow reader. If standard output closes, the relay logs a warning and serves clients without reporting. When the relay exits, it gives the last line up to a second to be written.
- Events carry no message text, but `stateUpdate` can hold the agent's error for a failed turn.

A client can label a prompt for the reader, with who sent it for example, in the `_meta` of one of the prompt's content blocks. `--events-message-meta <KEY>` adds what that message holds under the key to each line, as `messageMeta`. Repeat the flag, or separate keys with commas, to report several.

```json
{"seq":4,"sessionId":"sess_1","stateUpdate":{"sessionUpdate":"state_update","state":"running"},"messageId":"msg_1","messageMeta":{"app/prompt":{"sender":"ada"}},"pendingRequests":0}
```

- `messageMeta` belongs to the message that `messageId` names, and changes with it. It is `null` when that message has none of the keys.
- The relay reads the content blocks of the agent's `user_message` and `user_message_chunk` updates, and takes each key from the first block that has it. ACP does not require an agent to return a prompt's blocks as it got them, so one that does not reports `null`.
- The whole value under a key is written, and nothing else from the message.

## Configuration

| Flag | Environment | Default |
| --- | --- | --- |
| `--listen` | `FOXFIRE_RELAY_LISTEN` | `127.0.0.1:7777` |
| `--cwd` | `FOXFIRE_RELAY_CWD` | The current directory |
| `--events` | `FOXFIRE_RELAY_EVENTS` | Off. `-` writes [activity events](#activity-events) to standard output |
| `--events-message-meta` | `FOXFIRE_RELAY_EVENTS_MESSAGE_META` | None. The `_meta` keys of user messages to report in activity events |

The relay logs to stderr at `info` level. Set `RUST_LOG` to change the level.

## License

MIT
