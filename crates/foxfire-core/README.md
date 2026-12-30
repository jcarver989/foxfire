# foxfire-core

The UI-agnostic core of the Foxfire [Agent Client Protocol](https://agentclientprotocol.com/) (ACP) clients. [`foxfire-tui`](https://crates.io/crates/foxfire-tui) and the Foxfire desktop app both build on it, so they share one implementation of session behaviour and only render it differently.

## Key Types

- **`connection::Connection`** / **`connection::Session`**: connect to an ACP agent and open a session
- **`session_core::SessionView`**: one front end's view of a session (conversation, queued prompts, elicitations, git review). It turns `ViewInput`s and user actions into `Effect`s for the front end, including each `Intent` it asks the session's owner to carry out
- **`session_core::AgentSession`**: the owner of an agent's session. It interprets the agent's events and decides which `AgentCommand`s to run
- **`session_core::SessionViewConfig`**: the initial session model and identity for an application view, without an ACP handshake
- **`runtime::SessionRuntime`**: runs the `AgentCommand`s of an `AgentSession` and returns the agent's events and their results as `AgentInput`
- **`composer`**: attachments, `@` file completion, prompt history, and prompt search
- **`elicitation`**: permission requests and form elicitations
- **`aether`**: Aether's ACP extensions, the only place clients read them from

## Feature Flags

| Feature | Description | Default |
|---------|-------------|---------|
| `testing` | In-memory fakes and builders (`TestWorkspace`, `SessionCoreConfigBuilder`) for host integration tests | No |

## License

MIT
