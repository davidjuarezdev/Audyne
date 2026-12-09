//! Download plans: how to get one track's audio, described as data.
//!
//! A plan has one of two shapes, which are the two shapes the Phase 0 probe found on Qobuz:
//!
//! - [`Source::Direct`]: one plain file at one URL (Qobuz `track/getFileUrl`).
//! - [`Source::Segmented`]: a list of segments to fetch in order (Qobuz qbz-1 CMAF).
//!
//! Either shape may carry a [`Decryptor`]. The host fetches the bytes and feeds them to it;
//! the decryptor hands back the plain bytes to write. Decryption is pure computation that the
//! plugin owns, so a change in how a service encrypts never needs a change in the host.

use crate::error::ServiceError;
use crate::http::HttpRequest;
use crate::media::{AudioFormat, Quality};
use std::fmt;

/// Names one of a session's download routes, such as `RouteId("legacy")` or `RouteId("qbz-1")`.
///
/// Plugins define their routes as constants. The host records which route served each file,
/// which shows at a glance when a service starts retiring a route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RouteId(pub &'static str);

impl fmt::Display for RouteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// Everything the host needs to download one track through one route.
#[derive(Debug)]
pub struct DownloadPlan {
    pub track_id: String,
    /// The route that produced this plan.
    pub route: RouteId,
    /// The tier the service will actually serve. Can be lower than the tier asked for
    /// (a track with no 24/192 master is served at 24/96), never higher.
    pub quality: Quality,
    /// What the written file will contain, after decryption.
    pub format: AudioFormat,
    pub source: Source,
}

/// Where the bytes come from.
pub enum Source {
    /// One file at one URL.
    ///
    /// Without a decryptor the host may resume an interrupted download with an HTTP Range
    /// request. With one, it restarts from zero, because the decryptor's state follows the
    /// bytes from the start of the file.
    Direct {
        request: HttpRequest,
        /// Size in bytes, if the service said. Used for progress only.
        size: Option<u64>,
        /// For services that encrypt whole files (Deezer). `None` for Qobuz legacy.
        decryptor: Option<Box<dyn Decryptor>>,
    },
    /// Many segments, fetched and fed to the decryptor strictly in list order.
    ///
    /// For Qobuz qbz-1, segment 0 is the init segment (FLAC header and the expected length of
    /// every audio segment) and the rest are encrypted audio.
    Segmented {
        segments: Vec<HttpRequest>,
        decryptor: Option<Box<dyn Decryptor>>,
    },
}

impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Direct {
                request,
                size,
                decryptor,
            } => f
                .debug_struct("Direct")
                .field("request", request)
                .field("size", size)
                .field("decrypted", &decryptor.is_some())
                .finish(),
            Self::Segmented {
                segments,
                decryptor,
            } => f
                .debug_struct("Segmented")
                .field("segments", &segments.len())
                .field("decrypted", &decryptor.is_some())
                .finish(),
        }
    }
}

/// Turns downloaded bytes into the plain bytes of the output file.
///
/// Pure computation: no network, no files, no clock. The host owns all I/O and calls these
/// methods with bytes it already fetched. Being `Send`, it can run on a worker thread so
/// decryption does not stall the downloads running beside it.
///
/// The host appends every returned buffer to the output file in order, then calls
/// [`finish`](Decryptor::finish) once. If any call returns an error, the host discards the
/// partial file. A returned buffer may be empty.
pub trait Decryptor: Send {
    /// Feed the next piece of input.
    ///
    /// - [`Source::Segmented`]: `piece` is exactly one whole segment and `index` is its
    ///   position in the segment list (0, 1, 2, ...).
    /// - [`Source::Direct`]: `piece` is the next chunk of the file, of any size, and `index`
    ///   counts chunks. The decryptor buffers across chunk boundaries if its cipher needs to.
    fn feed(&mut self, index: usize, piece: &[u8]) -> Result<Vec<u8>, ServiceError>;

    /// Called after the last piece. Returns any final bytes, and fails if the input was
    /// incomplete (for qbz-1: fewer segments than the init segment promised).
    fn finish(&mut self) -> Result<Vec<u8>, ServiceError>;
}
