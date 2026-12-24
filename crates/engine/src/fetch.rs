//! The two traits the runner works through: where media bytes come from, and where they go.

use audyne_plugin_api::{HttpError, HttpRequest, async_trait};
use std::io;

/// Fetches media bytes, handing back the body in pieces as they arrive.
///
/// The contract's [`HttpClient`](audyne_plugin_api::HttpClient) reads a whole response into
/// memory, which suits JSON but not a 150 MB hi-res file. Plugins never see this trait: the
/// host, not the plugin, fetches media bytes. In tests a fake replays scripted bodies.
#[async_trait]
pub trait MediaFetcher: Send + Sync {
    /// Send the request and return once the status and headers are in.
    ///
    /// An HTTP status is never an error here: a 403 comes back as a body whose
    /// [`status`](MediaBody::status) is 403. Only transport failures are errors.
    async fn open(&self, request: HttpRequest) -> Result<Box<dyn MediaBody>, HttpError>;
}

/// One response whose body is read piece by piece.
#[async_trait]
pub trait MediaBody: Send {
    fn status(&self) -> u16;

    /// First header with this name, compared case-insensitively.
    fn header(&self, name: &str) -> Option<String>;

    /// The next piece of the body, or `None` once it has all arrived.
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, HttpError>;
}

/// Where the runner writes the plain bytes of one track.
///
/// The runner never names files. [`FileSink`](crate::FileSink) writes to a `.part` file and
/// renames it only when the caller commits after a successful download.
pub trait Sink: Send {
    /// Append bytes to the output.
    fn write(&mut self, bytes: &[u8]) -> io::Result<()>;

    /// Throw away everything written so far, so the next route starts from an empty output.
    fn discard(&mut self) -> io::Result<()>;
}
