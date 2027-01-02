# Foxfire

A terminal client for AI coding agents that speak the [Agent Client Protocol](https://agentclientprotocol.com/) (ACP) v2.

```bash
cargo install foxfire
foxfire                      # launches the default agent ("aether acp")
foxfire --agent "my-agent"   # launches any ACP agent that speaks stdio
```

This crate is the `foxfire` binary. The terminal UI lives in [`foxfire-tui`](https://crates.io/crates/foxfire-tui), where you'll find keybindings, settings, and the API for embedding it. See the [repository](https://github.com/jcarver989/foxfire) for the other Foxfire crates.

## Attach to a runtime

To use the TUI with an existing workspace and agent, start `foxfire-relay serve --cwd . -- aether acp` in another terminal and run:

```bash
foxfire attach --runtime ws://127.0.0.1:7777/blocks/v1
```

`foxfire attach` uses the usual UI settings and `--log-dir`. It opens a fresh view of the shared session without starting a local agent. Only admit trusted clients to the relay: all can read the full transcript, including tool inputs and outputs, embedded files and prompt metadata, and respond to permission requests. Plain `foxfire` still launches a local agent.

## Remote blocks

`foxfire api` and `foxfire block` connect to an existing runtime. Each invocation opens a nonresumable session, so use runtime-lifetime blocks to share state across commands. Start a workspace relay in another terminal with `foxfire-relay serve --cwd .`. Omitting the agent command serves only workspace blocks. Then run:

```bash
url=ws://127.0.0.1:7777/blocks/v1
foxfire --runtime "$url" api list --json
foxfire --runtime "$url" api describe foxfire.file_tree.select --json
foxfire --runtime "$url" block ensure workspace foxfire.workspace '{}' --json
foxfire --runtime "$url" block list --json
tree=$(foxfire --runtime "$url" block create foxfire.file_tree '{}' --json | jq -r .id)
foxfire --runtime "$url" block call "$tree" select '{"path":"src/main.rs"}'
foxfire --runtime "$url" block state "$tree"
foxfire --runtime "$url" block watch "$tree" --event foxfire.files.file_selected --json
# After stopping the watch:
foxfire --runtime "$url" block close "$tree"
```

Connect over a trusted network or through an authenticated proxy; the relay does not authenticate clients.

`api list` returns the authorized catalog. `api describe` accepts a block type, a fully qualified method, or an event name. Calls use the short method name and are validated by the host. Pass `-` instead of JSON to read configuration or arguments from stdin, for example `foxfire --runtime "$url" block call "$tree" list - < args.json`.

`create` and `ensure` look up only the requested block type and use its advertised version and runtime ownership, so other processes can use the returned ID. `ensure` reuses the instance for a key. Results go to stdout as JSON (`--json` makes them compact); failures go to stderr and return a nonzero status.

Watches always stream JSON Lines. A state watch starts with the current snapshot; an event watch prints only new events. Ctrl-C unsubscribes without closing the block, or requests cancellation of an in-flight call.

## License

MIT
