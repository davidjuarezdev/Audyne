//! The Qobuz service plugin for Audyne.
//!
//! This crate will implement the plugin contract from `audyne-plugin-api`
//! (`docs/design/plugin-contract.md`) for Qobuz, with two routes tried in order:
//!
//! 1. **legacy**: a signed `track/getFileUrl` call that returns one plain FLAC file.
//! 2. **qbz-1**: `session/start` + `file/url`, which return encrypted CMAF segments
//!    (ADR 0004).
//!
//! So far it has:
//!
//! - [`parse`]: lenient parsers for the Qobuz API responses the routes need (AUD-14).
//! - Test fixtures: real API responses recorded by the Phase 0 probe and redacted, plus two
//!   hand-written ones, in `tests/fixtures`. Every Qobuz story tests against them offline.
//!   See `tests/fixtures/README.md` for where they come from and how they are kept free of
//!   secrets.

pub mod parse;
