# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.0](https://github.com/jcarver989/foxfire/compare/foxfire-v0.2.0...foxfire-v0.3.0) - 2027-01-02

### Added

- *(relay)* [**breaking**] unify serving modes and simplify event flags

### Other

- *(relay)* explain the trusted-client model and launcher changes
- *(relay)* [**breaking**] report filtered activity from the agent state watch

### Changed

- [**breaking**] Pass `--runtime URL` explicitly to `attach`, `api` and `block`. The client no longer reads the endpoint from the environment.

## [0.2.0](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.15...foxfire-v0.2.0) - 2026-12-31

### Added

- *(blocks)* recover pending submissions across session and transport handoffs
- *(cli)* attach the TUI to an existing block runtime
- *(cli)* discover block APIs and automate remote instances

### Other

- condense the completion token and CLI tests
- *(cli)* replace string errors with an enum
- *(runtime)* connect WebSockets natively and in the browser through one function
- *(runtime)* share in-memory and WebSocket RPC fixtures across crates
- *(blocks)* [**breaking**] use ACP patches in the agent and artifact contracts
- align crate versions and features for the block runtime cutover
- *(cli)* exercise shared agent turns and workspace access after agent exit
- *(workspace)* align block runtime releases and WebSocket dependencies

## [0.1.15](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.14...foxfire-v0.1.15) - 2026-12-23

### Other

- update Cargo.lock dependencies

## [0.1.14](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.13...foxfire-v0.1.14) - 2026-12-18

### Other

- updated the following local packages: foxfire-tui

## [0.1.13](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.12...foxfire-v0.1.13) - 2026-12-16

### Other

- update Cargo.toml dependencies

## [0.1.12](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.11...foxfire-v0.1.12) - 2026-12-15

### Other

- update Cargo.toml dependencies

## [0.1.11](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.10...foxfire-v0.1.11) - 2026-12-08

### Other

- update Cargo.lock dependencies

## [0.1.10](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.9...foxfire-v0.1.10) - 2026-12-05

### Other

- update Cargo.toml dependencies

## [0.1.9](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.8...foxfire-v0.1.9) - 2026-12-03

### Other

- update Cargo.lock dependencies

## [0.1.8](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.7...foxfire-v0.1.8) - 2026-12-02

### Other

- update Cargo.toml dependencies

## [0.1.7](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.6...foxfire-v0.1.7) - 2026-12-01

### Other

- update Cargo.toml dependencies

## [0.1.6](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.5...foxfire-v0.1.6) - 2026-12-01

### Other

- update Cargo.lock dependencies

## [0.1.5](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.4...foxfire-v0.1.5) - 2026-12-01

### Other

- update Cargo.toml dependencies

## [0.1.4](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.3...foxfire-v0.1.4) - 2026-11-28

### Other

- update Cargo.toml dependencies

## [0.1.3](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.2...foxfire-v0.1.3) - 2026-11-24

### Other

- updated the following local packages: foxfire-tui

## [0.1.2](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.1...foxfire-v0.1.2) - 2026-11-24

### Other

- update Cargo.toml dependencies

## [0.1.1](https://github.com/jcarver989/foxfire/compare/foxfire-v0.1.0...foxfire-v0.1.1) - 2026-11-19

### Other

- *(release)* publish binaries to GitHub Releases with dist
