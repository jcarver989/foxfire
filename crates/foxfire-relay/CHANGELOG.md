# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.0](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.2.0...foxfire-relay-v0.3.0) - 2027-01-02

### Added

- *(relay)* [**breaking**] unify serving modes and simplify event flags

### Other

- *(relay)* explain the trusted-client model and launcher changes
- *(relay)* [**breaking**] report filtered activity from the agent state watch

### Changed

- [**breaking**] All clients can read full transcripts, including tool data, embedded files and prompt metadata. Restrict access to trusted clients before upgrading. Remove `--transcripts` from launchers.
- [**breaking**] Use `serve` without an agent instead of `--blocks-only`. Pass listener and workspace settings explicitly; `FOXFIRE_RELAY_*` variables are no longer read.
- [**breaking**] Use `--events` instead of `--events -`. Prompt metadata still requires `--events-message-meta KEY`. Activity snapshots omit `sessionId`, `queued` and `completedTurns`; `lastTurn.number` counts all ended turns, including cancellations and failures.

## [0.2.0](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.15...foxfire-relay-v0.2.0) - 2026-12-31

### Added

- *(relay)* serve the block runtime over stdio and replace the fake diff server
- *(relay)* opt in to prompt metadata in activity events
- *(relay)* coordinate agent lifetime, transcript access and attributed activity
- *(relay)* serve and validate workspace and agent blocks exclusively
- *(relay)* serve a managed agent alongside workspace blocks
- *(relay)* serve workspace blocks without launching an ACP agent
- [**breaking**] remove chat channels from the relay and apps

### Fixed

- *(relay)* deny direct repository actions through diff blocks

### Other

- remove review migration comments and preserve relay CLI help
- replace retired Diff crates with headless 0.11 and Foxfire review packages
- import paths at the top of each file
- *(runtime)* connect WebSockets natively and in the browser through one function
- *(testing)* read the fake agent's requests with received::<T>()
- *(relay)* delete the ACP WebSocket hub and legacy frame tests
- align crate versions and features for the block runtime cutover
- *(workspace)* align block runtime releases and WebSocket dependencies
- *(acp)* [**breaking**] move prompt enqueueing out of the chat module

## [0.1.15](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.14...foxfire-relay-v0.1.15) - 2026-12-23

### Other

- handle session replies and partial usage in Foxfire clients

## [0.1.14](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.13...foxfire-relay-v0.1.14) - 2026-12-18

### Added

- *(relay)* accept prompts without waiting for insertion ([#23](https://github.com/jcarver989/foxfire/pull/23))

## [0.1.13](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.12...foxfire-relay-v0.1.13) - 2026-12-18

### Added

- *(relay)* report session activity as JSON Lines events ([#21](https://github.com/jcarver989/foxfire/pull/21))

## [0.1.12](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.11...foxfire-relay-v0.1.12) - 2026-12-16

### Added

- *(relay)* serve all branch changes from the merge base ([#19](https://github.com/jcarver989/foxfire/pull/19))

## [0.1.11](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.10...foxfire-relay-v0.1.11) - 2026-12-15

### Added

- *(relay)* validate startup by opening an ACP session

## [0.1.10](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.9...foxfire-relay-v0.1.10) - 2026-12-08

### Other

- update Cargo.toml dependencies

## [0.1.9](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.8...foxfire-relay-v0.1.9) - 2026-12-05

### Other

- update Cargo.toml dependencies

## [0.1.8](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.7...foxfire-relay-v0.1.8) - 2026-12-03

### Other

- update Cargo.toml dependencies

## [0.1.7](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.6...foxfire-relay-v0.1.7) - 2026-12-02

### Fixed

- *(relay)* end every replay with its own replay_complete marker

## [0.1.6](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.5...foxfire-relay-v0.1.6) - 2026-12-01

### Other

- update Cargo.toml dependencies

## [0.1.5](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.4...foxfire-relay-v0.1.5) - 2026-12-01

### Other

- update Cargo.lock dependencies

## [0.1.4](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.3...foxfire-relay-v0.1.4) - 2026-12-01

### Added

- *(artifacts)* add comparison boards and threaded annotations

## [0.1.3](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.2...foxfire-relay-v0.1.3) - 2026-11-28

### Added

- *(relay)* give agents the artifact tool and forward fetches to it

### Fixed

- *(artifacts)* remove artifact file size limit

### Other

- *(relay)* chat between two session cores through the relay

## [0.1.2](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.1...foxfire-relay-v0.1.2) - 2026-11-24

### Added

- *(relay)* serve chat channels

## [0.1.1](https://github.com/jcarver989/foxfire/compare/foxfire-relay-v0.1.0...foxfire-relay-v0.1.1) - 2026-11-24

### Fixed

- *(relay)* share one live session between every client

### Other

- *(relay)* explain the live session
- *(core)* separate the session model from native I/O

## [0.1.0](https://github.com/jcarver989/foxfire/releases/tag/foxfire-relay-v0.1.0) - 2026-11-19

### Added

- *(relay)* add the command-line entry point and usage docs
- *(relay)* serve workspace status and review over ACP
- *(relay)* fan out agent requests and keep the first answer
- *(relay)* share ACP sessions over WebSockets

### Other

- *(relay)* satisfy rustfmt and Clippy
- *(release)* publish binaries to GitHub Releases with dist
- *(relay)* shorten the README
