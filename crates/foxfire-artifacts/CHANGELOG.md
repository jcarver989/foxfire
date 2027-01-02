# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.1](https://github.com/jcarver989/foxfire/compare/foxfire-artifacts-v0.2.0...foxfire-artifacts-v0.2.1) - 2027-01-02

### Other

- updated the following local packages: foxfire-acp

## [0.2.0](https://github.com/jcarver989/foxfire/compare/foxfire-artifacts-v0.1.10...foxfire-artifacts-v0.2.0) - 2026-12-31

### Added

- *(acp)* expose conversation edits and fetch verified artifact versions without caching

### Other

- *(artifacts)* replace the store trait with TmpDir
- *(artifacts)* fetch through AcpClient and keep comment threads in the host
- *(artifacts)* [**breaking**] remove ArtifactLoader
- *(testing)* read the fake agent's requests with received::<T>()
- *(artifacts)* centralize temporary storage for local agents
- align crate versions and features for the block runtime cutover

## [0.1.10](https://github.com/jcarver989/foxfire/compare/foxfire-artifacts-v0.1.9...foxfire-artifacts-v0.1.10) - 2026-12-23

### Other

- update Cargo.toml dependencies

## [0.1.9](https://github.com/jcarver989/foxfire/compare/foxfire-artifacts-v0.1.8...foxfire-artifacts-v0.1.9) - 2026-12-18

### Other

- updated the following local packages: foxfire-acp

## [0.1.8](https://github.com/jcarver989/foxfire/compare/foxfire-artifacts-v0.1.7...foxfire-artifacts-v0.1.8) - 2026-12-16

### Other

- updated the following local packages: foxfire-acp

## [0.1.7](https://github.com/jcarver989/foxfire/compare/foxfire-artifacts-v0.1.6...foxfire-artifacts-v0.1.7) - 2026-12-15

### Other

- updated the following local packages: foxfire-acp

## [0.1.6](https://github.com/jcarver989/foxfire/compare/foxfire-artifacts-v0.1.5...foxfire-artifacts-v0.1.6) - 2026-12-08

### Added

- *(core)* connect to v1 agents and surface sign-in requirements

## [0.1.5](https://github.com/jcarver989/foxfire/compare/foxfire-artifacts-v0.1.4...foxfire-artifacts-v0.1.5) - 2026-12-05

### Other

- updated the following local packages: foxfire-acp

## [0.1.4](https://github.com/jcarver989/foxfire/compare/foxfire-artifacts-v0.1.3...foxfire-artifacts-v0.1.4) - 2026-12-03

### Other

- updated the following local packages: foxfire-acp

## [0.1.3](https://github.com/jcarver989/foxfire/compare/foxfire-artifacts-v0.1.2...foxfire-artifacts-v0.1.3) - 2026-12-02

### Other

- update Cargo.toml dependencies

## [0.1.2](https://github.com/jcarver989/foxfire/compare/foxfire-artifacts-v0.1.1...foxfire-artifacts-v0.1.2) - 2026-12-01

### Fixed

- *(artifacts)* always report unanswered comments from submit_artifact

## [0.1.1](https://github.com/jcarver989/foxfire/compare/foxfire-artifacts-v0.1.0...foxfire-artifacts-v0.1.1) - 2026-12-01

### Added

- *(artifacts)* add comparison boards and threaded annotations

## [0.1.0](https://github.com/jcarver989/foxfire/releases/tag/foxfire-artifacts-v0.1.0) - 2026-11-28

### Added

- *(artifacts)* serve, fetch and keep what agents show inline

### Fixed

- *(artifacts)* remove artifact file size limit

### Other

- *(release)* publish foxfire-artifacts and keep the UI and chat crates private
