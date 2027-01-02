# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.1](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.2.0...foxfire-desktop-v0.2.1) - 2027-01-02

### Other

- update Cargo.toml dependencies

## [0.2.0](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.1.14...foxfire-desktop-v0.2.0) - 2026-12-31

### Added

- *(desktop)* connect workspace threads through the block runtime
- [**breaking**] remove chat channels from the relay and apps

### Fixed

- *(desktop)* import std::env on every platform
- *(desktop)* free a thread's signals and effects when it stops
- *(desktop)* coalesce concurrent ACP session listings per profile

### Other

- *(desktop)* use Foxfire review state and graphical components
- replace retired Diff crates with headless 0.11 and Foxfire review packages
- *(desktop)* remove redundant tests and fix a history race
- *(desktop)* remove wrappers and duplicate key bindings
- *(remote)* use one capability check and one lookup for commands
- import paths at the top of each file
- *(desktop)* move the harness out of src and return errors from tests
- *(ui)* [**breaking**] merge foxfire-shell into foxfire-ui
- report attachment failures with typed errors
- *(desktop)* return errors from desktop tests
- *(desktop)* share the search modal and simplify agent listings
- *(desktop)* exercise WebSocket agent reviews through the desktop harness
- *(desktop)* track cached and in-flight session listings in one table
- *(desktop)* reuse variable expansion and temporary directories
- *(ui)* drive desktop and browser threads through BlockSession
- align crate versions and features for the block runtime cutover
- *(acp)* share agent process management and portable status and elicitation types

## [0.1.14](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.1.13...foxfire-desktop-v0.1.14) - 2026-12-23

### Other

- drive Rouge test clocks with Stage and explicit frame advances
- adopt published Diff and Rouge releases and handle incoming files
- handle session replies and partial usage in Foxfire clients

## [0.1.13](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.1.12...foxfire-desktop-v0.1.13) - 2026-12-18

### Other

- updated the following local packages: foxfire-acp, foxfire-artifacts, foxfire-core

## [0.1.12](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.1.11...foxfire-desktop-v0.1.12) - 2026-12-16

### Other

- update Cargo.toml dependencies

## [0.1.11](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.1.10...foxfire-desktop-v0.1.11) - 2026-12-15

### Other

- *(deps)* upgrade to Rouge 0.13

## [0.1.10](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.1.9...foxfire-desktop-v0.1.10) - 2026-12-08

### Added

- *(desktop)* discover Antigravity on PATH
- *(desktop)* offer agent sign-in in the transcript

### Other

- *(deps)* upgrade Rouge and Diff crates

## [0.1.9](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.1.8...foxfire-desktop-v0.1.9) - 2026-12-05

### Other

- *(deps)* upgrade Rouge and Diff crates

## [0.1.8](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.1.7...foxfire-desktop-v0.1.8) - 2026-12-03

### Other

- use foxfire-remote in place of clankerdiff-remote

## [0.1.7](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.1.6...foxfire-desktop-v0.1.7) - 2026-12-02

### Added

- offer the agent's prompt suggestions under an empty composer
- *(ui)* lead speed options with an icon

### Other

- *(acp)* link sub-agents to tool calls through session references
- keep futures under Clippy's size limit after the upgrade

## [0.1.6](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.1.5...foxfire-desktop-v0.1.6) - 2026-12-01

### Fixed

- *(desktop)* satisfy the design-token style check
- *(desktop)* adopt the login shell environment for macOS app launches

### Other

- *(release)* name each product's release and publish it complete

## [0.1.5](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.1.4...foxfire-desktop-v0.1.5) - 2026-12-01

### Added

- *(desktop)* consolidate and edit user settings in the app

## [0.1.4](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.1.3...foxfire-desktop-v0.1.4) - 2026-12-01

### Added

- *(desktop)* edit remote connections in the app
- *(desktop)* reveal six-dot sidebar grips on hover
- *(desktop)* support reordering sidebar projects and threads

### Fixed

- *(desktop)* use the login shell PATH for macOS app launches

### Other

- *(release)* publish signed and notarized macOS disk images
- *(desktop)* cover remotes editing and login shell discovery
- *(desktop)* focus the sidebar reorder grip by its list item role

## [0.1.3](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.1.2...foxfire-desktop-v0.1.3) - 2026-11-28

### Added

- *(desktop)* give agents run on this machine the artifact tool
- *(ui)* fold transcript tool activity by turn
- *(ui)* manage hosted inventory independently of open workspaces
- *(ui)* reconnect dropped sessions without losing their transcript
- *(core)* run ACP sessions on native and browser hosts
- *(ui)* say why a session could not be opened
- *(desktop)* open the side room beside a thread
- *(ui)* add a side room for the people in a thread
- *(desktop)* introduce the user to the agents they connect to

### Other

- *(desktop)* lay out at the same interface size on every platform
- *(desktop)* start the footer reflow test from a one-line footer
- *(acp)* let fake agents call the MCP tools a session was given
- *(ui)* separate transcript fold rules from rendering
- *(shell)* share Foxfire’s workspace across desktop and hosted clients
- *(ui)* share the session driver
- *(desktop)* hold the paused clock while a connection is accepted
- *(acp)* describe a WebSocket with one Endpoint type
- *(ui)* size a side panel with PanelWidth

## [0.1.2](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.1.1...foxfire-desktop-v0.1.2) - 2026-11-24

### Other

- updated the following local packages: foxfire-acp, foxfire-core

## [0.1.1](https://github.com/jcarver989/foxfire/compare/foxfire-desktop-v0.1.0...foxfire-desktop-v0.1.1) - 2026-11-24

### Added

- *(ui)* shorten the cell meter to five cells
- *(ui)* show context usage and session cost in the composer
- *(branding)* add the jade desktop icon and browser favicon
- *(mobile)* share the hosted demo across web, iOS, and Android

### Fixed

- *(ui)* wrap the composer footer instead of squeezing its controls
- *(desktop)* bound remote WebSocket startup and trace connection stages

### Other

- *(ui)* extract shared Rouge shell and conversation views
- *(core)* separate the session model from native I/O

## [0.1.0](https://github.com/jcarver989/foxfire/releases/tag/foxfire-desktop-v0.1.0) - 2026-11-19

### Added

- *(desktop)* lay the app out on the Rouge 0.2 design system
- *(desktop)* offer past sessions from a new thread's composer

### Other

- *(desktop)* make the layout tests hold at Linux's interface size
- *(release)* publish binaries to GitHub Releases with dist
- Merge pull request #1 from jcarver989/chore/prepare-crates-io-release
- *(desktop)* [**breaking**] adopt Foxfire branding and configuration
- point the crates at the foxfire repository
- rename desktop to foxfire-desktop
- import desktop from aether with its history
