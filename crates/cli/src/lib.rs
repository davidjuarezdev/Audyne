//! Audyne's command line (AUD-8, R-10): `audyne download <Qobuz track URL>`.
//!
//! [`download`] is the whole command without the terminal: it checks the link, signs in,
//! looks the track up, downloads it through the session's routes (legacy first, qbz-1 as the
//! fallback) and saves it with a [`FileSink`], so a failed download leaves no file. The
//! binary (`src/main.rs`) gives it the real HTTP client; the tests give it fakes.

mod names;
mod sign_in;

pub use names::file_stem;
pub use sign_in::{BrowserSignIn, PasswordSignIn, SignIn};

use audyne_engine::{DownloadError, Downloaded, FileSink, MediaFetcher, download_track};
use audyne_plugin_api::{HttpClient, MediaKind, Quality, Resolved, ServiceError, ServicePlugin};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What to download and where to put it.
#[derive(Debug, Clone, Copy)]
pub struct DownloadRequest<'a> {
    /// The link the user pasted.
    pub url: &'a str,
    /// The folder to save into. It is created if missing.
    pub out_dir: &'a Path,
    /// The highest tier to ask for. The service serves the best the account allows up to it.
    pub max_quality: Quality,
}

/// A track that was saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub path: PathBuf,
    pub downloaded: Downloaded,
}

/// Why `audyne download` did not save a track. Each message says what to do next, and none
/// holds a token, password or signed link.
#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error(
        "that is not a Qobuz track link; paste one like https://open.qobuz.com/track/123456789"
    )]
    NotATrackLink,

    #[error("that is a Qobuz {} link; for now Audyne downloads one track at a time", kind_name(*.0))]
    NotATrack(MediaKind),

    #[error("could not sign in to Qobuz ({0}); check your details and sign in again")]
    SignIn(#[source] ServiceError),

    #[error("could not look up the track ({0})")]
    Lookup(#[source] ServiceError),

    #[error("the download failed: {0}")]
    Download(#[source] DownloadError),

    #[error("could not save the track: {0}")]
    Save(#[source] io::Error),
}

fn kind_name(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Track => "track",
        MediaKind::Album => "album",
        MediaKind::Playlist => "playlist",
        MediaKind::Artist => "artist",
    }
}

/// Download one track from its link and save it in `request.out_dir`, named
/// `Artist - Title (Version).<extension>`.
///
/// The link is checked before anything is sent, so a wrong link costs no sign-in. The file
/// appears under its name only once every byte has arrived and decrypted.
pub async fn download(
    plugin: &dyn ServicePlugin,
    http: Arc<dyn HttpClient>,
    fetcher: &dyn MediaFetcher,
    sign_in: &dyn SignIn,
    request: DownloadRequest<'_>,
) -> Result<Saved, CliError> {
    let media = plugin
        .parse_url(request.url)
        .ok_or(CliError::NotATrackLink)?;
    if media.kind != MediaKind::Track {
        return Err(CliError::NotATrack(media.kind));
    }

    let credentials = sign_in
        .sign_in(plugin, http.clone())
        .await
        .map_err(CliError::SignIn)?;
    let session = plugin
        .connect(http, credentials)
        .await
        .map_err(CliError::SignIn)?;

    let track = match session.resolve(&media).await.map_err(CliError::Lookup)? {
        Resolved::Track(track) => track,
        _ => {
            return Err(CliError::Lookup(ServiceError::Parse(
                "the service answered a track lookup with something else".into(),
            )));
        }
    };

    std::fs::create_dir_all(request.out_dir).map_err(CliError::Save)?;
    let stem = file_stem(&track);
    // Named for FLAC, the format every lossless tier arrives in. If a route serves another
    // format, the commit below puts the right extension on.
    let mut sink = FileSink::new(request.out_dir.join(format!("{stem}.flac")));
    let downloaded = download_track(
        session.as_ref(),
        fetcher,
        &track.id,
        request.max_quality,
        &mut sink,
    )
    .await
    .map_err(CliError::Download)?;
    let extension = downloaded.format.container.extension();
    let path = sink
        .commit_to(request.out_dir.join(format!("{stem}.{extension}")))
        .map_err(CliError::Save)?;
    Ok(Saved { path, downloaded })
}
