//! `audyne download <Qobuz track URL>`, end to end against recorded Qobuz responses (AUD-8).
//!
//! The whole path runs: link parsing, email and password sign-in, the token check, the track
//! lookup, the routes (legacy first, qbz-1 as the fallback), the download runner and the file
//! sink. Only the network is fake: a fake HTTP client answers with the Qobuz plugin's recorded
//! fixtures, and a fake CDN serves a small real FLAC (`tests/fixtures/tone.flac`), plainly or
//! encrypted as qbz-1 segments. Each test checks that the saved file decodes start to finish.

// The Qobuz plugin's own test helpers, so both crates fake Qobuz the same way.
#[allow(dead_code)]
#[path = "../../qobuz/tests/common/fake_http.rs"]
mod fake_http;
#[allow(dead_code)]
#[path = "../../qobuz/tests/common/qbz1.rs"]
mod qbz1;

use audyne_cli::{CliError, DownloadRequest, PasswordSignIn, download};
use audyne_engine::{MediaBody, MediaFetcher};
use audyne_plugin_api::{
    HttpError, HttpRequest, MediaKind, Quality, RouteId, Secret, ServiceError, async_trait,
};
use audyne_qobuz::QobuzPlugin;
use fake_http::FakeHttp;
use qbz1::{self as q, CONTENT_KEY, INFOS, SESSION_KEY};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const API: &str = "https://www.qobuz.com/api.json/0.2/";
const LOGIN_PAGE: &str = "https://play.qobuz.com/login";
const BUNDLE: &str = "https://play.qobuz.com/resources/8.3.0-b029/bundle.js";
const LOGIN_HTML: &str =
    r#"<html><script src="https://play.qobuz.com/resources/8.3.0-b029/bundle.js"></script>"#;
/// The track in `synthetic-track-get.json`.
const TRACK_LINK: &str = "https://open.qobuz.com/track/100000001";
const SAVED_NAME: &str = "Example Artist - Example Song (Remastered 2011).flac";
const SEGMENTS: &str = "https://streaming.example/file?seg=$SEGMENT$&hmac=made-up";

fn url(endpoint: &str) -> String {
    format!("{API}{endpoint}")
}

fn tone() -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.flac")).unwrap()
}

/// The body of one of the Qobuz plugin's recorded responses, edited where a test needs it.
fn body(name: &str, edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../qobuz/tests/fixtures")
        .join(name);
    let recorded: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut value = recorded["body"].clone();
    edit(&mut value);
    serde_json::to_vec(&value).unwrap()
}

/// The plain file's link, as the recorded getFileUrl answer gives it.
fn legacy_file_url() -> String {
    let fixture = body("get-file-url-fmt27.json", |_| {});
    let value: Value = serde_json::from_slice(&fixture).unwrap();
    value["url"].as_str().unwrap().to_string()
}

/// A web player bundle with a made-up app id and one made-up region secret, hidden the way
/// the real one hides them (see the plugin's routes tests).
fn bundle_js() -> String {
    let encoded = "bWFkZS11cC1zZWNyZXQtbG9uZG9uLTAxMjM0NTY3ODk=";
    let (seed, info) = encoded.split_at(20);
    let junk = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQR";
    format!(
        r#"x={{production:{{api:{{appId:"123456789",appSecret:"s"}}}}}};m.initialSeed("{seed}",window.utimezone.london);zones=[{{offset:"GMT+00:00",name:"Europe/London",info:"{info}",extras:"{junk}"}}]"#
    )
}

/// Qobuz with a web player, a sign-in that works, the track's metadata, and whatever `more`
/// adds for the routes.
fn qobuz(more: impl FnOnce(FakeHttp) -> FakeHttp) -> Arc<FakeHttp> {
    let base = FakeHttp::new()
        .on(LOGIN_PAGE, 200, LOGIN_HTML)
        .on(BUNDLE, 200, bundle_js())
        .on(
            &url("user/login"),
            200,
            r#"{"user_auth_token":"made-up-token","user":{"id":42}}"#,
        )
        .on(
            &url("track/get"),
            200,
            body("synthetic-track-get.json", |_| {}),
        );
    Arc::new(more(base))
}

fn legacy_ok(http: FakeHttp) -> FakeHttp {
    http.on(
        &url("track/getFileUrl"),
        200,
        body("get-file-url-fmt27.json", |_| {}),
    )
}

fn legacy_refused(http: FakeHttp) -> FakeHttp {
    http.on(
        &url("track/getFileUrl"),
        400,
        body("get-file-url-bad-signature.json", |_| {}),
    )
}

/// qbz-1 answering with `stream`: the recorded `session/start` and `file/url`, with made-up
/// keys and the fake CDN's segment links.
fn qbz1_serving(stream: &q::Stream) -> impl FnOnce(FakeHttp) -> FakeHttp {
    let audio_segments = stream.segments.len() - 1;
    move |http| {
        http.on(
            &url("session/start"),
            200,
            body("session-start.json", |b| {
                b["session_id"] = json!("made-up-session");
                b["infos"] = json!(INFOS);
                b["expires_at"] = json!(4_000_000_000u64);
            }),
        )
        .on(
            &url("file/url"),
            200,
            body("file-url-fmt27.json", |b| {
                b["key"] = json!(q::wrapped_key(&CONTENT_KEY, &SESSION_KEY));
                b["url_template"] = json!(SEGMENTS);
                b["n_segments"] = json!(audio_segments);
            }),
        )
    }
}

/// `flac` packed the way qbz-1 serves it: its header in the init segment, then its audio in
/// three segments of encrypted frames, one frame left clear as Qobuz sometimes does.
fn qbz1_stream_of(flac: &[u8]) -> q::Stream {
    let header_len = flac_header_len(flac);
    let (header, audio) = flac.split_at(header_len);
    let third = audio.len() / 3;
    let groups: Vec<Vec<q::Frame>> = vec![
        vec![
            q::encrypted(audio[..third / 2].to_vec()),
            q::clear(audio[third / 2..third].to_vec()),
        ],
        vec![q::encrypted(audio[third..2 * third].to_vec())],
        vec![q::encrypted(audio[2 * third..].to_vec())],
    ];
    let lens: Vec<u32> = groups
        .iter()
        .map(|g| g.iter().map(|f| f.plain.len() as u32).sum())
        .collect();
    let mut segments = vec![q::init_segment(header, &lens)];
    for (i, group) in groups.iter().enumerate() {
        segments.push(q::audio_segment(group, &CONTENT_KEY, i as u8 + 1));
    }
    q::Stream {
        segments,
        flac: flac.to_vec(),
    }
}

/// Where a FLAC's metadata blocks end and its first audio frame starts.
fn flac_header_len(flac: &[u8]) -> usize {
    assert_eq!(&flac[..4], b"fLaC");
    let mut at = 4;
    loop {
        let last = flac[at] & 0x80 != 0;
        let len = u32::from_be_bytes([0, flac[at + 1], flac[at + 2], flac[at + 3]]) as usize;
        at += 4 + len;
        if last {
            return at;
        }
    }
}

/// Media bytes by full URL, handed out in two pieces each.
#[derive(Default)]
struct FakeCdn {
    files: HashMap<String, (u16, Vec<u8>)>,
    opened: Mutex<Vec<String>>,
}

impl FakeCdn {
    fn on(mut self, url: &str, status: u16, body: Vec<u8>) -> Self {
        self.files.insert(url.to_string(), (status, body));
        self
    }

    fn with_stream(self, stream: &q::Stream) -> Self {
        stream
            .segments
            .iter()
            .enumerate()
            .fold(self, |cdn, (n, segment)| {
                cdn.on(
                    &SEGMENTS.replace("$SEGMENT$", &n.to_string()),
                    200,
                    segment.clone(),
                )
            })
    }
}

#[async_trait]
impl MediaFetcher for FakeCdn {
    async fn open(&self, request: HttpRequest) -> Result<Box<dyn MediaBody>, HttpError> {
        self.opened.lock().unwrap().push(request.url.clone());
        let (status, body) = self
            .files
            .get(&request.url)
            .cloned()
            .ok_or_else(|| HttpError::Network("no fake media for this link".into()))?;
        let half = body.len() / 2;
        let mut pieces = vec![body[half..].to_vec(), body[..half].to_vec()];
        pieces.retain(|p| !p.is_empty());
        Ok(Box::new(CdnBody { status, pieces }))
    }
}

struct CdnBody {
    status: u16,
    pieces: Vec<Vec<u8>>,
}

#[async_trait]
impl MediaBody for CdnBody {
    fn status(&self) -> u16 {
        self.status
    }

    fn header(&self, _name: &str) -> Option<String> {
        None
    }

    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, HttpError> {
        Ok(self.pieces.pop())
    }
}

fn signed_in() -> PasswordSignIn {
    PasswordSignIn::new(
        Some("someone@example.com".into()),
        Some(Secret::new("made-up-password")),
    )
}

async fn run(
    http: &Arc<FakeHttp>,
    cdn: &FakeCdn,
    link: &str,
    out: &Path,
) -> Result<audyne_cli::Saved, CliError> {
    download(
        &QobuzPlugin::new(),
        http.clone(),
        cdn,
        &signed_in(),
        DownloadRequest {
            url: link,
            out_dir: out,
            max_quality: Quality::HiRes192,
        },
    )
    .await
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Decodes the whole file and checks the samples against the MD5 its STREAMINFO carries,
/// which is how a FLAC says what its audio should decode to.
fn assert_plays_start_to_finish(path: &Path) {
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[..4], b"fLaC", "the saved file is a FLAC");
    let mut reader = claxon::FlacReader::new(Cursor::new(bytes)).expect("a valid FLAC header");
    let info = reader.streaminfo();
    assert_eq!(info.bits_per_sample, 16);
    let mut digest = md5::Context::new();
    let mut samples = 0u64;
    for sample in reader.samples() {
        let sample = sample.expect("every frame decodes");
        digest.consume((sample as i16).to_le_bytes());
        samples += 1;
    }
    assert_eq!(
        samples,
        info.samples.unwrap() * u64::from(info.channels),
        "every sample decoded"
    );
    assert_eq!(
        Some(digest.finalize().0),
        info.md5sum.into(),
        "the decoded audio matches its MD5"
    );
}

// ------------------------------------------------------------- the whole download

#[tokio::test]
async fn a_track_link_is_saved_as_a_flac_through_the_plain_file() {
    let out = tempfile::tempdir().unwrap();
    let http = qobuz(legacy_ok);
    let cdn = FakeCdn::default().on(&legacy_file_url(), 200, tone());

    let saved = run(&http, &cdn, TRACK_LINK, out.path()).await.unwrap();

    assert_eq!(saved.path, out.path().join(SAVED_NAME));
    assert_eq!(saved.downloaded.route, RouteId("legacy"));
    assert_eq!(names_in(out.path()), [SAVED_NAME]);
    assert_eq!(std::fs::read(&saved.path).unwrap(), tone());
    assert_plays_start_to_finish(&saved.path);
}

#[tokio::test]
async fn when_the_plain_file_is_refused_the_track_is_saved_through_qbz1() {
    let out = tempfile::tempdir().unwrap();
    let stream = qbz1_stream_of(&tone());
    let http = qobuz(|h| qbz1_serving(&stream)(legacy_refused(h)));
    let cdn = FakeCdn::default().with_stream(&stream);

    let saved = run(&http, &cdn, TRACK_LINK, out.path()).await.unwrap();

    assert_eq!(saved.downloaded.route, RouteId("qbz-1"));
    assert_eq!(names_in(out.path()), [SAVED_NAME]);
    assert_eq!(
        std::fs::read(&saved.path).unwrap(),
        tone(),
        "decrypted whole"
    );
    assert_plays_start_to_finish(&saved.path);
}

#[tokio::test]
async fn the_download_asks_for_the_best_quality_by_default() {
    // "The best the account allows": the CLI asks for the top tier and Qobuz serves what the
    // account may have. Format 27 is Qobuz's top tier.
    let out = tempfile::tempdir().unwrap();
    let http = qobuz(legacy_ok);
    let cdn = FakeCdn::default().on(&legacy_file_url(), 200, tone());

    run(&http, &cdn, TRACK_LINK, out.path()).await.unwrap();

    let query = http.last_query(&url("track/getFileUrl"));
    assert!(
        query.contains(&("format_id".into(), "27".into())),
        "{query:?}"
    );
}

#[tokio::test]
async fn the_output_folder_is_created_when_missing() {
    let out = tempfile::tempdir().unwrap();
    let nested: PathBuf = out.path().join("Music").join("Qobuz");
    let http = qobuz(legacy_ok);
    let cdn = FakeCdn::default().on(&legacy_file_url(), 200, tone());

    let saved = run(&http, &cdn, TRACK_LINK, &nested).await.unwrap();

    assert_eq!(saved.path, nested.join(SAVED_NAME));
}

#[tokio::test]
async fn a_download_no_route_can_finish_leaves_no_file() {
    // getFileUrl refuses and qbz-1's streaming session never answers.
    let out = tempfile::tempdir().unwrap();
    let http = qobuz(legacy_refused);
    let cdn = FakeCdn::default();

    let error = run(&http, &cdn, TRACK_LINK, out.path()).await.unwrap_err();

    assert!(matches!(error, CliError::Download(_)), "{error:?}");
    assert!(
        names_in(out.path()).is_empty(),
        "{:?}",
        names_in(out.path())
    );
}

// ------------------------------------------------------------- clear errors, not crashes

#[tokio::test]
async fn a_link_from_another_site_is_refused_before_any_request() {
    let out = tempfile::tempdir().unwrap();
    let http = qobuz(legacy_ok);
    for link in [
        "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC",
        "https://example.com/track/123",
        "not a link at all",
        "",
    ] {
        let error = run(&http, &FakeCdn::default(), link, out.path())
            .await
            .unwrap_err();
        assert!(
            matches!(error, CliError::NotATrackLink),
            "{link}: {error:?}"
        );
        assert!(error.to_string().contains("Qobuz track link"), "{error}");
    }
    assert!(http.requests().is_empty(), "nothing was sent");
}

#[tokio::test]
async fn a_malformed_qobuz_link_is_refused_before_any_request() {
    let out = tempfile::tempdir().unwrap();
    let http = qobuz(legacy_ok);
    for link in [
        "https://open.qobuz.com/track/",
        "https://open.qobuz.com/",
        "https://open.qobuz.com/track/12%2F34",
        "https://www.qobuz.com/us-en/genre/rock",
    ] {
        let error = run(&http, &FakeCdn::default(), link, out.path())
            .await
            .unwrap_err();
        assert!(
            matches!(error, CliError::NotATrackLink),
            "{link}: {error:?}"
        );
    }
    assert!(http.requests().is_empty(), "nothing was sent");
}

#[tokio::test]
async fn an_album_link_is_turned_away_before_sign_in() {
    let out = tempfile::tempdir().unwrap();
    let http = qobuz(legacy_ok);

    let error = run(
        &http,
        &FakeCdn::default(),
        "https://open.qobuz.com/album/0060253780971",
        out.path(),
    )
    .await
    .unwrap_err();

    assert!(
        matches!(error, CliError::NotATrack(MediaKind::Album)),
        "{error:?}"
    );
    assert!(error.to_string().contains("one track"), "{error}");
    assert!(http.requests().is_empty(), "nothing was sent");
}

#[tokio::test]
async fn a_refused_sign_in_says_so_and_saves_nothing() {
    let out = tempfile::tempdir().unwrap();
    let http = Arc::new(
        FakeHttp::new()
            .on(LOGIN_PAGE, 200, LOGIN_HTML)
            .on(BUNDLE, 200, bundle_js())
            .on(
                &url("user/login"),
                401,
                r#"{"status":"error","code":401,"message":"Invalid username/email and password combination"}"#,
            ),
    );

    let error = run(&http, &FakeCdn::default(), TRACK_LINK, out.path())
        .await
        .unwrap_err();

    assert!(
        matches!(error, CliError::SignIn(ServiceError::Auth(_))),
        "{error:?}"
    );
    assert!(error.to_string().contains("sign in"), "{error}");
    assert!(names_in(out.path()).is_empty());
}

#[tokio::test]
async fn errors_never_show_the_password_or_token() {
    let out = tempfile::tempdir().unwrap();
    let http = qobuz(legacy_refused);

    let error = run(&http, &FakeCdn::default(), TRACK_LINK, out.path())
        .await
        .unwrap_err();

    let shown = format!("{error} {error:?}");
    assert!(!shown.contains("made-up-password"), "{shown}");
    assert!(!shown.contains("made-up-token"), "{shown}");
}
