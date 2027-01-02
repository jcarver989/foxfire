# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.0](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.2.0...foxfire-acp-v0.3.0) - 2027-01-02

### Other

- *(acp)* [**breaking**] remove transcript redaction from conversation patches

## [0.2.0](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.1.14...foxfire-acp-v0.2.0) - 2026-12-31

### Added

- *(acp)* bound transcript items by type and add shared composer controls
- *(acp)* expose prompt and turn data and bound shared transcript items
- *(acp)* support revision-checked streaming and shared conversation patches
- *(acp)* expose conversation edits and fetch verified artifact versions without caching

### Other

- *(acp)* remove pass-through helpers and redundant tests
- import paths at the top of each file
- *(acp)* merge the client session suites and drop TestPeer's locks
- *(acp)* return a typed error for an unknown reasoning effort
- *(artifacts)* fetch through AcpClient and keep comment threads in the host
- *(acp)* return errors from client and transport tests
- *(testing)* read the fake agent's requests with received::<T>()
- *(acp)* [**breaking**] remove the browser ACP transport
- *(acp)* [**breaking**] remove unused option ids, prompt enqueueing and exit reporting
- *(acp)* move wire type tests out of src
- *(core)* track transcript revisions and local notices in each session view
- *(acp)* centralize config choice conversion and reasoning lookups
- *(ui)* drive desktop and browser threads through BlockSession
- *(core)* separate shared session state from native metadata
- *(acp)* share rich session settings with portable clients
- *(acp)* expose the conversation reducer with the protocol feature
- *(core)* separate session execution from incremental view updates
- *(core)* prepare path-safe attachment content before encoding
- *(core)* preserve typed form and review answers through submission
- *(acp)* remove Foxfire relay metadata and workspace extensions
- align crate versions and features for the block runtime cutover
- *(cli)* exercise shared agent turns and workspace access after agent exit
- *(acp)* share agent process management and portable status and elicitation types
- *(acp)* index conversation changes by revision
- [**breaking**] remove relay chat from foxfire-acp and foxfire-core
- *(acp)* [**breaking**] move prompt enqueueing out of the chat module

## [0.1.14](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.1.13...foxfire-acp-v0.1.14) - 2026-12-23

### Added

- *(core)* sync conversation changes and route replies by request
- *(acp)* expose raw tool output through ToolCall::raw_output

### Fixed

- *(acp)* preserve token counts across partial usage updates

### Other

- address Clippy diagnostics in request handlers and patch tests

## [0.1.13](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.1.12...foxfire-acp-v0.1.13) - 2026-12-18

### Added

- *(relay)* accept prompts without waiting for insertion ([#23](https://github.com/jcarver989/foxfire/pull/23))

## [0.1.12](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.1.11...foxfire-acp-v0.1.12) - 2026-12-16

### Other

- update Cargo.toml dependencies

## [0.1.11](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.1.10...foxfire-acp-v0.1.11) - 2026-12-15

### Fixed

- *(acp)* time out stalled WebSocket handshakes on native and web

### Other

- *(deps)* bump gloo-net from 0.7.0 to 0.8.0 ([#265](https://github.com/jcarver989/foxfire/pull/265))

## [0.1.10](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.1.9...foxfire-acp-v0.1.10) - 2026-12-08

### Added

- *(core)* connect to v1 agents and surface sign-in requirements
- *(acp)* translate v1 agents for v2 clients

## [0.1.9](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.1.8...foxfire-acp-v0.1.9) - 2026-12-05

### Other

- update Cargo.toml dependencies

## [0.1.8](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.1.7...foxfire-acp-v0.1.8) - 2026-12-03

### Fixed

- *(acp)* mark WebSocket header values as sensitive

## [0.1.7](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.1.6...foxfire-acp-v0.1.7) - 2026-12-02

### Added

- offer the agent's prompt suggestions under an empty composer
- *(core)* invoke agent skills with skill references

### Fixed

- *(relay)* end every replay with its own replay_complete marker

### Other

- *(acp)* let the fake agent hang up mid-conversation
- *(acp)* link sub-agents to tool calls through session references
- keep futures under Clippy's size limit after the upgrade
- *(deps)* upgrade agent-client-protocol crates to 5.6.1

## [0.1.6](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.1.5...foxfire-acp-v0.1.6) - 2026-12-01

### Other

- update Cargo.toml dependencies

## [0.1.5](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.1.4...foxfire-acp-v0.1.5) - 2026-12-01

### Added

- *(artifacts)* add comparison boards and threaded annotations

## [0.1.4](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.1.3...foxfire-acp-v0.1.4) - 2026-11-28

### Added

- *(acp)* announce artifacts and let clients fetch their content
- *(acp)* expose agent-reported tool kinds
- *(acp)* connect browser clients over WebSocket
- *(acp)* identify what people quote around a session

### Other

- *(acp)* let fake agents call the MCP tools a session was given
- *(acp)* describe a WebSocket with one Endpoint type
- *(acp)* serve a chat channel from the fake agent

## [0.1.3](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.1.2...foxfire-acp-v0.1.3) - 2026-11-24

### Added

- *(acp)* add the chat extension

### Other

- *(acp)* record every extension message the fake agent receives

## [0.1.2](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.1.1...foxfire-acp-v0.1.2) - 2026-11-24

### Fixed

- *(acp)* preserve session cost across partial usage updates

### Other

- *(acp)* let the fake agent hold session/close
- *(core)* separate the session model from native I/O

## [0.1.1](https://github.com/jcarver989/foxfire/compare/foxfire-acp-v0.1.0...foxfire-acp-v0.1.1) - 2026-11-19

### Fixed

- *(core)* dismiss questions the agent withdraws

### Other

- *(testing)* share the ACP test runtime
