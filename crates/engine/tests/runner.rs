//! The download runner against a scripted session and a scripted media fetcher. Offline.
//!
//! Each test builds a session whose routes return fixed plans, a fetcher that answers each
//! URL with a fixed status and body pieces, and a sink that records every call. A toy
//! decryptor (XOR) stands in for qbz-1, so the tests can check what reached the sink.

use audyne_engine::{
    DownloadError, MAX_SEGMENT_BYTES, MediaBody, MediaFetcher, Sink, download_track,
};
use audyne_plugin_api::{
    AudioFormat, Codec, Container, Decryptor, DownloadPlan, HttpError, HttpRequest, MediaRef,
    Quality, Resolved, RouteId, ServiceError, ServiceSession, Source, async_trait,
};
use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const LEGACY: RouteId = RouteId("legacy");
const QBZ1: RouteId = RouteId("qbz-1");
const KEY: u8 = 0x5a;

// ------------------------------------------------------------------ scripted session

type PlanFn = Box<dyn Fn() -> Result<DownloadPlan, ServiceError> + Send + Sync>;

struct FakeSession {
    routes: Vec<RouteId>,
    plans: HashMap<RouteId, PlanFn>,
    asked: Mutex<Vec<RouteId>>,
}

impl FakeSession {
    fn new(routes: &[RouteId]) -> Self {
        Self {
            routes: routes.to_vec(),
            plans: HashMap::new(),
            asked: Mutex::new(Vec::new()),
        }
    }

    fn route(
        mut self,
        route: RouteId,
        plan: impl Fn() -> Result<DownloadPlan, ServiceError> + Send + Sync + 'static,
    ) -> Self {
        self.plans.insert(route, Box::new(plan));
        self
    }

    fn asked(&self) -> Vec<RouteId> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait]
impl ServiceSession for FakeSession {
    async fn resolve(&self, _media: &MediaRef) -> Result<Resolved, ServiceError> {
        Err(ServiceError::Unsupported("not used by the runner".into()))
    }

    fn routes(&self) -> Vec<RouteId> {
        self.routes.clone()
    }

    async fn plan(
        &self,
        _track_id: &str,
        _max_quality: Quality,
        route: RouteId,
    ) -> Result<DownloadPlan, ServiceError> {
        self.asked.lock().unwrap().push(route);
        (self.plans[&route])()
    }
}

fn flac() -> AudioFormat {
    AudioFormat {
        codec: Codec::Flac,
        container: Container::Flac,
        bit_depth: Some(24),
        sample_rate_hz: Some(96_000),
    }
}

fn plan(route: RouteId, source: Source) -> DownloadPlan {
    DownloadPlan {
        track_id: "1".into(),
        route,
        quality: Quality::HiRes96,
        format: flac(),
        source,
    }
}

fn direct(route: RouteId, url: &str, decryptor: Option<Box<dyn Decryptor>>) -> DownloadPlan {
    plan(
        route,
        Source::Direct {
            request: HttpRequest::get(url),
            size: None,
            decryptor,
        },
    )
}

fn segmented(route: RouteId, urls: &[&str], decryptor: Option<Box<dyn Decryptor>>) -> DownloadPlan {
    plan(
        route,
        Source::Segmented {
            segments: urls.iter().map(|u| HttpRequest::get(*u)).collect(),
            decryptor,
        },
    )
}

// ------------------------------------------------------------------ scripted fetcher

#[derive(Clone)]
enum Answer {
    /// Status, headers, then body pieces (an `Err` piece is a failure partway through).
    Body(u16, Vec<(String, String)>, Vec<Result<Vec<u8>, HttpError>>),
    /// The request never got a response.
    Fails(HttpError),
}

fn ok(pieces: &[&[u8]]) -> Answer {
    Answer::Body(
        200,
        Vec::new(),
        pieces.iter().map(|p| Ok(p.to_vec())).collect(),
    )
}

fn status(code: u16) -> Answer {
    Answer::Body(code, Vec::new(), Vec::new())
}

#[derive(Default)]
struct FakeFetcher {
    answers: HashMap<String, Answer>,
    opened: Mutex<Vec<String>>,
}

impl FakeFetcher {
    fn with(mut self, url: &str, answer: Answer) -> Self {
        self.answers.insert(url.into(), answer);
        self
    }

    fn opened(&self) -> Vec<String> {
        self.opened.lock().unwrap().clone()
    }
}

#[async_trait]
impl MediaFetcher for FakeFetcher {
    async fn open(&self, request: HttpRequest) -> Result<Box<dyn MediaBody>, HttpError> {
        self.opened.lock().unwrap().push(request.url.clone());
        match self.answers.get(&request.url).cloned() {
            Some(Answer::Body(status, headers, mut pieces)) => {
                pieces.reverse();
                Ok(Box::new(FakeBody {
                    status,
                    headers,
                    pieces,
                }))
            }
            Some(Answer::Fails(e)) => Err(e),
            None => panic!("the runner asked for an unscripted URL: {}", request.url),
        }
    }
}

struct FakeBody {
    status: u16,
    headers: Vec<(String, String)>,
    /// Reversed, so `pop` hands them out in order.
    pieces: Vec<Result<Vec<u8>, HttpError>>,
}

#[async_trait]
impl MediaBody for FakeBody {
    fn status(&self) -> u16 {
        self.status
    }

    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    }

    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, HttpError> {
        self.pieces.pop().transpose()
    }
}

// ------------------------------------------------------------------ recording sink

#[derive(Debug, Clone, PartialEq, Eq)]
enum Call {
    Write(Vec<u8>),
    Discard,
}

#[derive(Default)]
struct RecordingSink {
    calls: Vec<Call>,
    /// Fail the write with this number (1 is the first write).
    fail_write: Option<usize>,
    fail_discard: bool,
}

impl RecordingSink {
    /// What the file would hold: everything written since the last discard.
    fn contents(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for call in &self.calls {
            match call {
                Call::Write(b) => out.extend(b),
                Call::Discard => out.clear(),
            }
        }
        out
    }

    fn discards(&self) -> usize {
        self.calls.iter().filter(|c| **c == Call::Discard).count()
    }
}

impl Sink for RecordingSink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let n = self
            .calls
            .iter()
            .filter(|c| matches!(c, Call::Write(_)))
            .count();
        if self.fail_write == Some(n + 1) {
            return Err(io::Error::other("disk full"));
        }
        self.calls.push(Call::Write(bytes.to_vec()));
        Ok(())
    }

    fn discard(&mut self) -> io::Result<()> {
        self.calls.push(Call::Discard);
        if self.fail_discard {
            return Err(io::Error::other("cannot remove the part file"));
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ toy decryptor

/// XORs every byte, records each `feed` call, and adds `tail` on `finish`.
struct Xor {
    fed: Fed,
    fail_at: Option<usize>,
    tail: Vec<u8>,
}

/// What a [`Xor`] was fed: `(index, piece length)` per call.
type Fed = Arc<Mutex<Vec<(usize, usize)>>>;

/// A plain XOR decryptor, and a handle to what it was fed.
fn xor() -> (Box<dyn Decryptor>, Fed) {
    xor_with(None, b"")
}

/// A XOR decryptor that fails on piece `fail_at` and returns `tail` from `finish`.
fn xor_with(fail_at: Option<usize>, tail: &[u8]) -> (Box<dyn Decryptor>, Fed) {
    let fed = Fed::default();
    let d = Xor {
        fed: fed.clone(),
        fail_at,
        tail: tail.to_vec(),
    };
    (Box::new(d), fed)
}

impl Decryptor for Xor {
    fn feed(&mut self, index: usize, piece: &[u8]) -> Result<Vec<u8>, ServiceError> {
        self.fed.lock().unwrap().push((index, piece.len()));
        if self.fail_at == Some(index) {
            return Err(ServiceError::Decrypt(format!("bad frame in piece {index}")));
        }
        Ok(piece.iter().map(|b| b ^ KEY).collect())
    }

    fn finish(&mut self) -> Result<Vec<u8>, ServiceError> {
        Ok(self.tail.clone())
    }
}

fn scramble(plain: &[u8]) -> Vec<u8> {
    plain.iter().map(|b| b ^ KEY).collect()
}

async fn run(
    session: &FakeSession,
    fetcher: &FakeFetcher,
    sink: &mut RecordingSink,
) -> Result<audyne_engine::Downloaded, DownloadError> {
    download_track(session, fetcher, "1", Quality::HiRes192, sink).await
}

fn routes_of(err: &DownloadError) -> Vec<RouteId> {
    err.attempts().iter().map(|a| a.route).collect()
}

// ------------------------------------------------------------------ tests

#[tokio::test]
async fn the_first_route_serves_and_the_second_is_never_asked() {
    let session = FakeSession::new(&[LEGACY, QBZ1])
        .route(LEGACY, || Ok(direct(LEGACY, "https://cdn/file", None)))
        .route(QBZ1, || panic!("qbz-1 should not be asked"));
    let fetcher = FakeFetcher::default().with("https://cdn/file", ok(&[b"fLaC", b"-audio"]));
    let mut sink = RecordingSink::default();

    let done = run(&session, &fetcher, &mut sink).await.unwrap();

    assert_eq!(done.route, LEGACY);
    assert_eq!(done.quality, Quality::HiRes96);
    assert_eq!(done.format, flac());
    assert_eq!(done.bytes, 10);
    assert_eq!(sink.contents(), b"fLaC-audio");
    assert_eq!(sink.discards(), 0);
    assert_eq!(session.asked(), vec![LEGACY]);
    assert!(done.attempts.is_empty(), "{:?}", done.attempts);
}

#[tokio::test]
async fn a_plan_that_fails_on_its_route_falls_back() {
    let session = FakeSession::new(&[LEGACY, QBZ1])
        .route(LEGACY, || {
            Err(ServiceError::RouteFailed("getFileUrl gone".into()))
        })
        .route(QBZ1, || Ok(direct(QBZ1, "https://cdn/b", None)));
    let fetcher = FakeFetcher::default().with("https://cdn/b", ok(&[b"fLaC"]));
    let mut sink = RecordingSink::default();

    let done = run(&session, &fetcher, &mut sink).await.unwrap();

    assert_eq!(done.route, QBZ1);
    assert_eq!(sink.contents(), b"fLaC");
    assert_eq!(session.asked(), vec![LEGACY, QBZ1]);
    // The route that failed first is still reported, so the caller can say why.
    let failed: Vec<RouteId> = done.attempts.iter().map(|a| a.route).collect();
    assert_eq!(failed, vec![LEGACY]);
}

#[tokio::test]
async fn a_later_segment_answering_403_discards_and_falls_back() {
    let session = FakeSession::new(&[QBZ1, LEGACY])
        .route(QBZ1, || {
            Ok(segmented(
                QBZ1,
                &["https://cdn/s0", "https://cdn/s1", "https://cdn/s2"],
                None,
            ))
        })
        .route(LEGACY, || Ok(direct(LEGACY, "https://cdn/file", None)));
    let fetcher = FakeFetcher::default()
        .with("https://cdn/s0", ok(&[b"init"]))
        .with("https://cdn/s1", ok(&[b"one"]))
        .with("https://cdn/s2", status(403))
        .with("https://cdn/file", ok(&[b"fLaC-whole"]));
    let mut sink = RecordingSink::default();

    let done = run(&session, &fetcher, &mut sink).await.unwrap();

    assert_eq!(done.route, LEGACY);
    assert_eq!(done.bytes, 10, "counts only the route that served");
    assert_eq!(
        sink.calls,
        vec![
            Call::Write(b"init".to_vec()),
            Call::Write(b"one".to_vec()),
            Call::Discard,
            Call::Write(b"fLaC-whole".to_vec()),
        ]
    );
}

#[tokio::test]
async fn a_failing_segment_is_named_by_number_not_url() {
    let session = FakeSession::new(&[QBZ1]).route(QBZ1, || {
        Ok(segmented(
            QBZ1,
            &["https://cdn/s0?sig=secret", "https://cdn/s1?sig=secret"],
            None,
        ))
    });
    let fetcher = FakeFetcher::default()
        .with("https://cdn/s0?sig=secret", ok(&[b"init"]))
        .with("https://cdn/s1?sig=secret", status(403));
    let mut sink = RecordingSink::default();

    let err = run(&session, &fetcher, &mut sink).await.unwrap_err();

    let DownloadError::AllRoutesFailed { attempts } = &err else {
        panic!("expected every route to fail, got {err:?}");
    };
    assert_eq!(
        attempts[0].error,
        ServiceError::RouteFailed("segment 1: HTTP 403".into())
    );
    assert!(!format!("{err} {err:?}").contains("secret"));
}

#[tokio::test]
async fn a_transport_error_partway_through_a_file_stops() {
    let session = FakeSession::new(&[LEGACY, QBZ1])
        .route(LEGACY, || Ok(direct(LEGACY, "https://cdn/file", None)))
        .route(QBZ1, || panic!("a network failure should not fall back"));
    let fetcher = FakeFetcher::default().with(
        "https://cdn/file",
        Answer::Body(
            200,
            Vec::new(),
            vec![
                Ok(b"fLaC".to_vec()),
                Err(HttpError::Network("reset".into())),
            ],
        ),
    );
    let mut sink = RecordingSink::default();

    let err = run(&session, &fetcher, &mut sink).await.unwrap_err();

    let DownloadError::Stopped { attempts } = &err else {
        panic!("expected the download to stop, got {err:?}");
    };
    assert_eq!(attempts.len(), 1);
    assert_eq!(
        attempts[0].error,
        ServiceError::Http(HttpError::Network("reset".into()))
    );
    assert_eq!(session.asked(), vec![LEGACY]);
    assert!(sink.contents().is_empty(), "the partial file is discarded");
}

#[tokio::test]
async fn a_request_that_gets_no_response_stops() {
    let session = FakeSession::new(&[LEGACY, QBZ1])
        .route(LEGACY, || Ok(direct(LEGACY, "https://cdn/file", None)))
        .route(QBZ1, || panic!("a timeout should not fall back"));
    let fetcher =
        FakeFetcher::default().with("https://cdn/file", Answer::Fails(HttpError::Timeout));
    let mut sink = RecordingSink::default();

    let err = run(&session, &fetcher, &mut sink).await.unwrap_err();

    assert!(matches!(err, DownloadError::Stopped { .. }), "{err:?}");
    assert_eq!(
        err.attempts()[0].error,
        ServiceError::Http(HttpError::Timeout)
    );
}

#[tokio::test]
async fn a_204_or_an_empty_200_falls_back() {
    for (answer, why) in [(status(204), "HTTP 204"), (ok(&[]), "empty body")] {
        let session = FakeSession::new(&[LEGACY, QBZ1])
            .route(LEGACY, || Ok(direct(LEGACY, "https://cdn/a", None)))
            .route(QBZ1, || Ok(direct(QBZ1, "https://cdn/b", None)));
        let fetcher = FakeFetcher::default()
            .with("https://cdn/a", answer)
            .with("https://cdn/b", ok(&[b"fLaC"]));
        let mut sink = RecordingSink::default();

        let done = run(&session, &fetcher, &mut sink).await.unwrap();

        assert_eq!(done.route, QBZ1, "{why}");
        assert_eq!(sink.contents(), b"fLaC", "{why}");
    }
}

#[tokio::test]
async fn an_empty_body_is_reported_as_such() {
    let session =
        FakeSession::new(&[LEGACY]).route(LEGACY, || Ok(direct(LEGACY, "https://cdn/a", None)));
    let fetcher = FakeFetcher::default().with("https://cdn/a", ok(&[b"", b""]));
    let mut sink = RecordingSink::default();

    let err = run(&session, &fetcher, &mut sink).await.unwrap_err();

    assert_eq!(
        err.attempts()[0].error,
        ServiceError::RouteFailed("file: empty body".into())
    );
}

#[tokio::test]
async fn segments_without_a_decryptor_are_written_as_they_are() {
    let session = FakeSession::new(&[QBZ1]).route(QBZ1, || {
        Ok(segmented(QBZ1, &["https://cdn/s0", "https://cdn/s1"], None))
    });
    let fetcher = FakeFetcher::default()
        .with("https://cdn/s0", ok(&[b"fLaC", b"-head"]))
        .with("https://cdn/s1", ok(&[b"-audio"]));
    let mut sink = RecordingSink::default();

    let done = run(&session, &fetcher, &mut sink).await.unwrap();

    assert_eq!(sink.contents(), b"fLaC-head-audio");
    assert_eq!(done.bytes, 15);
    assert_eq!(fetcher.opened(), vec!["https://cdn/s0", "https://cdn/s1"]);
}

#[tokio::test]
async fn segments_are_fed_whole_in_order_with_their_list_index() {
    let (decryptor, fed) = xor();
    let decryptor = Mutex::new(Some(decryptor));
    let session = FakeSession::new(&[QBZ1]).route(QBZ1, move || {
        let d = decryptor.lock().unwrap().take();
        Ok(segmented(
            QBZ1,
            &["https://cdn/s0", "https://cdn/s1", "https://cdn/s2"],
            d,
        ))
    });
    // Segment 1 arrives in two pieces; the decryptor must still get it whole.
    let fetcher = FakeFetcher::default()
        .with("https://cdn/s0", ok(&[&scramble(b"fLaC")]))
        .with("https://cdn/s1", ok(&[&scramble(b"-on"), &scramble(b"e")]))
        .with("https://cdn/s2", ok(&[&scramble(b"-two")]));
    let mut sink = RecordingSink::default();

    run(&session, &fetcher, &mut sink).await.unwrap();

    assert_eq!(*fed.lock().unwrap(), vec![(0, 4), (1, 4), (2, 4)]);
    assert_eq!(sink.contents(), b"fLaC-one-two");
}

#[tokio::test]
async fn a_segment_too_big_to_buffer_tries_the_next_route() {
    // A decryptor needs each segment whole, so the runner holds it in memory. One that
    // grows past the limit is refused before it is held, and the decryptor never sees it.
    let (decryptor, fed) = xor();
    let decryptor = Mutex::new(Some(decryptor));
    let session = FakeSession::new(&[QBZ1, LEGACY])
        .route(QBZ1, move || {
            let d = decryptor.lock().unwrap().take();
            Ok(segmented(QBZ1, &["https://cdn/s0"], d))
        })
        .route(LEGACY, || Ok(direct(LEGACY, "https://cdn/file", None)));
    let half = vec![0u8; MAX_SEGMENT_BYTES / 2 + 1];
    let fetcher = FakeFetcher::default()
        .with("https://cdn/s0", ok(&[&half, &half]))
        .with("https://cdn/file", ok(&[b"fLaC"]));
    let mut sink = RecordingSink::default();

    let done = run(&session, &fetcher, &mut sink).await.unwrap();

    assert_eq!(done.route, LEGACY);
    assert!(fed.lock().unwrap().is_empty(), "the decryptor was fed");
    assert_eq!(sink.contents(), b"fLaC");
}

#[tokio::test]
async fn a_direct_file_with_a_decryptor_is_fed_chunk_by_chunk() {
    let (decryptor, fed) = xor();
    let decryptor = Mutex::new(Some(decryptor));
    let session = FakeSession::new(&[LEGACY]).route(LEGACY, move || {
        let d = decryptor.lock().unwrap().take();
        Ok(direct(LEGACY, "https://cdn/file", d))
    });
    let fetcher = FakeFetcher::default().with(
        "https://cdn/file",
        ok(&[&scramble(b"fL"), &scramble(b"aC-"), &scramble(b"x")]),
    );
    let mut sink = RecordingSink::default();

    run(&session, &fetcher, &mut sink).await.unwrap();

    assert_eq!(*fed.lock().unwrap(), vec![(0, 2), (1, 3), (2, 1)]);
    assert_eq!(sink.contents(), b"fLaC-x");
}

#[tokio::test]
async fn bytes_from_finish_are_written_last() {
    let (decryptor, _) = xor_with(None, b"-tail");
    let decryptor = Mutex::new(Some(decryptor));
    let session = FakeSession::new(&[QBZ1]).route(QBZ1, move || {
        let d = decryptor.lock().unwrap().take();
        Ok(segmented(QBZ1, &["https://cdn/s0"], d))
    });
    let fetcher = FakeFetcher::default().with("https://cdn/s0", ok(&[&scramble(b"fLaC")]));
    let mut sink = RecordingSink::default();

    let done = run(&session, &fetcher, &mut sink).await.unwrap();

    assert_eq!(sink.contents(), b"fLaC-tail");
    assert_eq!(done.bytes, 9);
}

#[tokio::test]
async fn a_decrypt_error_partway_through_falls_back() {
    let (decryptor, _) = xor_with(Some(1), b"");
    let decryptor = Mutex::new(Some(decryptor));
    let session = FakeSession::new(&[QBZ1, LEGACY])
        .route(QBZ1, move || {
            let d = decryptor.lock().unwrap().take();
            Ok(segmented(QBZ1, &["https://cdn/s0", "https://cdn/s1"], d))
        })
        .route(LEGACY, || Ok(direct(LEGACY, "https://cdn/file", None)));
    let fetcher = FakeFetcher::default()
        .with("https://cdn/s0", ok(&[&scramble(b"fLaC")]))
        .with("https://cdn/s1", ok(&[b"junk"]))
        .with("https://cdn/file", ok(&[b"fLaC-plain"]));
    let mut sink = RecordingSink::default();

    let done = run(&session, &fetcher, &mut sink).await.unwrap();

    assert_eq!(done.route, LEGACY);
    assert_eq!(sink.contents(), b"fLaC-plain");
    assert_eq!(sink.discards(), 1);
}

#[tokio::test]
async fn a_missing_segment_reported_by_finish_falls_back() {
    struct Short;
    impl Decryptor for Short {
        fn feed(&mut self, _: usize, piece: &[u8]) -> Result<Vec<u8>, ServiceError> {
            Ok(piece.to_vec())
        }
        fn finish(&mut self) -> Result<Vec<u8>, ServiceError> {
            Err(ServiceError::Decrypt("2 of 3 segments".into()))
        }
    }
    let session = FakeSession::new(&[QBZ1, LEGACY])
        .route(QBZ1, || {
            Ok(segmented(QBZ1, &["https://cdn/s0"], Some(Box::new(Short))))
        })
        .route(LEGACY, || Ok(direct(LEGACY, "https://cdn/file", None)));
    let fetcher = FakeFetcher::default()
        .with("https://cdn/s0", ok(&[b"fLaC"]))
        .with("https://cdn/file", ok(&[b"fLaC-plain"]));
    let mut sink = RecordingSink::default();

    let done = run(&session, &fetcher, &mut sink).await.unwrap();

    assert_eq!(done.route, LEGACY);
    assert_eq!(sink.contents(), b"fLaC-plain");
}

#[tokio::test]
async fn unavailable_and_auth_stop_without_trying_another_route() {
    for error in [
        ServiceError::Unavailable("region".into()),
        ServiceError::Auth("token expired".into()),
    ] {
        let expected = error.clone();
        let session = FakeSession::new(&[LEGACY, QBZ1])
            .route(LEGACY, move || Err(error.clone()))
            .route(QBZ1, || panic!("should stop before qbz-1"));
        let fetcher = FakeFetcher::default();
        let mut sink = RecordingSink::default();

        let err = run(&session, &fetcher, &mut sink).await.unwrap_err();

        assert!(matches!(err, DownloadError::Stopped { .. }), "{err:?}");
        assert_eq!(err.attempts()[0].error, expected);
        assert_eq!(session.asked(), vec![LEGACY]);
    }
}

#[tokio::test]
async fn a_429_on_media_stops_and_keeps_retry_after() {
    let session = FakeSession::new(&[LEGACY, QBZ1])
        .route(LEGACY, || Ok(direct(LEGACY, "https://cdn/file", None)))
        .route(QBZ1, || panic!("a rate limit should not fall back"));
    let fetcher = FakeFetcher::default().with(
        "https://cdn/file",
        Answer::Body(429, vec![("Retry-After".into(), "30".into())], Vec::new()),
    );
    let mut sink = RecordingSink::default();

    let err = run(&session, &fetcher, &mut sink).await.unwrap_err();

    assert!(matches!(err, DownloadError::Stopped { .. }), "{err:?}");
    assert_eq!(
        err.attempts()[0].error,
        ServiceError::RateLimited {
            retry_after: Some(Duration::from_secs(30))
        }
    );
    assert_eq!(session.asked(), vec![LEGACY]);
}

#[tokio::test]
async fn when_every_route_fails_each_attempt_is_returned_in_order() {
    let session = FakeSession::new(&[LEGACY, QBZ1])
        .route(LEGACY, || Ok(direct(LEGACY, "https://cdn/a", None)))
        .route(QBZ1, || Err(ServiceError::Parse("no segments".into())));
    let fetcher = FakeFetcher::default().with("https://cdn/a", status(410));
    let mut sink = RecordingSink::default();

    let err = run(&session, &fetcher, &mut sink).await.unwrap_err();

    assert!(
        matches!(err, DownloadError::AllRoutesFailed { .. }),
        "{err:?}"
    );
    assert_eq!(routes_of(&err), vec![LEGACY, QBZ1]);
    assert_eq!(
        err.attempts()[0].error,
        ServiceError::RouteFailed("file: HTTP 410".into())
    );
    assert_eq!(
        err.attempts()[1].error,
        ServiceError::Parse("no segments".into())
    );
}

#[tokio::test]
async fn a_session_with_no_routes_is_an_error() {
    let session = FakeSession::new(&[]);
    let fetcher = FakeFetcher::default();
    let mut sink = RecordingSink::default();

    let err = run(&session, &fetcher, &mut sink).await.unwrap_err();

    assert!(matches!(err, DownloadError::NoRoutes), "{err:?}");
}

#[tokio::test]
async fn a_failing_write_stops_without_trying_another_route() {
    let session = FakeSession::new(&[LEGACY, QBZ1])
        .route(LEGACY, || Ok(direct(LEGACY, "https://cdn/file", None)))
        .route(QBZ1, || panic!("a disk error should not fall back"));
    let fetcher = FakeFetcher::default().with("https://cdn/file", ok(&[b"fLaC", b"-more"]));
    let mut sink = RecordingSink {
        fail_write: Some(2),
        ..Default::default()
    };

    let err = run(&session, &fetcher, &mut sink).await.unwrap_err();

    let DownloadError::Sink { source, attempts } = &err else {
        panic!("expected a sink error, got {err:?}");
    };
    assert_eq!(source.to_string(), "disk full");
    assert!(attempts.is_empty());
    assert_eq!(sink.discards(), 1, "the runner still discards");
    assert_eq!(session.asked(), vec![LEGACY]);
}

#[tokio::test]
async fn a_failing_write_is_reported_even_if_discard_fails_too() {
    let session =
        FakeSession::new(&[LEGACY]).route(LEGACY, || Ok(direct(LEGACY, "https://cdn/file", None)));
    let fetcher = FakeFetcher::default().with("https://cdn/file", ok(&[b"fLaC"]));
    let mut sink = RecordingSink {
        fail_write: Some(1),
        fail_discard: true,
        ..Default::default()
    };

    let err = run(&session, &fetcher, &mut sink).await.unwrap_err();

    let DownloadError::Sink { source, .. } = &err else {
        panic!("expected a sink error, got {err:?}");
    };
    assert_eq!(source.to_string(), "disk full", "the first error wins");
}

#[tokio::test]
async fn a_failing_discard_stops_before_the_next_route() {
    let session = FakeSession::new(&[QBZ1, LEGACY])
        .route(QBZ1, || {
            Ok(segmented(QBZ1, &["https://cdn/s0", "https://cdn/s1"], None))
        })
        .route(LEGACY, || panic!("must not start after a failed discard"));
    let fetcher = FakeFetcher::default()
        .with("https://cdn/s0", ok(&[b"init"]))
        .with("https://cdn/s1", status(403));
    let mut sink = RecordingSink {
        fail_discard: true,
        ..Default::default()
    };

    let err = run(&session, &fetcher, &mut sink).await.unwrap_err();

    let DownloadError::Sink { source, attempts } = &err else {
        panic!("expected a sink error, got {err:?}");
    };
    assert_eq!(source.to_string(), "cannot remove the part file");
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].route, QBZ1);
    assert_eq!(session.asked(), vec![QBZ1]);
}
