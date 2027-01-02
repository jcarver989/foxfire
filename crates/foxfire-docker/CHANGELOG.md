# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.1](https://github.com/jcarver989/foxfire/compare/foxfire-docker-v0.2.0...foxfire-docker-v0.2.1) - 2027-01-02

### Other

- update Cargo.toml dependencies

## [0.2.0](https://github.com/jcarver989/foxfire/compare/foxfire-docker-v0.1.12...foxfire-docker-v0.2.0) - 2026-12-31

### Added

- *(docker)* launch and validate the runtime relay across suspend and resume
- [**breaking**] remove chat channels from the relay and apps

### Fixed

- *(docker)* preserve the Git index and retry failed workspace exports

### Other

- *(docker)* return the endpoint URL directly
- import paths at the top of each file
- *(docker)* include Docker Desktop CLI paths in example remotes
- align crate versions and features for the block runtime cutover

### Changed

- Rebuild warm images and replace `acp.websocket` with `runtime` in remotes. The endpoint command now requires a matching host `foxfire-relay` to validate runtime and agent readiness.

## [0.1.12](https://github.com/jcarver989/foxfire/compare/foxfire-docker-v0.1.11...foxfire-docker-v0.1.12) - 2026-12-23

### Other

- update Cargo.lock dependencies

## [0.1.11](https://github.com/jcarver989/foxfire/compare/foxfire-docker-v0.1.10...foxfire-docker-v0.1.11) - 2026-12-16

### Other

- update Cargo.lock dependencies

## [0.1.10](https://github.com/jcarver989/foxfire/compare/foxfire-docker-v0.1.9...foxfire-docker-v0.1.10) - 2026-12-15

### Other

- update Cargo.lock dependencies

## [0.1.9](https://github.com/jcarver989/foxfire/compare/foxfire-docker-v0.1.8...foxfire-docker-v0.1.9) - 2026-12-08

### Other

- update Cargo.lock dependencies

## [0.1.8](https://github.com/jcarver989/foxfire/compare/foxfire-docker-v0.1.7...foxfire-docker-v0.1.8) - 2026-12-05

### Other

- update Cargo.lock dependencies

## [0.1.7](https://github.com/jcarver989/foxfire/compare/foxfire-docker-v0.1.6...foxfire-docker-v0.1.7) - 2026-12-02

### Other

- update Cargo.lock dependencies

## [0.1.6](https://github.com/jcarver989/foxfire/compare/foxfire-docker-v0.1.5...foxfire-docker-v0.1.6) - 2026-12-01

### Other

- update Cargo.lock dependencies

## [0.1.5](https://github.com/jcarver989/foxfire/compare/foxfire-docker-v0.1.4...foxfire-docker-v0.1.5) - 2026-12-01

### Added

- *(desktop)* consolidate and edit user settings in the app

## [0.1.4](https://github.com/jcarver989/foxfire/compare/foxfire-docker-v0.1.3...foxfire-docker-v0.1.4) - 2026-12-01

### Other

- update Cargo.lock dependencies

## [0.1.3](https://github.com/jcarver989/foxfire/compare/foxfire-docker-v0.1.2...foxfire-docker-v0.1.3) - 2026-11-28

### Other

- update Cargo.lock dependencies

## [0.1.2](https://github.com/jcarver989/foxfire/compare/foxfire-docker-v0.1.1...foxfire-docker-v0.1.2) - 2026-11-24

### Other

- *(docker)* say when a thread's chat channel is deleted

## [0.1.1](https://github.com/jcarver989/foxfire/compare/foxfire-docker-v0.1.0...foxfire-docker-v0.1.1) - 2026-11-24

### Other

- update Cargo.toml dependencies

## [0.1.0](https://github.com/jcarver989/foxfire/releases/tag/foxfire-docker-v0.1.0) - 2026-11-19

### Added

- *(docker)* run Cloud workspaces on a local Docker engine
