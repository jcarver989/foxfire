# Foxfire workspace blocks

Browse a workspace and review local Git changes without an agent, socket or UI.
From the Foxfire checkout, run:

```sh
cargo run -p foxfire-blocks --example code_review -- .
```

The example reports status and prints the first changed file's patch. A clean
worktree or unavailable Git review returns immediately. File browsing remains
available outside a Git repository.

`workspace::builder(path).await?.build()?` grants a directory to one host.
`workspace::ensure(&client)` gets its runtime-owned status block. Use
`CodeReview::create(&client)` for a session-owned tree and diff linked by
future selections. Drop `selection` to unlink the handles, or call
`close().await` on the composition to release both instances. For an existing
tree, drive `follow_selection(&tree, &diff)` **instead** to include its current
selection and coalesce subsequent updates.

Selection accepts a target; it does not wait for Git. Use `wait_for_document`
with a diff watch to observe a matching result. For a repeat activation, advance
the watch past the previous ready state first. Read pages with the returned revision;
if it is stale, start again from the latest ready state.

The default `host` feature includes the embedded native runtime. For a portable
client, disable defaults and enable `client`. Import `foxfire_blocks::prelude::*`
for generated handle methods. Enable `session` for `BlockSession` and its application integrations. With no features only the contracts are needed.

## Embedding a local conversation

Desktop and the terminal client pass an authenticated `Session` to
`session::BlockSession::embed`. Construct the front end's `SessionView` with the
returned configuration and drain `BlockSession::try_next` before accepting input.
Forward the view's dispatched intents to the driver and process `next` on the application
loop. The agent owns the upstream session, responders and request execution;
embedded and remote views consume the same agent state watch and revision-pinned transcript stream. The embedded runtime is private to its view and retains native tool details. Shared hosts redact these details and embedded files unless configured otherwise. Native-only integrations
(such as sign-in and external review endpoints) stay inside
the embedded host rather than becoming remotely callable operations. Call `shutdown` when
the conversation ends. No RPC connection or separate server is needed.

`session::ReviewDriver` creates a private `Diff` for each review. Its native actor
uses `clankerdiff_engine::RepositoryEngine` directly. Live review needs the
repository root. A subtree grant still supports scoped patch reads
but cannot open a whole-repository review. Review drafts stay in the renderer. Submit
sends Clankerdiff's formatted feedback directly to the agent, without creating a
temporary review outbox. The diff watch carries a revision; `read_live` retrieves that
revision separately. Source lookups do not change selection.

For an explicit review override, serve the Foxfire block runtime, not the retired
`ClankerDiff` server. Use the relay's `/blocks/v1` WebSocket endpoint or run
`foxfire-relay stdio --cwd .` with one JSON-RPC frame per line. Both transports start with
`runtime.info` and must allow the client to create a private `foxfire.diff` block.

## Attaching a remote view

Pass `remote.client()` and `None` to `session::BlockSession::open` for the same
`BlockSession` interface over one authenticated runtime connection. It watches
`workspace` and attaches to `agent/default` if available. An agent failure does
not prevent browsing changes. Keep the result of `session.detach()` separately
from the rotating runtime credential. Pass it back when reconnecting to the same
workspace. The driver reuses the private review only for the same session and
creates a new one after expiry. Recover conversation state from history.

A `BlockSession` keeps each prompt, suggestion and review it sends until the agent
takes it. A rejected one returns whole to its sender as `Reply::SubmissionRestored`.
The detached lease carries any still unsettled: reopening against the same agent
sends only drafts that never started, and looks up other submissions by key without
resending them. A different agent or an expired receipt returns the draft with a
warning to check the conversation before sending again. `RuntimeLease` does this for WebSocket connections, even when the
endpoint's address changes. `SessionView::set_prompt_meta` sets the metadata, such as
an author, for prompts that have none. Use `detach` only for
handoff; `shutdown` explicitly closes the private review. Remote views apply ACP
conversation patches and use the completed-turn counter for notifications,
without inferring turn boundaries from replayed history.

## Hosting an agent

Register `agent::AgentHost::new(absolute_root, command)` with `.register(builder)`
before building a workspace runtime. `agent::AgentHost::ensure(&runtime).await?`
returns the runtime-owned `agent/default` handle. Other clients attach by ID.
The host resumes the workspace's most recently updated session, or starts the first one;
an embedded factory gets the same from `AgentHost::open_latest`. A session that cannot be
resumed fails startup. So does an agent that needs its user to sign in.

`prompt` accepts text only while idle. `submit` can queue a follow-up with an empty
attachment list or ordered workspace-relative files, inline text, links,
base64-encoded images, and comments pinned to artifacts. The host refuses paths outside the workspace and limits
attachments to 32 per prompt, 1 MiB per text item and 5 MiB in total. A workspace file
that is not text, or is over a limit, reaches the agent as a link to open itself.
The host passes other links on without opening them, and refuses `file:` URIs.
`submit` also takes optional `meta`, such as a prompt's author, which the agent
receives as ACP `_meta`, and an optional `idempotencyKey`. After an uncertain outcome,
call `delivery` on the same instance with the original key. It returns `queued` or
`accepted`, or the `rejected` error if the agent refused it. Check again when the key
leaves the watched queue. Only the latest 256 settled keys are remembered: a null
result means unknown, not safe to repeat.

Watch state for activity and unresolved questions, including child session requests.
It also holds the session's slash `commands`, the `suggestions` that `suggest` sends by ID,
the start of each `queued` prompt, the latest `prompt` and how the `lastTurn` ended.

Use `agent::TranscriptSync::attach(&handle).await?` to subscribe before reading
history. Read the replica with `sync.conversation()`. `sync.changed().await?`
applies contiguous edits or takes a fresh snapshot after a gap or session switch.
Both `HistoryPage` and `TranscriptDelta` carry `foxfire_acp::conversation::ConversationPatch`.
Manual readers concatenate the pages' `patch.items` in order before constructing
the conversation. Pass the returned cursor unchanged; restart on `stale_cursor`
if another reader displaces the pinned revision.

By default, shared patches include plans, usage and nested tool status, but omit raw tool
inputs, outputs, tool content and private ACP metadata. Embedded files and media
are represented by display text. `AgentHost::transcripts(TranscriptDetail::Full)`
includes everything the agent sent instead, for clients trusted with the whole session.
Either way, items too large for a transport frame are visibly shortened. These restrictions apply to typed block calls
as well as RPC. Conversation IDs identify generations within the runtime, not
credentials for access to artifacts.

## Resources and reviews

For each artifact viewer, use `client.create::<Artifact>(ArtifactConfig { transcript, id })`
with the transcript generation and content digest from history. Earlier versions can
be open alongside newer ones. Follow `read(0)` and then `read(next)` until `next`
is absent. Switching sessions or losing the agent revokes the old generation.
Render images and sandboxed HTML in the client using the returned media type.
Markdown review requests already carry the document in the typed question.

Create `review::Review` with `ReviewConfig::Resource` for a named revision or
`ReviewConfig::Request` for the originating block ID and pending question ID.
Use `edit` to replace the draft with anchored comments. `submit` emits
`ReviewSubmitted` and keeps a copy in `state.pending`; submitting an empty
draft means approval. Use a runtime-owned instance if a review must outlive
its creating session. Retention lasts for the instance lifetime, not a restart.

One application consumer should subscribe to `ReviewSubmitted`, then check
`state.pending` on attach or after stream loss. Pass the observed ID to
`review::deliver(&review, id, &agent)`. It claims that submission, enqueues
ordinary feedback, answers requested reviews, and acknowledges success.
A definite rejection releases the claim. For an uncertain outcome, reconcile
with the agent before using the returned receipt to `ack` or `release`;
never automatically resend. No forwarding runs just because a viewer attaches.
