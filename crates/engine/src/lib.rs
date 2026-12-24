//! Audyne's host core: the host's half of the plugin contract.
//!
//! A plugin describes how to download a track as a
//! [`DownloadPlan`](audyne_plugin_api::DownloadPlan). This crate carries the plan out:
//!
//! - [`ReqwestClient`] sends the plugin's API calls (as the contract's
//!   [`HttpClient`](audyne_plugin_api::HttpClient)) and fetches media bytes (as a
//!   [`MediaFetcher`]), with at most a few requests in flight per service.
//! - [`download_track`] tries the session's routes in order, fetches the bytes, feeds them
//!   through the plan's decryptor and writes the result to a [`Sink`]. It moves to the next
//!   route only when the error says another route could help.
//! - [`FileSink`] saves the track under a temporary `.part` name and renames it only when
//!   the download is complete; [`download_to_file`] puts the two together.
//!
//! The design is in `docs/design/download-runner.md`.

mod fetch;
mod file;
mod http;
mod runner;

pub use fetch::{MediaBody, MediaFetcher, Sink};
pub use file::{FileSink, download_to_file, part_path};
pub use http::{ClientConfig, ReqwestClient};
pub use runner::{Attempt, DownloadError, Downloaded, MAX_SEGMENT_BYTES, download_track};
