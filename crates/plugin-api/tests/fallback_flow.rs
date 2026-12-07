//! End-to-end check that the contract can express what Phase 0 found on Qobuz:
//! two routes, a direct file and encrypted segments, with automatic fallback.
//!
//! Everything here is fake and offline. `DemoPlugin` stands in for a service plugin: its
//! "legacy" route returns a direct file and its "enc" route returns segments scrambled with
//! a toy XOR cipher. `run_download` is a cut-down version of what the core's job engine will
//! do with any plugin: try each route in order and feed the bytes through the decryptor.

use audyne_plugin_api::{
    AudioFormat, Capabilities, Codec, Container, Credentials, Decryptor, DownloadPlan, HttpClient,
    HttpError, HttpRequest, HttpResponse, LoginInput, LoginMethod, MediaKind, MediaRef, Quality,
    Resolved, RouteId, Secret, ServiceError, ServiceInfo, ServicePlugin, ServiceSession, Source,
    TrackInfo, async_trait,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const LEGACY: RouteId = RouteId("legacy");
const ENC: RouteId = RouteId("enc");
const AUDIO: &[u8] = b"fLaC-header|frame-one|frame-two";
const XOR_KEY: u8 = 0x5a;

// ---------------------------------------------------------------- fake host HTTP client

/// Replays canned responses by URL and remembers what was asked for.
#[derive(Default)]
struct FakeHttp {
    routes: HashMap<String, HttpResponse>,
    seen: Mutex<Vec<String>>,
}

impl FakeHttp {
    fn with(mut self, url: &str, status: u16, body: &[u8]) -> Self {
        let resp = HttpResponse {
            status,
            headers: Vec::new(),
            body: body.to_vec(),
        };
        self.routes.insert(url.to_string(), resp);
        self
    }
}

#[async_trait]
impl HttpClient for FakeHttp {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        self.seen.lock().unwrap().push(request.url.clone());
        self.routes
            .get(&request.url)
            .cloned()
            .ok_or_else(|| HttpError::Network(format!("no fake for {}", request.url)))
    }
}

// ---------------------------------------------------------------- demo plugin

struct DemoPlugin;

#[async_trait]
impl ServicePlugin for DemoPlugin {
    fn info(&self) -> ServiceInfo {
        ServiceInfo {
            id: "demo",
            name: "Demo",
            login_methods: vec![LoginMethod::Token],
            capabilities: Capabilities {
                search: false,
                max_quality: Quality::HiRes192,
            },
        }
    }

    fn parse_url(&self, url: &str) -> Option<MediaRef> {
        let id = url.strip_prefix("https://demo.test/track/")?;
        Some(MediaRef {
            service: "demo".into(),
            kind: MediaKind::Track,
            id: id.to_string(),
        })
    }

    async fn login(
        &self,
        _http: Arc<dyn HttpClient>,
        input: LoginInput,
    ) -> Result<Credentials, ServiceError> {
        match input {
            LoginInput::Token(token) => Ok(Credentials {
                token,
                user_id: None,
                expires_at_unix: None,
            }),
            _ => Err(ServiceError::Unsupported("only token login".into())),
        }
    }

    async fn connect(
        &self,
        http: Arc<dyn HttpClient>,
        credentials: Credentials,
    ) -> Result<Box<dyn ServiceSession>, ServiceError> {
        if credentials.token.expose() != "good" {
            return Err(ServiceError::Auth("token rejected".into()));
        }
        Ok(Box::new(DemoSession { http }))
    }
}

struct DemoSession {
    http: Arc<dyn HttpClient>,
}

impl DemoSession {
    /// The demo API answers `{status}` for a plan request; the body is the media URL.
    async fn api(&self, path: &str) -> Result<HttpResponse, ServiceError> {
        Ok(self
            .http
            .send(HttpRequest::get(format!("https://api.demo.test/{path}")))
            .await?)
    }
}

#[async_trait]
impl ServiceSession for DemoSession {
    async fn resolve(&self, media: &MediaRef) -> Result<Resolved, ServiceError> {
        Ok(Resolved::Track(TrackInfo {
            id: media.id.clone(),
            title: "Demo track".into(),
            streamable: true,
            ..Default::default()
        }))
    }

    fn routes(&self) -> Vec<RouteId> {
        vec![LEGACY, ENC]
    }

    async fn plan(
        &self,
        track_id: &str,
        max_quality: Quality,
        route: RouteId,
    ) -> Result<DownloadPlan, ServiceError> {
        // Like a track with no 24/192 master: served at 24/96 at most.
        let quality = max_quality.min(Quality::HiRes96);
        let (bits, rate) = if quality == Quality::HiRes96 {
            (24, 96_000)
        } else {
            (16, 44_100)
        };
        let flac = AudioFormat {
            codec: Codec::Flac,
            container: Container::Flac,
            bit_depth: Some(bits),
            sample_rate_hz: Some(rate),
        };
        let resp = self.api(&format!("{route}/{track_id}")).await?;
        match resp.status {
            200 => {}
            410 => return Err(ServiceError::RouteFailed(format!("{route}: HTTP 410"))),
            451 => return Err(ServiceError::Unavailable("not in this region".into())),
            s => return Err(ServiceError::Parse(format!("{route}: HTTP {s}"))),
        }
        let media_url =
            String::from_utf8(resp.body).map_err(|e| ServiceError::Parse(e.to_string()))?;
        let source = if route == LEGACY {
            Source::Direct {
                request: HttpRequest::get(media_url),
                size: None,
                decryptor: None,
            }
        } else {
            Source::Segmented {
                segments: (0..3)
                    .map(|n| HttpRequest::get(format!("{media_url}/{n}")))
                    .collect(),
                decryptor: Some(Box::new(XorSegments::default())),
            }
        };
        Ok(DownloadPlan {
            track_id: track_id.to_string(),
            route,
            quality,
            format: flac,
            source,
        })
    }
}

/// Toy stand-in for qbz-1: segment 0 says how many audio segments follow (like the init
/// segment's length table), the rest are XOR-scrambled audio.
#[derive(Default)]
struct XorSegments {
    expected: Option<usize>,
    received: usize,
}

impl Decryptor for XorSegments {
    fn feed(&mut self, index: usize, piece: &[u8]) -> Result<Vec<u8>, ServiceError> {
        if index == 0 {
            let n = std::str::from_utf8(piece)
                .ok()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| ServiceError::Decrypt("bad init segment".into()))?;
            self.expected = Some(n);
            return Ok(Vec::new());
        }
        self.received += 1;
        Ok(piece.iter().map(|b| b ^ XOR_KEY).collect())
    }

    fn finish(&mut self) -> Result<Vec<u8>, ServiceError> {
        match self.expected {
            Some(n) if n == self.received => Ok(Vec::new()),
            Some(n) => Err(ServiceError::Decrypt(format!(
                "expected {n} audio segments, got {}",
                self.received
            ))),
            None => Err(ServiceError::Decrypt("no init segment".into())),
        }
    }
}

// ---------------------------------------------------------------- mini host

/// A finished download: which route served it, what it is, and the plain bytes.
#[derive(Debug)]
struct Done {
    route: RouteId,
    quality: Quality,
    format: AudioFormat,
    bytes: Vec<u8>,
}

/// What the core's job engine will do, minus retries, rate limits, progress and disk.
async fn run_download(
    http: &dyn HttpClient,
    session: &dyn ServiceSession,
    track_id: &str,
    max_quality: Quality,
) -> Result<Done, ServiceError> {
    let mut last_error = ServiceError::RouteFailed("no routes".into());
    for route in session.routes() {
        let result = match session.plan(track_id, max_quality, route).await {
            Ok(plan) => execute(http, plan).await,
            Err(e) => Err(e),
        };
        match result {
            Ok(done) => return Ok(done),
            Err(e) if e.try_next_route() => last_error = e,
            Err(e) => return Err(e),
        }
    }
    Err(last_error)
}

async fn execute(http: &dyn HttpClient, plan: DownloadPlan) -> Result<Done, ServiceError> {
    let (requests, mut decryptor) = match plan.source {
        Source::Direct {
            request, decryptor, ..
        } => (vec![request], decryptor),
        Source::Segmented {
            segments,
            decryptor,
        } => (segments, decryptor),
    };
    let mut out = Vec::new();
    for (i, request) in requests.into_iter().enumerate() {
        let resp = http.send(request).await?;
        if !resp.is_success() {
            // A media URL the route handed us does not work: that is the route's fault.
            return Err(ServiceError::RouteFailed(format!(
                "media HTTP {}",
                resp.status
            )));
        }
        match decryptor.as_mut() {
            Some(d) => out.extend(d.feed(i, &resp.body)?),
            None => out.extend(resp.body),
        }
    }
    if let Some(d) = decryptor.as_mut() {
        out.extend(d.finish()?);
    }
    Ok(Done {
        route: plan.route,
        quality: plan.quality,
        format: plan.format,
        bytes: out,
    })
}

fn scrambled(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().map(|b| b ^ XOR_KEY).collect()
}

/// Fake responses for the encrypted route: plan, init segment, two audio segments.
fn with_enc_route(http: FakeHttp) -> FakeHttp {
    let (first, second) = AUDIO.split_at(12);
    http.with(
        "https://api.demo.test/enc/7",
        200,
        b"https://cdn.demo.test/seg",
    )
    .with("https://cdn.demo.test/seg/0", 200, b"2")
    .with("https://cdn.demo.test/seg/1", 200, &scrambled(first))
    .with("https://cdn.demo.test/seg/2", 200, &scrambled(second))
}

async fn session_for(http: &Arc<FakeHttp>) -> Box<dyn ServiceSession> {
    let plugin: Box<dyn ServicePlugin> = Box::new(DemoPlugin);
    let creds = plugin
        .login(http.clone(), LoginInput::Token(Secret::new("good")))
        .await
        .unwrap();
    plugin.connect(http.clone(), creds).await.unwrap()
}

// ---------------------------------------------------------------- tests

#[tokio::test]
async fn direct_route_is_used_when_it_works() {
    let http = Arc::new(
        FakeHttp::default()
            .with(
                "https://api.demo.test/legacy/7",
                200,
                b"https://cdn.demo.test/file.flac",
            )
            .with("https://cdn.demo.test/file.flac", 200, AUDIO),
    );
    let session = session_for(&http).await;

    let done = run_download(&*http, &*session, "7", Quality::HiRes192)
        .await
        .unwrap();

    assert_eq!(done.route, LEGACY);
    assert_eq!(
        done.quality,
        Quality::HiRes96,
        "served below the tier asked for"
    );
    assert_eq!(done.format.bit_depth, Some(24));
    assert_eq!(done.format.sample_rate_hz, Some(96_000));
    assert_eq!(done.bytes, AUDIO);
}

#[tokio::test]
async fn retired_direct_route_falls_back_to_segments() {
    let http = Arc::new(with_enc_route(FakeHttp::default().with(
        "https://api.demo.test/legacy/7",
        410,
        b"",
    )));
    let session = session_for(&http).await;

    let done = run_download(&*http, &*session, "7", Quality::Cd)
        .await
        .unwrap();

    assert_eq!(done.route, ENC);
    assert_eq!(done.quality, Quality::Cd);
    assert_eq!(
        done.format.bit_depth,
        Some(16),
        "format matches the tier served"
    );
    assert_eq!(done.format.sample_rate_hz, Some(44_100));
    assert_eq!(done.bytes, AUDIO, "segments decrypted and joined in order");
}

#[tokio::test]
async fn failure_during_download_also_falls_back() {
    // Planning works, but the file URL it hands out is refused when the host fetches it.
    let http = Arc::new(with_enc_route(
        FakeHttp::default()
            .with(
                "https://api.demo.test/legacy/7",
                200,
                b"https://cdn.demo.test/file.flac",
            )
            .with("https://cdn.demo.test/file.flac", 403, b""),
    ));
    let session = session_for(&http).await;

    let done = run_download(&*http, &*session, "7", Quality::Cd)
        .await
        .unwrap();

    assert_eq!(done.route, ENC);
    assert_eq!(done.bytes, AUDIO);
}

#[tokio::test]
async fn missing_segment_is_caught_by_the_decryptor() {
    let http = Arc::new(
        FakeHttp::default()
            .with("https://api.demo.test/legacy/7", 410, b"")
            .with(
                "https://api.demo.test/enc/7",
                200,
                b"https://cdn.demo.test/seg",
            )
            // The init segment promises 3 audio segments but the plan only lists 2.
            .with("https://cdn.demo.test/seg/0", 200, b"3")
            .with("https://cdn.demo.test/seg/1", 200, b"a")
            .with("https://cdn.demo.test/seg/2", 200, b"b"),
    );
    let session = session_for(&http).await;

    let err = run_download(&*http, &*session, "7", Quality::Cd)
        .await
        .unwrap_err();

    assert!(matches!(err, ServiceError::Decrypt(_)), "got {err:?}");
}

#[tokio::test]
async fn unavailable_track_stops_without_trying_other_routes() {
    let http = Arc::new(with_enc_route(FakeHttp::default().with(
        "https://api.demo.test/legacy/7",
        451,
        b"",
    )));
    let session = session_for(&http).await;

    let err = run_download(&*http, &*session, "7", Quality::Cd)
        .await
        .unwrap_err();

    assert!(matches!(err, ServiceError::Unavailable(_)), "got {err:?}");
    let seen = http.seen.lock().unwrap();
    assert!(
        !seen.iter().any(|u| u.contains("/enc/")),
        "second route was tried: {seen:?}"
    );
}

#[tokio::test]
async fn bad_credentials_are_an_auth_error() {
    let http: Arc<dyn HttpClient> = Arc::new(FakeHttp::default());
    let creds = Credentials {
        token: Secret::new("expired"),
        user_id: None,
        expires_at_unix: None,
    };
    let err = DemoPlugin.connect(http, creds).await.err().unwrap();
    assert!(matches!(err, ServiceError::Auth(_)));
}

#[test]
fn urls_are_recognised_without_network() {
    let media = DemoPlugin.parse_url("https://demo.test/track/7").unwrap();
    assert_eq!(media.kind, MediaKind::Track);
    assert_eq!(media.id, "7");
    assert!(
        DemoPlugin
            .parse_url("https://elsewhere.test/track/7")
            .is_none()
    );
}
