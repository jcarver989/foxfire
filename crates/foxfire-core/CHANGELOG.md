# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.1](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.2.0...foxfire-core-v0.2.1) - 2027-01-02

### Other

- updated the following local packages: foxfire-acp

## [0.2.0](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.15...foxfire-core-v0.2.0) - 2026-12-31

### Added

- *(core)* project commands, suggestions and queued prompts as one value
- *(core)* project agent controls, prompt metadata and delivery outcomes
- *(core)* let a prompt carry metadata and its idempotency key
- *(core)* share the rules for mentions and suspicious links
- *(core)* support concurrent questions in live agent sessions

### Fixed

- Remove the unused `foxfire-remote` development dependency so `foxfire-core` can be published independently.

### Other

- remove review migration comments and preserve relay CLI help
- *(core)* consume portable review state and simplify the Git test backend
- replace retired Diff crates with headless 0.11 and Foxfire review packages
- condense the completion token and CLI tests
- *(acp)* remove pass-through helpers and redundant tests
- import paths at the top of each file
- *(core)* return errors and move the JSON file tests out of src
- *(blocks)* own the review connection instead of foxfire-core
- report attachment failures with typed errors
- *(artifacts)* fetch through AcpClient and keep comment threads in the host
- *(blocks)* hold only a Diff in ReviewDriver
- *(core)* test AgentSession and SessionView separately
- *(core)* [**breaking**] run only agent commands in the session runtime
- *(core)* [**breaking**] split SessionCore into AgentSession and SessionView
- *(core)* extract a reusable Git review provider and disconnected replies
- *(core)* track transcript revisions and local notices in each session view
- *(attachments)* share size limits and open block files through WorkspaceFs
- *(acp)* centralize config choice conversion and reasoning lookups
- *(tui)* run the application and test harness on BlockSession
- *(blocks)* unify embedded and remote session updates
- *(core)* separate shared session state from native metadata
- *(core)* share attachment validation and encoding with blocks
- *(acp)* share rich session settings with portable clients
- *(blocks)* project synchronized ACP patches into session views
- *(core)* separate session execution from incremental view updates
- *(core)* retire the relay diff bridge and use direct review fixtures
- *(core)* prepare path-safe attachment content before encoding
- *(core)* preserve typed form and review answers through submission
- *(acp)* remove Foxfire relay metadata and workspace extensions
- align crate versions and features for the block runtime cutover
- *(acp)* share agent process management and portable status and elicitation types
- [**breaking**] remove relay chat from foxfire-acp and foxfire-core

## [0.1.15](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.14...foxfire-core-v0.1.15) - 2026-12-23

### Added

- *(core)* sync conversation changes and route replies by request
- *(core)* recognize # and ! as conversation completion triggers

### Other

- address Clippy diagnostics in request handlers and patch tests

## [0.1.14](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.13...foxfire-core-v0.1.14) - 2026-12-18

### Other

- updated the following local packages: foxfire-acp, foxfire-artifacts

## [0.1.13](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.12...foxfire-core-v0.1.13) - 2026-12-16

### Added

- *(relay)* serve all branch changes from the merge base ([#19](https://github.com/jcarver989/foxfire/pull/19))

## [0.1.12](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.11...foxfire-core-v0.1.12) - 2026-12-15

### Added

- complete commands after a slash anywhere in the agent session prompt ([#299](https://github.com/jcarver989/foxfire/pull/299))
- attach files to agent session prompts ([#305](https://github.com/jcarver989/foxfire/pull/305))

## [0.1.11](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.10...foxfire-core-v0.1.11) - 2026-12-08

### Added

- *(core)* connect to v1 agents and surface sign-in requirements

## [0.1.10](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.9...foxfire-core-v0.1.10) - 2026-12-05

### Other

- update Cargo.toml dependencies

## [0.1.9](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.8...foxfire-core-v0.1.9) - 2026-12-03

### Other

- use foxfire-remote in place of clankerdiff-remote

## [0.1.8](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.7...foxfire-core-v0.1.8) - 2026-12-02

### Added

- *(core)* start new sessions with the previous selections in one step
- offer the agent's prompt suggestions under an empty composer
- *(core)* invoke agent skills with skill references
- *(core)* send prompts with idempotency keys and keep interrupted ones

### Other

- *(deps)* upgrade clankerdiff crates to 0.10.9
- keep futures under Clippy's size limit after the upgrade
- *(deps)* upgrade agent-client-protocol crates to 5.6.1

## [0.1.7](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.6...foxfire-core-v0.1.7) - 2026-12-01

### Other

- update Cargo.toml dependencies

## [0.1.6](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.5...foxfire-core-v0.1.6) - 2026-12-01

### Added

- *(settings)* introduce shared sectioned settings storage

## [0.1.5](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.4...foxfire-core-v0.1.5) - 2026-12-01

### Added

- *(artifacts)* add comparison boards and threaded annotations

### Fixed

- *(core)* preserve symlinks when replacing files atomically

## [0.1.4](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.3...foxfire-core-v0.1.4) - 2026-11-28

### Added

- *(core)* load artifact content when a renderer asks for it
- *(acp)* announce artifacts and let clients fetch their content
- *(core)* run ACP sessions on native and browser hosts
- *(core)* take part in a session's chat channel

### Fixed

- *(chat)* keep background posts unread and preserve disconnected drafts

### Other

- *(acp)* let fake agents call the MCP tools a session was given
- *(core)* share LiveSession with other crates' tests

## [0.1.3](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.2...foxfire-core-v0.1.3) - 2026-11-24

### Added

- *(acp)* add the chat extension

## [0.1.2](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.1...foxfire-core-v0.1.2) - 2026-11-24

### Added

- *(core)* format reported session costs for display

### Fixed

- *(core)* keep the replay when a new session rejoins the current one

### Other

- *(core)* separate the session model from native I/O

## [0.1.1](https://github.com/jcarver989/foxfire/compare/foxfire-core-v0.1.0...foxfire-core-v0.1.1) - 2026-11-19

### Added

- *(relay)* serve workspace status and review over ACP

### Fixed

- *(core)* dismiss questions the agent withdraws

### Other

- *(release)* publish binaries to GitHub Releases with dist
- *(testing)* share the ACP test runtime
- Merge pull request #1 from jcarver989/chore/prepare-crates-io-release
