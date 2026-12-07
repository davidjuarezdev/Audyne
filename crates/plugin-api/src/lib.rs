//! The Audyne service plugin contract.
//!
//! Every streaming service (Qobuz first) is one plugin that implements [`ServicePlugin`].
//! The design is explained in `docs/design/plugin-contract.md`; the short version:
//!
//! - **The host does all I/O.** A plugin never opens a socket or a file. It sends API calls
//!   through the [`HttpClient`] the host hands it, so rate limits, retries, proxies and
//!   logging live in one place.
//! - **A plugin describes downloads; it does not perform them.** For a track it returns a
//!   [`DownloadPlan`] in one of two shapes ([`Source::Direct`] or [`Source::Segmented`]),
//!   plus an optional [`Decryptor`] that turns downloaded bytes into plain audio.
//! - **Fallback is ordered routes.** A session lists its routes in preference order
//!   ([`ServiceSession::routes`]). The host tries each until one produces a working file,
//!   so a route that fails during the download, not just while planning, still falls back.
//! - **Logged in is a type.** You can only ask for metadata or plans through a
//!   [`ServiceSession`], which you only get from [`ServicePlugin::connect`].

mod error;
mod http;
mod media;
mod plan;
mod secret;
mod service;

pub use error::{HttpError, ServiceError};
pub use http::{Body, HttpClient, HttpRequest, HttpResponse, Method};
pub use media::{
    AlbumInfo, Artist, ArtistInfo, AudioFormat, Codec, Container, MediaKind, MediaRef,
    PlaylistInfo, Quality, Resolved, SearchHit, TrackInfo,
};
pub use plan::{Decryptor, DownloadPlan, RouteId, Source};
pub use secret::Secret;
pub use service::{
    Capabilities, Credentials, LoginInput, LoginMethod, ServiceInfo, ServicePlugin, ServiceSession,
};

/// Re-exported so plugins and hosts use the same version of the macro as this crate.
pub use async_trait::async_trait;
