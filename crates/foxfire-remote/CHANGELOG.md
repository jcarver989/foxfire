# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0](https://github.com/jcarver989/foxfire/compare/foxfire-remote-v0.1.0...foxfire-remote-v0.2.0) - 2026-12-31

### Added

- *(relay)* serve the block runtime over stdio and replace the fake diff server
- *(remote)* distinguish runtime endpoints from external ACP commands

### Other

- *(remote)* use one capability check and one lookup for commands
- import paths at the top of each file
- *(core)* return errors and move the JSON file tests out of src
- *(remote)* drop the unused remotes file loader
- *(desktop)* reuse variable expansion and temporary directories
- align crate versions and features for the block runtime cutover

### Changed

- Moved from `clankerdiff-remote` in the Diff repository and renamed to `foxfire-remote`.
