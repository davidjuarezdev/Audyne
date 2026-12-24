//! The download runner: try each route, fetch the plan's bytes, decrypt, write, fall back.

use crate::fetch::{MediaBody, MediaFetcher, Sink};
use audyne_plugin_api::{
    AudioFormat, Decryptor, DownloadPlan, HttpError, HttpRequest, Quality, RouteId, ServiceError,
    ServiceSession, Source,
};
use std::fmt;
use std::io;
use std::time::Duration;

/// A track that downloaded completely. The caller commits the sink's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Downloaded {
    /// The route that served the file.
    pub route: RouteId,
    /// The tier the service served, which can be lower than the one asked for.
    pub quality: Quality,
    pub format: AudioFormat,
    /// How many bytes the serving route wrote to the sink.
    pub bytes: u64,
    /// The routes tried before this one, in order, with why each failed. Empty when the
    /// first route served.
    pub attempts: Vec<Attempt>,
}

/// One route that was tried and failed, with why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    pub route: RouteId,
    pub error: ServiceError,
}

impl fmt::Display for Attempt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.route, self.error)
    }
}

/// Why a track did not download. Each variant keeps the routes tried so far, in order, so the
/// CLI can say why each one failed and the failure log (AUD-21) can store it.
#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    /// The session listed no routes to try.
    #[error("the service offered no download routes")]
    NoRoutes,

    /// A failure another route will not fix: sign-in, rights, a rate limit or the network.
    /// The last attempt is the one that stopped the download.
    #[error("download stopped ({})", last(.attempts))]
    Stopped { attempts: Vec<Attempt> },

    /// Every route was tried and each failed in a way that let the next one try.
    #[error("every route failed ({})", list(.attempts))]
    AllRoutesFailed { attempts: Vec<Attempt> },

    /// Writing the output failed. No other route is tried: a full disk fails them all.
    #[error("could not write the download: {source}")]
    Sink {
        #[source]
        source: io::Error,
        attempts: Vec<Attempt>,
    },
}

impl DownloadError {
    /// The routes tried before the download ended, in order.
    pub fn attempts(&self) -> &[Attempt] {
        match self {
            Self::NoRoutes => &[],
            Self::Stopped { attempts }
            | Self::AllRoutesFailed { attempts }
            | Self::Sink { attempts, .. } => attempts,
        }
    }
}

fn last(attempts: &[Attempt]) -> String {
    attempts.last().map(Attempt::to_string).unwrap_or_default()
}

fn list(attempts: &[Attempt]) -> String {
    let parts: Vec<String> = attempts.iter().map(Attempt::to_string).collect();
    parts.join("; ")
}

/// Download one track: try the session's routes in order until one produces a whole file.
///
/// The plain bytes go to `sink`. When a route fails partway, the sink is discarded before the
/// next route starts, so bytes from two routes never mix. A route is left for the next one
/// only when [`ServiceError::try_next_route`] says so; any other failure stops the download.
pub async fn download_track(
    session: &dyn ServiceSession,
    fetcher: &dyn MediaFetcher,
    track_id: &str,
    max_quality: Quality,
    sink: &mut dyn Sink,
) -> Result<Downloaded, DownloadError> {
    let routes = session.routes();
    if routes.is_empty() {
        return Err(DownloadError::NoRoutes);
    }

    let mut attempts = Vec::new();
    for route in routes {
        tracing::info!(%route, track_id, "trying route");
        let outcome = match session.plan(track_id, max_quality, route).await {
            Ok(plan) => run_plan(route, plan, fetcher, sink).await,
            Err(error) => Err(RouteError::Service(error)),
        };

        let error = match outcome {
            Ok(mut done) => {
                tracing::info!(%route, bytes = done.bytes, "route served the track");
                done.attempts = attempts;
                return Ok(done);
            }
            Err(RouteError::Sink(source)) => {
                // Still throw away the partial output, but the write error is the one to report.
                discard_after_stop(sink);
                return Err(DownloadError::Sink { source, attempts });
            }
            Err(RouteError::Service(error)) => error,
        };

        let fall_back = error.try_next_route();
        tracing::warn!(%route, %error, fall_back, "route failed");
        attempts.push(Attempt { route, error });
        if !fall_back {
            discard_after_stop(sink);
            return Err(DownloadError::Stopped { attempts });
        }
        // The next route starts only from an empty output, so two routes never share a file.
        if let Err(source) = sink.discard() {
            return Err(DownloadError::Sink { source, attempts });
        }
    }
    Err(DownloadError::AllRoutesFailed { attempts })
}

/// Throw away the partial output when the download stops anyway. The error that stopped it
/// is the one to report (it says what to do next, such as signing in again), so a failed
/// discard is logged rather than returned.
fn discard_after_stop(sink: &mut dyn Sink) {
    if let Err(error) = sink.discard() {
        tracing::warn!(%error, "could not discard the partial output");
    }
}

/// Why one route stopped: the service's side, or our own output.
enum RouteError {
    Service(ServiceError),
    Sink(io::Error),
}

impl From<ServiceError> for RouteError {
    fn from(error: ServiceError) -> Self {
        Self::Service(error)
    }
}

impl From<HttpError> for RouteError {
    fn from(error: HttpError) -> Self {
        Self::Service(ServiceError::Http(error))
    }
}

/// The sink, counting what this route wrote.
struct Output<'a> {
    sink: &'a mut dyn Sink,
    bytes: u64,
}

impl Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> Result<(), RouteError> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.sink.write(bytes).map_err(RouteError::Sink)?;
        self.bytes += bytes.len() as u64;
        Ok(())
    }
}

/// Fetch, decrypt and write everything one plan describes.
async fn run_plan(
    route: RouteId,
    plan: DownloadPlan,
    fetcher: &dyn MediaFetcher,
    sink: &mut dyn Sink,
) -> Result<Downloaded, RouteError> {
    let mut out = Output { sink, bytes: 0 };
    let mut decryptor = match plan.source {
        Source::Direct {
            request, decryptor, ..
        } => fetch_direct(fetcher, request, decryptor, &mut out).await?,
        Source::Segmented {
            segments,
            decryptor,
        } => fetch_segments(fetcher, segments, decryptor, &mut out).await?,
    };
    if let Some(d) = decryptor.as_mut() {
        // A decryptor that buffers hands back its last bytes here, and reports a short input.
        let tail = d.finish()?;
        out.write(&tail)?;
    }
    Ok(Downloaded {
        route,
        quality: plan.quality,
        format: plan.format,
        bytes: out.bytes,
        attempts: Vec::new(),
    })
}

/// One file: stream it, feeding each chunk to the decryptor with a running chunk index.
async fn fetch_direct(
    fetcher: &dyn MediaFetcher,
    request: HttpRequest,
    mut decryptor: Option<Box<dyn Decryptor>>,
    out: &mut Output<'_>,
) -> Result<Option<Box<dyn Decryptor>>, RouteError> {
    const LABEL: &str = "file";
    let mut body = open(fetcher, request, LABEL).await?;
    let mut index = 0;
    while let Some(chunk) = body.next_chunk().await? {
        if chunk.is_empty() {
            continue;
        }
        match decryptor.as_mut() {
            Some(d) => out.write(&d.feed(index, &chunk)?)?,
            None => out.write(&chunk)?,
        }
        index += 1;
    }
    if index == 0 {
        return Err(empty(LABEL));
    }
    Ok(decryptor)
}

/// The most one segment may hold when a decryptor needs it whole, so it sits in memory
/// first. Qobuz's qbz-1 segments are a few MB each; a larger one is refused as it arrives
/// and the route fails (`RouteFailed`), so the next route is tried.
pub const MAX_SEGMENT_BYTES: usize = 32 * 1024 * 1024;

/// Segments, one at a time in list order. A decryptor gets each one whole, with its index.
async fn fetch_segments(
    fetcher: &dyn MediaFetcher,
    segments: Vec<HttpRequest>,
    mut decryptor: Option<Box<dyn Decryptor>>,
    out: &mut Output<'_>,
) -> Result<Option<Box<dyn Decryptor>>, RouteError> {
    if segments.is_empty() {
        return Err(ServiceError::RouteFailed("the plan lists no segments".into()).into());
    }
    for (index, request) in segments.into_iter().enumerate() {
        // Name the segment by number: its URL carries signatures (R-32).
        let label = format!("segment {index}");
        let mut body = open(fetcher, request, &label).await?;
        let mut whole = Vec::new();
        let mut received = 0;
        while let Some(chunk) = body.next_chunk().await? {
            received += chunk.len();
            if decryptor.is_some() {
                if whole.len() + chunk.len() > MAX_SEGMENT_BYTES {
                    return Err(ServiceError::RouteFailed(format!(
                        "{label}: over the {} MiB a segment may hold in memory",
                        MAX_SEGMENT_BYTES / (1024 * 1024)
                    ))
                    .into());
                }
                whole.extend_from_slice(&chunk);
            } else {
                out.write(&chunk)?;
            }
        }
        if received == 0 {
            return Err(empty(&label));
        }
        if let Some(d) = decryptor.as_mut() {
            out.write(&d.feed(index, &whole)?)?;
        }
    }
    Ok(decryptor)
}

/// Send a media request and check its status before reading the body.
async fn open(
    fetcher: &dyn MediaFetcher,
    request: HttpRequest,
    label: &str,
) -> Result<Box<dyn MediaBody>, RouteError> {
    let body = fetcher.open(request).await?;
    match body.status() {
        200 => Ok(body),
        429 => Err(ServiceError::RateLimited {
            retry_after: body
                .header("retry-after")
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(Duration::from_secs),
        }
        .into()),
        // An expired link, a missing file, a server error, or a 2xx that cannot carry the
        // file: all route trouble, so the next route may still work.
        status => Err(ServiceError::RouteFailed(format!("{label}: HTTP {status}")).into()),
    }
}

fn empty(label: &str) -> RouteError {
    ServiceError::RouteFailed(format!("{label}: empty body")).into()
}
