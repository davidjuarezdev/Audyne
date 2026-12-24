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
//! - [`QobuzPlugin`]: link parsing and sign-in, browser first, email and password as the
//!   fallback (AUD-31). Its session looks up tracks and albums and plans downloads through
//!   both routes, [`LEGACY`] then [`QBZ1`] (AUD-11).
//! - [`qbz1`]: the qbz-1 decryptor, which turns the encrypted segments back into one plain
//!   FLAC file and fails when a segment is skipped, repeated or missing, or its structure
//!   or length is wrong (AUD-12).
//! - [`parse`]: lenient parsers for the Qobuz API responses the routes need (AUD-14).
//! - Test fixtures: real API responses recorded by the Phase 0 probe and redacted, plus two
//!   hand-written ones, in `tests/fixtures`. Every Qobuz story tests against them offline.
//!   See `tests/fixtures/README.md` for where they come from and how they are kept free of
//!   secrets.

mod api;
pub mod parse;
mod plugin;
pub mod qbz1;
mod routes;
mod session;
mod sign;
mod urls;
mod web_player;

pub use plugin::QobuzPlugin;
pub use routes::{LEGACY, QBZ1};
pub use session::QobuzSession;
