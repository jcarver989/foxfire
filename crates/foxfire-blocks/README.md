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
for generated handle methods. With no features only the contracts are needed.

## Hosting an agent

Register `agent::AgentHost::new(absolute_root, command)` with `.register(builder)`
before building a workspace runtime. `agent::AgentHost::ensure(&runtime).await?`
returns the runtime-owned `agent/default` handle. Other clients attach by ID.
`prompt` accepts work without waiting for completion; `enqueue` submits a follow-up.
Watch state for activity and unresolved questions, including child session requests.

Use `agent::TranscriptSync::attach(&handle).await?` to subscribe before reading
history. `changed().await?` applies contiguous edits or resnapshots after a gap or
session switch. A manual history reader must pass the returned cursor unchanged;
if another snapshot displaces the pinned revision, restart on `stale_cursor`.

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
