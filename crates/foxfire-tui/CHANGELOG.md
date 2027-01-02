# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.1](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.2.0...foxfire-tui-v0.2.1) - 2027-01-02

### Other

- update Cargo.toml dependencies

## [0.2.0](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.15...foxfire-tui-v0.2.0) - 2026-12-31

### Added

- *(core)* project commands, suggestions and queued prompts as one value
- *(core)* project agent controls, prompt metadata and delivery outcomes
- *(blocks)* list files outside Git workspaces for completion
- *(tui)* drive local and remote workspaces through BlockSession

### Fixed

- shrink review state, isolate compile tests and wait for file listings
- *(tui)* keep wrapped mentions highlighted on every row
- *(tui)* fetch the first session preview once
- *(tui)* accept spaces in a form's text field
- *(tui)* keep the settings menu's selection when the agent updates its options

### Other

- remove review migration comments and preserve relay CLI help
- distinguish desktop review from terminal rendering
- *(tui)* remove full-screen routing and draw overlays over the conversation
- *(tui)* cancel unsupported artifact reviews instead of opening a Markdown editor
- *(tui)* remove interactive Git review and retain inline patch coverage
- *(tui)* retire the Git review shortcut and ignore legacy bindings
- *(tui)* use Foxfire themes, pickers and transcript rendering
- replace retired Diff crates with headless 0.11 and Foxfire review packages
- use Cargo’s compiler for UI fixtures and wait for workspace files
- *(tui)* remove tests covered elsewhere
- *(tui)* remove pass-through wrappers
- *(tui)* reuse foxfire-acp's event builders
- *(tui)* merge overlapping cases into tables
- *(tui)* build plan and queued prompt lines once per frame
- *(tui)* report browser and clipboard failures with PlatformError
- *(tui)* back filterable lists with clankerdiff's PickerState
- *(tui)* give pending questions one owner
- *(tui)* merge overlapping cases and return errors
- *(tui)* cover the branch shown after a local workspace move
- *(tui)* simplify rendering, modals and list views
- *(tui)* drive the app through SessionView and crossterm events
- *(testing)* read the fake agent's requests with received::<T>()
- *(tui)* reuse settings fixtures for models, themes and authentication
- *(tui)* consolidate status line configuration cases
- *(tui)* run the application and test harness on BlockSession
- *(core)* preserve typed form and review answers through submission
- align crate versions and features for the block runtime cutover
- *(acp)* share agent process management and portable status and elicitation types

## [0.1.15](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.14...foxfire-tui-v0.1.15) - 2026-12-23

### Other

- distinguish drawer selection from toolbar focus and click before reconnect
- address Clippy diagnostics in request handlers and patch tests
- handle session replies and partial usage in Foxfire clients

## [0.1.14](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.13...foxfire-tui-v0.1.14) - 2026-12-18

### Other

- updated the following local packages: foxfire-acp, foxfire-core

## [0.1.13](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.12...foxfire-tui-v0.1.13) - 2026-12-16

### Other

- update Cargo.toml dependencies

## [0.1.12](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.11...foxfire-tui-v0.1.12) - 2026-12-15

### Other

- update Cargo.toml dependencies

## [0.1.11](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.10...foxfire-tui-v0.1.11) - 2026-12-08

### Added

- *(tui)* prompt for agent sign-in before opening a session

## [0.1.10](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.9...foxfire-tui-v0.1.10) - 2026-12-05

### Other

- update Cargo.toml dependencies

## [0.1.9](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.8...foxfire-tui-v0.1.9) - 2026-12-03

### Other

- updated the following local packages: foxfire-acp, foxfire-core

## [0.1.8](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.7...foxfire-tui-v0.1.8) - 2026-12-02

### Added

- *(core)* invoke agent skills with skill references

### Other

- *(acp)* link sub-agents to tool calls through session references
- *(deps)* upgrade agent-client-protocol crates to 5.6.1

## [0.1.7](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.6...foxfire-tui-v0.1.7) - 2026-12-01

### Other

- update Cargo.toml dependencies

## [0.1.6](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.5...foxfire-tui-v0.1.6) - 2026-12-01

### Added

- *(settings)* introduce shared sectioned settings storage

## [0.1.5](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.4...foxfire-tui-v0.1.5) - 2026-12-01

### Added

- *(artifacts)* add comparison boards and threaded annotations

## [0.1.4](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.3...foxfire-tui-v0.1.4) - 2026-11-28

### Added

- *(tui)* name artifacts in the transcript
- *(core)* load artifact content when a renderer asks for it
- *(core)* take part in a session's chat channel

## [0.1.3](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.2...foxfire-tui-v0.1.3) - 2026-11-24

### Other

- updated the following local packages: foxfire-acp, foxfire-core

## [0.1.2](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.1...foxfire-tui-v0.1.2) - 2026-11-24

### Other

- *(core)* separate the session model from native I/O

## [0.1.1](https://github.com/jcarver989/foxfire/compare/foxfire-tui-v0.1.0...foxfire-tui-v0.1.1) - 2026-11-19

### Other

- update Cargo.toml dependencies
