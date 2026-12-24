//! The file sink (AUD-17, R-18): bytes go to `<name>.part`, and the final name appears only
//! when a download has finished. Each test works in its own temporary folder.

use audyne_engine::{
    DownloadError, FileSink, MediaBody, MediaFetcher, Sink, download_to_file, part_path,
};
use audyne_plugin_api::{
    AudioFormat, Codec, Container, Decryptor, DownloadPlan, HttpError, HttpRequest, MediaRef,
    Quality, Resolved, RouteId, ServiceError, ServiceSession, Source, async_trait,
};
use std::fs;
use std::path::Path;

fn folder() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

// ------------------------------------------------------------------ the sink on its own

#[test]
fn the_part_file_is_named_after_the_final_file() {
    assert_eq!(
        part_path(Path::new("music/Track.flac")),
        Path::new("music/Track.flac.part")
    );
}

#[test]
fn bytes_go_to_the_part_file_until_commit() {
    let dir = folder();
    let target = dir.path().join("track.flac");
    let mut sink = FileSink::new(&target);

    sink.write(b"fLaC").unwrap();
    sink.write(b"-audio").unwrap();
    assert_eq!(names_in(dir.path()), ["track.flac.part"]);

    let saved = sink.commit().unwrap();
    assert_eq!(saved, target);
    assert_eq!(names_in(dir.path()), ["track.flac"]);
    assert_eq!(fs::read(&target).unwrap(), b"fLaC-audio");
}

#[test]
fn discard_removes_the_part_file_and_the_next_write_starts_over() {
    let dir = folder();
    let target = dir.path().join("track.flac");
    let mut sink = FileSink::new(&target);

    sink.write(b"from the first route").unwrap();
    sink.discard().unwrap();
    assert!(names_in(dir.path()).is_empty(), "the part file was kept");

    sink.write(b"fLaC").unwrap();
    sink.commit().unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"fLaC");
}

#[test]
fn discard_before_any_write_is_fine() {
    let dir = folder();
    let mut sink = FileSink::new(dir.path().join("track.flac"));
    sink.discard().unwrap();
    assert!(names_in(dir.path()).is_empty());
}

#[test]
fn a_sink_dropped_without_commit_leaves_nothing() {
    // An interrupted download (the task stops, or the program panics) drops the sink.
    let dir = folder();
    let mut sink = FileSink::new(dir.path().join("track.flac"));
    sink.write(b"fLaC-half").unwrap();
    drop(sink);
    assert!(
        names_in(dir.path()).is_empty(),
        "{:?}",
        names_in(dir.path())
    );
}

#[test]
fn committing_nothing_is_an_error_and_writes_no_file() {
    let dir = folder();
    let sink = FileSink::new(dir.path().join("track.flac"));
    assert!(sink.commit().is_err());
    assert!(names_in(dir.path()).is_empty());
}

#[test]
fn a_new_download_replaces_the_old_file_only_when_complete() {
    let dir = folder();
    let target = dir.path().join("track.flac");
    fs::write(&target, b"old file").unwrap();

    let mut sink = FileSink::new(&target);
    sink.write(b"fLaC-new").unwrap();
    assert_eq!(
        fs::read(&target).unwrap(),
        b"old file",
        "replaced too early"
    );

    sink.commit().unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"fLaC-new");
    assert_eq!(names_in(dir.path()), ["track.flac"]);
}

#[test]
fn commit_to_saves_under_another_name() {
    // The CLI names the file before it knows which format the route will serve.
    let dir = folder();
    let mut sink = FileSink::new(dir.path().join("track.flac"));
    sink.write(b"ID3-mp3").unwrap();

    let saved = sink.commit_to(dir.path().join("track.mp3")).unwrap();

    assert_eq!(saved, dir.path().join("track.mp3"));
    assert_eq!(names_in(dir.path()), ["track.mp3"]);
}

#[test]
fn a_commit_that_fails_leaves_no_part_file() {
    // A folder already holds the final name, so the rename fails.
    let dir = folder();
    let target = dir.path().join("track.flac");
    fs::create_dir(&target).unwrap();
    let mut sink = FileSink::new(&target);
    sink.write(b"fLaC").unwrap();

    assert!(sink.commit().is_err());
    assert_eq!(names_in(dir.path()), ["track.flac"]);
    assert!(target.is_dir(), "the folder is left alone");
}

#[test]
fn an_empty_write_creates_nothing_and_cannot_be_committed() {
    let dir = folder();
    let target = dir.path().join("track.flac");
    fs::write(&target, b"old file").unwrap();
    let mut sink = FileSink::new(&target);

    sink.write(b"").unwrap();
    assert_eq!(names_in(dir.path()), ["track.flac"], "no part file yet");
    assert!(sink.commit().is_err());
    assert_eq!(
        fs::read(&target).unwrap(),
        b"old file",
        "the old track is kept"
    );
}

#[test]
fn a_missing_folder_fails_on_the_first_write() {
    let dir = folder();
    let mut sink = FileSink::new(dir.path().join("no-such-folder").join("track.flac"));
    assert!(sink.write(b"fLaC").is_err());
}

#[test]
fn two_sinks_for_one_file_cannot_share_its_part_file() {
    // Two downloads of the same track at once: the second must not truncate or mix into the
    // first one's part file.
    let dir = folder();
    let target = dir.path().join("track.flac");
    let mut first = FileSink::new(&target);
    first.write(b"fLaC-first").unwrap();

    let mut second = FileSink::new(&target);
    let error = second.write(b"fLaC-second").unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::ResourceBusy, "{error}");
    drop(second);
    assert_eq!(
        names_in(dir.path()),
        ["track.flac.part"],
        "the second removed it"
    );

    first.write(b"-rest").unwrap();
    first.commit().unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"fLaC-first-rest");
    assert_eq!(names_in(dir.path()), ["track.flac"]);
}

#[test]
fn a_part_file_left_by_a_crash_is_overwritten() {
    let dir = folder();
    let target = dir.path().join("track.flac");
    fs::write(
        part_path(&target),
        b"stale bytes from a power cut, longer than the new ones",
    )
    .unwrap();

    let mut sink = FileSink::new(&target);
    sink.write(b"fLaC").unwrap();
    sink.commit().unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"fLaC");
}

// ------------------------------------------------------------------ with the runner

const ROUTE: RouteId = RouteId("only");

const FIRST: RouteId = RouteId("first");

/// One route serving one direct file, or failing with `error`. With `incomplete`, the
/// plan's decryptor passes every byte through and then fails in `finish()`. With
/// `fallback`, another route is tried first and fails in a way that lets this one try.
#[derive(Default)]
struct OneRoute {
    error: Option<fn() -> ServiceError>,
    incomplete: bool,
    fallback: bool,
}

/// Passes bytes through, then says the input was cut short, as qbz-1 does when segments
/// are missing.
struct CutShort;

impl Decryptor for CutShort {
    fn feed(&mut self, _index: usize, piece: &[u8]) -> Result<Vec<u8>, ServiceError> {
        Ok(piece.to_vec())
    }

    fn finish(&mut self) -> Result<Vec<u8>, ServiceError> {
        Err(ServiceError::Decrypt("fewer segments than promised".into()))
    }
}

#[async_trait]
impl ServiceSession for OneRoute {
    async fn resolve(&self, _media: &MediaRef) -> Result<Resolved, ServiceError> {
        Err(ServiceError::Unsupported("not used here".into()))
    }

    fn routes(&self) -> Vec<RouteId> {
        if self.fallback {
            vec![FIRST, ROUTE]
        } else {
            vec![ROUTE]
        }
    }

    async fn plan(
        &self,
        track_id: &str,
        _max_quality: Quality,
        route: RouteId,
    ) -> Result<DownloadPlan, ServiceError> {
        if route == FIRST {
            return Err(ServiceError::RouteFailed("refused".into()));
        }
        if let Some(error) = self.error {
            return Err(error());
        }
        Ok(DownloadPlan {
            track_id: track_id.into(),
            route,
            quality: Quality::Cd,
            format: AudioFormat {
                codec: Codec::Flac,
                container: Container::Flac,
                bit_depth: Some(16),
                sample_rate_hz: Some(44_100),
            },
            source: Source::Direct {
                request: HttpRequest::get("https://cdn.example/file"),
                size: None,
                decryptor: self
                    .incomplete
                    .then(|| Box::new(CutShort) as Box<dyn Decryptor>),
            },
        })
    }
}

/// Answers every request with 200 and `pieces`; an `Err` piece fails partway.
struct Cdn {
    pieces: Vec<Result<&'static [u8], HttpError>>,
}

struct CdnBody {
    pieces: std::vec::IntoIter<Result<&'static [u8], HttpError>>,
}

#[async_trait]
impl MediaFetcher for Cdn {
    async fn open(&self, _request: HttpRequest) -> Result<Box<dyn MediaBody>, HttpError> {
        Ok(Box::new(CdnBody {
            pieces: self.pieces.clone().into_iter(),
        }))
    }
}

#[async_trait]
impl MediaBody for CdnBody {
    fn status(&self) -> u16 {
        200
    }

    fn header(&self, _name: &str) -> Option<String> {
        None
    }

    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, HttpError> {
        self.pieces
            .next()
            .transpose()
            .map(|p| p.map(<[u8]>::to_vec))
    }
}

#[tokio::test]
async fn a_finished_download_is_saved_under_the_final_name() {
    let dir = folder();
    let target = dir.path().join("track.flac");
    let cdn = Cdn {
        pieces: vec![Ok(b"fLaC"), Ok(b"-audio")],
    };

    let done = download_to_file(&OneRoute::default(), &cdn, "1", Quality::Cd, &target)
        .await
        .unwrap();

    assert_eq!(done.bytes, 10);
    assert_eq!(names_in(dir.path()), ["track.flac"]);
    assert_eq!(fs::read(&target).unwrap(), b"fLaC-audio");
}

#[tokio::test]
async fn a_download_that_breaks_partway_leaves_no_file() {
    let dir = folder();
    let cdn = Cdn {
        pieces: vec![Ok(b"fLaC"), Err(HttpError::Timeout)],
    };

    let error = download_to_file(
        &OneRoute::default(),
        &cdn,
        "1",
        Quality::Cd,
        &dir.path().join("track.flac"),
    )
    .await
    .unwrap_err();

    assert!(matches!(error, DownloadError::Stopped { .. }), "{error:?}");
    assert!(
        names_in(dir.path()).is_empty(),
        "{:?}",
        names_in(dir.path())
    );
}

#[tokio::test]
async fn a_download_refused_before_any_byte_leaves_no_file() {
    let dir = folder();
    let cdn = Cdn { pieces: vec![] };
    let session = OneRoute {
        error: Some(|| ServiceError::Auth("sign in again".into())),
        ..OneRoute::default()
    };

    let error = download_to_file(&session, &cdn, "1", Quality::Cd, &dir.path().join("t.flac"))
        .await
        .unwrap_err();

    assert!(matches!(error, DownloadError::Stopped { .. }), "{error:?}");
    assert!(names_in(dir.path()).is_empty());
}

#[tokio::test]
async fn a_download_whose_decryptor_cannot_finish_leaves_no_file() {
    // Every byte arrived and was written, but `finish()` says the input was incomplete.
    let dir = folder();
    let cdn = Cdn {
        pieces: vec![Ok(b"fLaC"), Ok(b"-audio")],
    };
    let session = OneRoute {
        incomplete: true,
        ..OneRoute::default()
    };

    let error = download_to_file(&session, &cdn, "1", Quality::Cd, &dir.path().join("t.flac"))
        .await
        .unwrap_err();

    assert!(
        matches!(error, DownloadError::AllRoutesFailed { .. }),
        "{error:?}"
    );
    assert!(
        names_in(dir.path()).is_empty(),
        "{:?}",
        names_in(dir.path())
    );
}

#[tokio::test]
async fn a_save_that_fails_after_a_fallback_still_names_the_route_that_failed() {
    // A folder holds the final name, so the commit fails after the second route served.
    let dir = folder();
    let target = dir.path().join("track.flac");
    fs::create_dir(&target).unwrap();
    let cdn = Cdn {
        pieces: vec![Ok(b"fLaC")],
    };
    let session = OneRoute {
        fallback: true,
        ..OneRoute::default()
    };

    let error = download_to_file(&session, &cdn, "1", Quality::Cd, &target)
        .await
        .unwrap_err();

    let DownloadError::Sink { attempts, .. } = &error else {
        panic!("{error:?}");
    };
    let routes: Vec<RouteId> = attempts.iter().map(|a| a.route).collect();
    assert_eq!(routes, [FIRST]);
    assert_eq!(names_in(dir.path()), ["track.flac"]);
}
