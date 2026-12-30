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
