# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.0](https://github.com/jcarver989/foxfire/compare/foxfire-blocks-v0.3.0...foxfire-blocks-v0.4.0) - 2027-01-02

### Added

- *(blocks)* [**breaking**] expose full transcripts and prompt metadata to trusted clients

## [0.3.0](https://github.com/jcarver989/foxfire/releases/tag/foxfire-blocks-v0.3.0) - 2026-12-31

### Added

- *(relay)* serve the block runtime over stdio and replace the fake diff server
- *(blocks)* look up deliveries instead of resending prompts
- *(blocks)* recover pending submissions across session and transport handoffs
- *(blocks)* resume workspace sessions and expose agent delivery and transcript policy
- *(blocks)* connect a session to a relay without the UI crate
- *(blocks)* [**breaking**] accept metadata and an idempotency key on submit
- *(blocks)* list files outside Git workspaces for completion
- *(blocks)* [**breaking**] page live diffs by revision and isolate repository writes
- *(blocks)* unify embedded and remote sessions behind BlockSession
- *(blocks)* publish agent v3 state and incremental transcript changes
- *(blocks)* drive private workspace reviews with resumable pairs
- *(blocks)* retain review submissions and deliver feedback to agents
- *(blocks)* host a shared agent with transcript sync and versioned artifact access
- *(blocks)* accept empty object configuration for workspace v2
- *(blocks)* connect file selections to diffs for headless code review
- *(blocks)* host workspace status and browsing with optional Git review
- *(blocks)* load revision-pinned Git diffs and cancel superseded reads
- *(blocks)* scope file browsing and bounded reads to a directory capability
- *(blocks)* define portable workspace, file tree and diff contracts

### Fixed

- shrink review state, isolate compile tests and wait for file listings
- *(blocks)* stop republishing the agent's state for every streamed token

### Other

- remove review migration comments and preserve relay CLI help
- *(blocks)* connect review overrides over runtime WebSocket and stdio frames
- *(blocks)* drive live Git reviews directly with RepositoryEngine
- replace retired Diff crates with headless 0.11 and Foxfire review packages
- *(blocks)* validate review headers with the runtime WebSocket types
- *(import)* copy ClankerDiff client state and connection header
- import paths at the top of each file
- *(blocks)* drive reviews with an explicit phase instead of a self-messaging worker
- *(blocks)* own the review connection instead of foxfire-core
- *(artifacts)* fetch through AcpClient and keep comment threads in the host
- *(blocks)* drive sessions with intents and view inputs
- *(blocks)* hold only a Diff in ReviewDriver
- *(blocks)* share agent fixtures and drive session views while awaiting replies
- *(blocks)* wire agent updates and route native actions through BlockSession
- *(blocks)* project transcript snapshots and edits from the agent feed
- *(blocks)* run workspace and provider reviews in dedicated session workers
- *(attachments)* share size limits and open block files through WorkspaceFs
- *(blocks)* expose sorted file traversal through the file tree client
- *(runtime)* share in-memory and WebSocket RPC fixtures across crates
- *(blocks)* unify embedded and remote session updates
- *(blocks)* submit formatted reviews directly to the agent
- *(blocks)* [**breaking**] publish rich agent settings and queue through submit
- *(core)* share attachment validation and encoding with blocks
- *(blocks)* separate application sessions from portable clients
- *(artifacts)* centralize temporary storage for local agents
- *(blocks)* project synchronized ACP patches into session views
- *(blocks)* synchronize viewers with the ACP conversation replica
- *(blocks)* publish history and artifacts from the agent conversation
- *(blocks)* [**breaking**] use ACP patches in the agent and artifact contracts
- *(blocks)* exercise shared sessions and review recovery across transports
- *(core)* prepare path-safe attachment content before encoding
- align crate versions and features for the block runtime cutover
- *(blocks)* cover agent sessions, transcript sync and review delivery
- *(blocks)* run the workspace suite locally and over loopback RPC
- *(workspace)* align block runtime releases and WebSocket dependencies
- *(blocks)* exercise workspace isolation and review lifecycles in real repositories
