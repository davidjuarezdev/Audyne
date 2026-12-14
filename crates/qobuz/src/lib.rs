//! The Qobuz service plugin for Audyne.
//!
//! This crate will implement the plugin contract from `audyne-plugin-api`
//! (`docs/design/plugin-contract.md`) for Qobuz, with two routes tried in order:
//!
//! 1. **legacy**: a signed `track/getFileUrl` call that returns one plain FLAC file.
//! 2. **qbz-1**: `session/start` + `file/url`, which return encrypted CMAF segments
//!    (ADR 0004).
//!
//! For now it holds only the test fixtures: real API responses recorded by the Phase 0
//! probe and redacted, in `tests/fixtures`. Every later Qobuz story tests against them
//! offline. See `tests/fixtures/README.md` for where they come from and how they are kept
//! free of secrets.
