//! Qobuz's two download routes (AUD-11, R-15, ADR 0004).
//!
//! `routes()` lists legacy first and qbz-1 second; `plan()` turns each into a `DownloadPlan`:
//!
//! - **legacy**: `track/getFileUrl`, signed with a region secret from the web player's bundle,
//!   gives one plain file (`Source::Direct`).
//! - **qbz-1**: `session/start` (signed with Qobuz's constant) then `file/url` gives encrypted
//!   segments (`Source::Segmented`) and a decryptor.
//!
//! The fake HTTP client answers with the recorded fixtures, edited where a test needs a
//! made-up value in place of a redacted one. Signatures are checked by recomputing them from
//! the request's own `request_ts`.

mod common;

use audyne_engine::{MediaBody, MediaFetcher, Sink, download_track};
use audyne_plugin_api::{
    Codec, Container, Credentials, DownloadPlan, HttpError, HttpRequest, Method, Quality, RouteId,
    Secret, ServiceError, ServicePlugin, ServiceSession, Source, async_trait,
};
use audyne_qobuz::QobuzPlugin;
use common::fake_http::{FakeHttp, query_of};
use common::qbz1::{self as q, CONTENT_KEY, INFOS, SESSION_KEY};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};

const API: &str = "https://www.qobuz.com/api.json/0.2/";
const LOGIN_PAGE: &str = "https://play.qobuz.com/login";
const BUNDLE: &str = "https://play.qobuz.com/resources/8.3.0-b029/bundle.js";
const LOGIN_HTML: &str =
    r#"<html><script src="https://play.qobuz.com/resources/8.3.0-b029/bundle.js"></script>"#;

const LEGACY: RouteId = RouteId("legacy");
const QBZ1: RouteId = RouteId("qbz-1");
const TRACK: &str = "394845155";

/// The constant both qbz-1 calls are signed with (the web player's `QBZ_IKM`).
const IKM_HEX: &str = "abb21364945c0583309667d13ca3d93a";
const BERLIN: &str = "made-up-secret-berlin-0123456789";
const LONDON: &str = "made-up-secret-london-0123456789";

fn url(endpoint: &str) -> String {
    format!("{API}{endpoint}")
}

/// A bundle with the production app id and two region secrets, Berlin then London, hidden
/// the way the web player hides them: base64url(secret) split across `initialSeed`, `info`
/// and `extras`, followed by 44 characters that are not part of it.
fn bundle_js() -> String {
    let junk = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQR";
    let region = |tz: &str, city: &str, encoded: &str| {
        let (seed, info) = encoded.split_at(20);
        (
            format!(r#"m.initialSeed("{seed}",window.utimezone.{tz})"#),
            format!(r#"{{offset:"GMT+01:00",name:"Europe/{city}",info:"{info}",extras:"{junk}"}}"#),
        )
    };
    let berlin = region(
        "berlin",
        "Berlin",
        "bWFkZS11cC1zZWNyZXQtYmVybGluLTAxMjM0NTY3ODk=",
    );
    let london = region(
        "london",
        "London",
        "bWFkZS11cC1zZWNyZXQtbG9uZG9uLTAxMjM0NTY3ODk=",
    );
    format!(
        r#"x={{production:{{api:{{appId:"123456789",appSecret:"s"}}}}}};{};{};zones=[{},{}]"#,
        berlin.0, london.0, berlin.1, london.1
    )
}

fn body(name: &str, edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut value = common::load(name)["body"].clone();
    edit(&mut value);
    serde_json::to_vec(&value).unwrap()
}

fn md5_hex(text: &str) -> String {
    format!("{:x}", md5::compute(text.as_bytes()))
}

fn param(request: &HttpRequest, name: &str) -> Option<String> {
    let mut pairs = query_of(&request.url);
    if let Some(audyne_plugin_api::Body::Form(form)) = &request.body {
        pairs.extend(form.iter().cloned());
    }
    pairs.into_iter().find(|(n, _)| n == name).map(|(_, v)| v)
}

fn header<'a>(request: &'a HttpRequest, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// The getFileUrl signature for this request, made with `secret`.
fn legacy_sig(request: &HttpRequest, secret: &str) -> String {
    let p = |n| param(request, n).unwrap_or_default();
    md5_hex(&format!(
        "trackgetFileUrlformat_id{}intentstreamtrack_id{}{}{secret}",
        p("format_id"),
        p("track_id"),
        p("request_ts")
    ))
}

fn signed_with(secret: &'static str) -> impl Fn(&HttpRequest) -> bool + Send + Sync {
    move |r| param(r, "request_sig") == Some(legacy_sig(r, secret))
}

const BAD_SIGNATURE: &str = r#"{"status":"error","code":400,"message":"Invalid Request Signature parameter (request_sig)"}"#;

/// Qobuz with a web player, a working token, and whatever `more` adds.
fn qobuz(more: impl FnOnce(FakeHttp) -> FakeHttp) -> FakeHttp {
    let base = FakeHttp::new()
        .on(LOGIN_PAGE, 200, LOGIN_HTML)
        .on(BUNDLE, 200, bundle_js())
        .on(
            &url("user/login"),
            200,
            r#"{"user_auth_token":"made-up-token","user":{"id":42}}"#,
        );
    more(base)
}

async fn session(http: &Arc<FakeHttp>) -> Box<dyn ServiceSession> {
    let credentials = Credentials {
        token: Secret::new("made-up-token"),
        user_id: Some("42".into()),
        expires_at_unix: None,
    };
    QobuzPlugin::new()
        .connect(http.clone(), credentials)
        .await
        .expect("connect succeeds")
}

/// A getFileUrl answer that signs only with London, like an account outside Germany.
fn legacy_ok(http: FakeHttp) -> FakeHttp {
    http.on_if(
        &url("track/getFileUrl"),
        signed_with(LONDON),
        200,
        body("get-file-url-fmt27.json", |_| {}),
    )
    .on(&url("track/getFileUrl"), 400, BAD_SIGNATURE)
}

// ------------------------------------------------------------- the routes

#[tokio::test]
async fn legacy_first_then_qbz1() {
    let http = Arc::new(qobuz(|h| h));
    assert_eq!(session(&http).await.routes(), [LEGACY, QBZ1]);
}

// ------------------------------------------------------------- legacy: track/getFileUrl

#[tokio::test]
async fn legacy_plans_one_plain_file() {
    let http = Arc::new(qobuz(legacy_ok));
    let plan = session(&http)
        .await
        .plan(TRACK, Quality::HiRes192, LEGACY)
        .await
        .unwrap();

    assert_eq!(plan.route, LEGACY);
    assert_eq!(plan.track_id, TRACK);
    assert_eq!(plan.quality, Quality::HiRes192);
    assert_eq!(plan.format.codec, Codec::Flac);
    assert_eq!(plan.format.container, Container::Flac);
    assert_eq!(plan.format.bit_depth, Some(24));
    assert_eq!(plan.format.sample_rate_hz, Some(192_000));
    let Source::Direct {
        request, decryptor, ..
    } = plan.source
    else {
        panic!("expected a direct file, got {:?}", plan.source);
    };
    assert!(decryptor.is_none(), "the legacy file is not encrypted");
    assert_eq!(request.method, Method::Get);
    assert!(
        request
            .url
            .starts_with("https://streaming-qobuz-std.akamaized.net/file?")
    );
}

#[tokio::test]
async fn legacy_signs_the_request_with_a_region_secret() {
    let http = Arc::new(qobuz(legacy_ok));
    session(&http)
        .await
        .plan(TRACK, Quality::HiRes192, LEGACY)
        .await
        .unwrap();

    let call = http
        .requests()
        .into_iter()
        .rfind(|r| r.url.starts_with(&url("track/getFileUrl")))
        .unwrap();
    assert_eq!(param(&call, "track_id").as_deref(), Some(TRACK));
    assert_eq!(param(&call, "format_id").as_deref(), Some("27"));
    assert_eq!(param(&call, "intent").as_deref(), Some("stream"));
    assert_eq!(param(&call, "request_sig"), Some(legacy_sig(&call, LONDON)));
    assert_eq!(header(&call, "X-App-Id"), Some("123456789"));
    assert_eq!(header(&call, "X-User-Auth-Token"), Some("made-up-token"));
}

#[tokio::test]
async fn legacy_asks_for_the_format_of_the_quality_ceiling() {
    for (ceiling, format_id) in [
        (Quality::Lossy320, "5"),
        (Quality::Cd, "6"),
        (Quality::HiRes96, "7"),
        (Quality::HiRes192, "27"),
    ] {
        let http = Arc::new(qobuz(|h| {
            h.on(
                &url("track/getFileUrl"),
                200,
                body("get-file-url-fmt27.json", |_| {}),
            )
        }));
        session(&http)
            .await
            .plan(TRACK, ceiling, LEGACY)
            .await
            .unwrap();
        let call = http.requests().pop().unwrap();
        assert_eq!(
            param(&call, "format_id").as_deref(),
            Some(format_id),
            "{ceiling:?}"
        );
    }
}

#[tokio::test]
async fn legacy_reports_the_quality_qobuz_actually_serves() {
    // Asked for 24/192, served 16/44.1 (format 6): a normal answer, not an error (R-14).
    let http = Arc::new(qobuz(|h| {
        h.on(
            &url("track/getFileUrl"),
            200,
            body("get-file-url-fmt6.json", |_| {}),
        )
    }));
    let plan = session(&http)
        .await
        .plan(TRACK, Quality::HiRes192, LEGACY)
        .await
        .unwrap();
    assert_eq!(plan.quality, Quality::Cd);
    assert_eq!(plan.format.bit_depth, Some(16));
}

#[tokio::test]
async fn legacy_reports_24_96_served_under_format_27_as_hires96() {
    // A track with no 24/192 master comes back under format 27 at 24/96.
    let http = Arc::new(qobuz(|h| {
        h.on(
            &url("track/getFileUrl"),
            200,
            body("get-file-url-fmt27.json", |b| {
                b["sampling_rate"] = json!(96)
            }),
        )
    }));
    let plan = session(&http)
        .await
        .plan(TRACK, Quality::HiRes192, LEGACY)
        .await
        .unwrap();
    assert_eq!(plan.quality, Quality::HiRes96);
}

#[tokio::test]
async fn legacy_remembers_the_secret_that_worked() {
    let http = Arc::new(qobuz(legacy_ok));
    let session = session(&http).await;
    let before = http.count(BUNDLE); // connect read it once, for the app id
    for _ in 0..3 {
        session
            .plan(TRACK, Quality::HiRes192, LEGACY)
            .await
            .unwrap();
    }
    assert_eq!(http.count(BUNDLE) - before, 1, "the secrets are read once");
    // Berlin, first in the bundle, is tried once and refused; London then signs all three.
    let signed: Vec<bool> = http
        .requests()
        .iter()
        .filter(|r| r.url.starts_with(&url("track/getFileUrl")))
        .map(|r| param(r, "request_sig") == Some(legacy_sig(r, BERLIN)))
        .collect();
    assert_eq!(signed, [true, false, false, false], "signed with Berlin?");
}

#[tokio::test]
async fn legacy_with_no_working_secret_tries_the_next_route() {
    let http = Arc::new(qobuz(|h| {
        h.on(&url("track/getFileUrl"), 400, BAD_SIGNATURE)
    }));
    let error = session(&http)
        .await
        .plan(TRACK, Quality::HiRes192, LEGACY)
        .await
        .unwrap_err();
    assert!(matches!(error, ServiceError::RouteFailed(_)), "{error:?}");
    assert!(error.try_next_route());
    assert_eq!(
        http.count(&url("track/getFileUrl")),
        2,
        "each secret tried once"
    );
}

#[tokio::test]
async fn a_retired_get_file_url_tries_the_next_route() {
    let http = Arc::new(qobuz(|h| h.on(&url("track/getFileUrl"), 410, "")));
    let error = session(&http)
        .await
        .plan(TRACK, Quality::HiRes192, LEGACY)
        .await
        .unwrap_err();
    assert!(error.try_next_route(), "{error:?}");
}

#[tokio::test]
async fn a_get_file_url_that_answers_403_tries_the_next_route() {
    // ADR 0004: a blocked legacy endpoint must not stop qbz-1 from being tried.
    let http = Arc::new(qobuz(|h| h.on(&url("track/getFileUrl"), 403, "")));
    let error = session(&http)
        .await
        .plan(TRACK, Quality::HiRes192, LEGACY)
        .await
        .unwrap_err();
    assert!(matches!(error, ServiceError::RouteFailed(_)), "{error:?}");
}

#[tokio::test]
async fn a_get_file_url_that_answers_401_means_sign_in_again() {
    let http = Arc::new(qobuz(|h| {
        h.on(
            &url("track/getFileUrl"),
            401,
            r#"{"status":"error","code":401,"message":"User authentication is required."}"#,
        )
    }));
    let error = session(&http)
        .await
        .plan(TRACK, Quality::HiRes192, LEGACY)
        .await
        .unwrap_err();
    assert!(matches!(error, ServiceError::Auth(_)), "{error:?}");
}

#[tokio::test]
async fn a_bundle_without_secrets_tries_the_next_route() {
    let http = Arc::new(
        FakeHttp::new()
            .on(LOGIN_PAGE, 200, LOGIN_HTML)
            .on(BUNDLE, 200, r#"x={production:{api:{appId:"123456789"}}}"#)
            .on(
                &url("user/login"),
                200,
                r#"{"user_auth_token":"t","user":{"id":42}}"#,
            ),
    );
    let error = session(&http)
        .await
        .plan(TRACK, Quality::HiRes192, LEGACY)
        .await
        .unwrap_err();
    assert!(error.try_next_route(), "{error:?}");
}

#[tokio::test]
async fn a_bundle_without_secrets_is_read_once_per_session() {
    // Each later download goes straight to qbz-1 instead of fetching the web player again.
    let http = Arc::new(
        FakeHttp::new()
            .on(LOGIN_PAGE, 200, LOGIN_HTML)
            .on(BUNDLE, 200, r#"x={production:{api:{appId:"123456789"}}}"#)
            .on(
                &url("user/login"),
                200,
                r#"{"user_auth_token":"t","user":{"id":42}}"#,
            ),
    );
    let session = session_with_app_id(&http).await;
    for _ in 0..2 {
        let error = session
            .plan(TRACK, Quality::HiRes192, LEGACY)
            .await
            .unwrap_err();
        assert!(error.try_next_route(), "{error:?}");
    }
    assert_eq!(http.count(BUNDLE), 1);
}

#[tokio::test]
async fn secrets_that_all_fail_are_read_again_for_the_next_download() {
    // The web player may have changed its secrets since the session started.
    let http = Arc::new(qobuz(|h| {
        h.on(&url("track/getFileUrl"), 400, BAD_SIGNATURE)
    }));
    let session = session_with_app_id(&http).await;
    for _ in 0..2 {
        let error = session
            .plan(TRACK, Quality::HiRes192, LEGACY)
            .await
            .unwrap_err();
        assert!(error.try_next_route(), "{error:?}");
    }
    assert_eq!(http.count(BUNDLE), 2);
}

#[tokio::test]
async fn secrets_that_work_are_read_once_per_session() {
    let http = Arc::new(qobuz(legacy_ok));
    let session = session_with_app_id(&http).await;
    for _ in 0..2 {
        session
            .plan(TRACK, Quality::HiRes192, LEGACY)
            .await
            .unwrap();
    }
    assert_eq!(http.count(BUNDLE), 1);
}

#[tokio::test]
async fn an_unreachable_web_player_tries_the_next_route() {
    // No answer at all for the login page: the fake fails it as a network error.
    let http = Arc::new(FakeHttp::new().on(
        &url("user/login"),
        200,
        r#"{"user_auth_token":"t","user":{"id":42}}"#,
    ));
    let error = session_with_app_id(&http)
        .await
        .plan(TRACK, Quality::HiRes192, LEGACY)
        .await
        .unwrap_err();
    assert!(matches!(error, ServiceError::RouteFailed(_)), "{error:?}");
}

/// A session whose plugin was given the app id, so connecting never reads the web player.
async fn session_with_app_id(http: &Arc<FakeHttp>) -> Box<dyn ServiceSession> {
    let credentials = Credentials {
        token: Secret::new("made-up-token"),
        user_id: Some("42".into()),
        expires_at_unix: None,
    };
    QobuzPlugin::with_app_id("123456789")
        .connect(http.clone(), credentials)
        .await
        .expect("connect succeeds")
}

#[tokio::test]
async fn a_missing_web_player_tries_the_next_route() {
    // The login page and bundle are public: a 403 or 404 there says nothing about the
    // account or the track, and qbz-1 needs neither.
    for (status, page_or_bundle) in [(404, LOGIN_PAGE), (403, LOGIN_PAGE), (404, BUNDLE)] {
        let http = Arc::new(
            FakeHttp::new()
                .on(page_or_bundle, status, "")
                .on(LOGIN_PAGE, 200, LOGIN_HTML)
                .on(
                    &url("user/login"),
                    200,
                    r#"{"user_auth_token":"t","user":{"id":42}}"#,
                ),
        );
        let error = session_with_app_id(&http)
            .await
            .plan(TRACK, Quality::HiRes192, LEGACY)
            .await
            .unwrap_err();
        assert!(
            error.try_next_route(),
            "HTTP {status} from {page_or_bundle}: {error:?}"
        );
    }
}

#[tokio::test]
async fn a_rate_limited_web_player_tries_the_next_route() {
    // A 429 from the web player's host limits that host, not the API that qbz-1 uses.
    for page_or_bundle in [LOGIN_PAGE, BUNDLE] {
        let http = Arc::new(
            FakeHttp::new()
                .on(page_or_bundle, 429, "")
                .on(LOGIN_PAGE, 200, LOGIN_HTML)
                .on(
                    &url("user/login"),
                    200,
                    r#"{"user_auth_token":"t","user":{"id":42}}"#,
                ),
        );
        let error = session_with_app_id(&http)
            .await
            .plan(TRACK, Quality::HiRes192, LEGACY)
            .await
            .unwrap_err();
        assert!(
            matches!(error, ServiceError::RouteFailed(_)),
            "HTTP 429 from {page_or_bundle}: {error:?}"
        );
    }
}

#[tokio::test]
async fn a_preview_only_track_is_unavailable() {
    let http = Arc::new(qobuz(|h| {
        h.on(
            &url("track/getFileUrl"),
            200,
            body("get-file-url-fmt27.json", |b| b["sample"] = json!(true)),
        )
    }));
    let error = session(&http)
        .await
        .plan(TRACK, Quality::HiRes192, LEGACY)
        .await
        .unwrap_err();
    assert!(matches!(error, ServiceError::Unavailable(_)), "{error:?}");
    assert!(!error.try_next_route());
}

#[tokio::test]
async fn a_ceiling_below_qobuzs_lowest_tier_is_unavailable() {
    let http = Arc::new(qobuz(legacy_ok));
    let error = session(&http)
        .await
        .plan(TRACK, Quality::Lossy128, LEGACY)
        .await
        .unwrap_err();
    assert!(matches!(error, ServiceError::Unavailable(_)), "{error:?}");
    assert_eq!(http.count(&url("track/getFileUrl")), 0);
}

// ------------------------------------------------------------- qbz-1: session/start, file/url

const SEGMENTS: &str = "https://streaming.example/file?seg=$SEGMENT$&hmac=made-up";

fn session_start(expires_at: u64) -> Vec<u8> {
    body("session-start.json", |b| {
        b["session_id"] = json!("made-up-session");
        b["infos"] = json!(INFOS);
        b["expires_at"] = json!(expires_at);
    })
}

fn file_url(fixture: &str) -> Vec<u8> {
    body(fixture, |b| {
        b["key"] = json!(q::wrapped_key(&CONTENT_KEY, &SESSION_KEY));
        b["url_template"] = json!(SEGMENTS);
    })
}

/// Far in the future, so the streaming session never expires during a test.
const LATER: u64 = 4_000_000_000;

fn qbz1_ok(http: FakeHttp) -> FakeHttp {
    http.on(&url("session/start"), 200, session_start(LATER))
        .on(&url("file/url"), 200, file_url("file-url-fmt27.json"))
}

async fn qbz1_plan(http: &Arc<FakeHttp>) -> Result<DownloadPlan, ServiceError> {
    session(http)
        .await
        .plan(TRACK, Quality::HiRes192, QBZ1)
        .await
}

#[tokio::test]
async fn qbz1_plans_encrypted_segments_with_a_decryptor() {
    let http = Arc::new(qobuz(qbz1_ok));
    let plan = qbz1_plan(&http).await.unwrap();
    assert_eq!(plan.route, QBZ1);
    assert_eq!(plan.quality, Quality::HiRes192);
    assert_eq!(plan.format.container, Container::Flac);
    assert_eq!(plan.format.sample_rate_hz, Some(192_000));
    let Source::Segmented {
        segments,
        decryptor,
    } = plan.source
    else {
        panic!("expected segments, got {:?}", plan.source);
    };
    assert!(decryptor.is_some());
    assert!(segments[0].url.contains("seg=0&"));
    assert!(segments[1].url.contains("seg=1&"));
}

#[tokio::test]
async fn qbz1_reports_24_96_served_under_format_27_as_hires96() {
    let http = Arc::new(qobuz(|h| {
        h.on(&url("session/start"), 200, session_start(LATER)).on(
            &url("file/url"),
            200,
            body("file-url-fmt27.json", |b| {
                b["key"] = json!(q::wrapped_key(&CONTENT_KEY, &SESSION_KEY));
                b["url_template"] = json!(SEGMENTS);
                b["sampling_rate"] = json!(96000);
            }),
        )
    }));
    let plan = qbz1_plan(&http).await.unwrap();
    assert_eq!(plan.quality, Quality::HiRes96);
}

#[tokio::test]
async fn qbz1_fills_the_recorded_url_template() {
    // The recorded template as Qobuz sent it (only its query values redacted), not ours.
    let recorded = body("file-url-fmt27.json", |b| {
        b["key"] = json!(q::wrapped_key(&CONTENT_KEY, &SESSION_KEY));
    });
    let http = Arc::new(qobuz(|h| {
        h.on(&url("session/start"), 200, session_start(LATER))
            .on(&url("file/url"), 200, recorded)
    }));
    let Source::Segmented { segments, .. } = qbz1_plan(&http).await.unwrap().source else {
        panic!("expected segments");
    };
    assert_eq!(segments.len(), 31);
    for (n, segment) in segments.iter().enumerate() {
        assert!(!segment.url.contains("$SEGMENT$"), "segment {n}");
        assert!(segment.url.contains(&format!("&s={n}&")), "segment {n}");
    }
}

#[tokio::test]
async fn qbz1_lists_the_init_segment_plus_n_segments() {
    // file/url says 30. Whether that counts the init segment is unconfirmed (AUD-39), so the
    // plan lists segment 0 (init) and 1..=30. If 30 does count the init segment, segment 30
    // doesn't exist and its fetch fails; if the plan were one short, the decryptor's
    // finish() would fail. Either way no short file is written.
    let http = Arc::new(qobuz(qbz1_ok));
    let Source::Segmented { segments, .. } = qbz1_plan(&http).await.unwrap().source else {
        panic!("expected segments");
    };
    assert_eq!(segments.len(), 31);
    assert!(segments[30].url.contains("seg=30&"));
}

#[tokio::test]
async fn qbz1_refuses_a_segment_count_no_track_could_have() {
    let huge = body("file-url-fmt27.json", |b| {
        b["key"] = json!(q::wrapped_key(&CONTENT_KEY, &SESSION_KEY));
        b["url_template"] = json!(SEGMENTS);
        b["n_segments"] = json!(u32::MAX);
    });
    let http = Arc::new(qobuz(|h| {
        h.on(&url("session/start"), 200, session_start(LATER))
            .on(&url("file/url"), 200, huge)
    }));
    let error = qbz1_plan(&http).await.unwrap_err();
    assert!(matches!(error, ServiceError::Parse(_)), "{error:?}");
}

#[tokio::test]
async fn qbz1_signs_session_start_and_file_url() {
    let http = Arc::new(qobuz(qbz1_ok));
    qbz1_plan(&http).await.unwrap();
    let requests = http.requests();

    let start = requests
        .iter()
        .find(|r| r.url == url("session/start"))
        .unwrap();
    assert_eq!(start.method, Method::Post);
    assert_eq!(param(start, "profile").as_deref(), Some("qbz-1"));
    let ts = param(start, "request_ts").unwrap();
    assert_eq!(
        param(start, "request_sig"),
        Some(md5_hex(&format!("sessionstartprofileqbz-1{ts}{IKM_HEX}")))
    );
    assert_eq!(header(start, "X-User-Auth-Token"), Some("made-up-token"));

    let file = requests
        .iter()
        .rfind(|r| r.url.starts_with(&url("file/url")))
        .unwrap();
    let p = |n| param(file, n).unwrap();
    assert_eq!(p("track_id"), TRACK);
    assert_eq!(p("format_id"), "27");
    assert_eq!(p("intent"), "stream");
    assert_eq!(
        p("request_sig"),
        md5_hex(&format!(
            "fileurlformat_id27intentstreamtrack_id{TRACK}{}{IKM_HEX}",
            p("request_ts")
        ))
    );
    assert_eq!(header(file, "X-Session-Id"), Some("made-up-session"));
}

#[tokio::test]
async fn qbz1_reuses_a_streaming_session_until_it_expires() {
    let http = Arc::new(qobuz(qbz1_ok));
    let session = session(&http).await;
    for _ in 0..3 {
        session.plan(TRACK, Quality::HiRes192, QBZ1).await.unwrap();
    }
    assert_eq!(http.count(&url("session/start")), 1);
}

#[tokio::test]
async fn qbz1_starts_a_new_streaming_session_after_expiry() {
    // Expired in 2020.
    let http = Arc::new(qobuz(|h| {
        h.on(&url("session/start"), 200, session_start(1_600_000_000))
            .on(&url("file/url"), 200, file_url("file-url-fmt27.json"))
    }));
    let session = session(&http).await;
    for _ in 0..2 {
        session.plan(TRACK, Quality::HiRes192, QBZ1).await.unwrap();
    }
    assert_eq!(http.count(&url("session/start")), 2);
}

#[tokio::test]
async fn the_plans_decryptor_decrypts_the_stream() {
    let http = Arc::new(qobuz(qbz1_ok));
    let Source::Segmented {
        decryptor: Some(mut decryptor),
        ..
    } = qbz1_plan(&http).await.unwrap().source
    else {
        panic!("expected segments with a decryptor");
    };
    let stream = q::stream();
    let mut out = Vec::new();
    for (i, segment) in stream.segments.iter().enumerate() {
        out.extend(decryptor.feed(i, segment).unwrap());
    }
    out.extend(decryptor.finish().unwrap());
    assert_eq!(out, stream.flac);
}

#[tokio::test]
async fn mp3_over_qbz1_tries_the_next_route() {
    // Format 5 arrives as MP3 inside MP4; open question 2 (AUD-39) decides whether to support
    // it. Until then the legacy route's plain MP3 is the way to get MP3.
    let http = Arc::new(qobuz(|h| {
        h.on(&url("session/start"), 200, session_start(LATER)).on(
            &url("file/url"),
            200,
            file_url("file-url-fmt5.json"),
        )
    }));
    let error = session(&http)
        .await
        .plan(TRACK, Quality::Lossy320, QBZ1)
        .await
        .unwrap_err();
    assert!(error.try_next_route(), "{error:?}");
}

#[tokio::test]
async fn qbz1_without_infos_or_key_cannot_decrypt() {
    for (start, file) in [
        (
            body("session-start.json", |b| {
                b["session_id"] = json!("s");
                b["expires_at"] = json!(LATER);
                b.as_object_mut().unwrap().remove("infos");
            }),
            file_url("file-url-fmt27.json"),
        ),
        (
            session_start(LATER),
            body("file-url-fmt27.json", |b| {
                b["url_template"] = json!(SEGMENTS);
                b.as_object_mut().unwrap().remove("key");
            }),
        ),
    ] {
        let http = Arc::new(qobuz(|h| {
            h.on(&url("session/start"), 200, start)
                .on(&url("file/url"), 200, file)
        }));
        let error = qbz1_plan(&http).await.unwrap_err();
        assert!(error.try_next_route(), "{error:?}");
    }
}

#[tokio::test]
async fn a_refused_streaming_session_means_sign_in_again() {
    let http = Arc::new(qobuz(|h| {
        h.on(
            &url("session/start"),
            401,
            r#"{"status":"error","code":401,"message":"User authentication is required."}"#,
        )
    }));
    let error = qbz1_plan(&http).await.unwrap_err();
    assert!(matches!(error, ServiceError::Auth(_)), "{error:?}");
}

#[tokio::test]
async fn an_unknown_route_is_unsupported() {
    let http = Arc::new(qobuz(|h| h));
    let error = session(&http)
        .await
        .plan(TRACK, Quality::HiRes192, RouteId("carrier-pigeon"))
        .await
        .unwrap_err();
    assert!(matches!(error, ServiceError::Unsupported(_)), "{error:?}");
}

#[tokio::test]
async fn plans_never_show_signed_urls_or_keys_in_debug_output() {
    let http = Arc::new(qobuz(qbz1_ok));
    let shown = format!("{:?}", qbz1_plan(&http).await.unwrap());
    assert!(!shown.contains("hmac=made-up"), "{shown}");
    assert!(!shown.contains("made-up-content"), "{shown}");
}

// ------------------------------------------------------------- the whole download, with fallback

/// Media bytes by full URL, as the CDN would answer them, in two pieces each.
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

    /// The qbz-1 segments the plan lists, filled from [`SEGMENTS`].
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

    fn opened(&self) -> Vec<String> {
        self.opened.lock().unwrap().clone()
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
            .unwrap_or_else(|| panic!("no fake media for {:?}", request));
        let half = body.len() / 2;
        let mut pieces = vec![body[half..].to_vec(), body[..half].to_vec()];
        pieces.retain(|p| !p.is_empty());
        Ok(Box::new(CdnBody { status, pieces }))
    }
}

struct CdnBody {
    status: u16,
    /// Reversed, so `pop` hands them out in order.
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

/// The output file, in memory.
#[derive(Default)]
struct MemoryFile(Vec<u8>);

impl Sink for MemoryFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.extend_from_slice(bytes);
        Ok(())
    }

    fn discard(&mut self) -> io::Result<()> {
        self.0.clear();
        Ok(())
    }
}

/// qbz-1 answering with a stream of `stream`'s length (the init segment, then audio).
fn qbz1_serving(stream: &q::Stream) -> impl FnOnce(FakeHttp) -> FakeHttp {
    let audio_segments = stream.segments.len() - 1;
    move |http| {
        http.on(&url("session/start"), 200, session_start(LATER))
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

/// The plain file's link, as the recorded getFileUrl answer gives it.
fn legacy_file_url() -> String {
    common::load("get-file-url-fmt27.json")["body"]["url"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn when_get_file_url_fails_the_download_finishes_through_qbz1() {
    let stream = q::stream();
    let http = Arc::new(qobuz(|h| {
        // The recorded refusal, for every region secret.
        let refused = body("get-file-url-bad-signature.json", |_| {});
        qbz1_serving(&stream)(h.on(&url("track/getFileUrl"), 400, refused))
    }));
    let cdn = FakeCdn::default().with_stream(&stream);
    let mut file = MemoryFile::default();

    let done = download_track(
        session(&http).await.as_ref(),
        &cdn,
        TRACK,
        Quality::HiRes192,
        &mut file,
    )
    .await
    .unwrap();

    assert_eq!(done.route, QBZ1);
    assert_eq!(done.quality, Quality::HiRes192);
    assert_eq!(file.0, stream.flac, "the decrypted FLAC, whole");
    assert_eq!(
        cdn.opened().len(),
        stream.segments.len(),
        "only qbz-1 media"
    );
}

#[tokio::test]
async fn when_the_plain_files_link_is_refused_the_download_finishes_through_qbz1() {
    let stream = q::stream();
    let http = Arc::new(qobuz(|h| qbz1_serving(&stream)(legacy_ok(h))));
    // getFileUrl answers, but its link has expired by the time the file is fetched.
    let cdn = FakeCdn::default()
        .on(&legacy_file_url(), 403, Vec::new())
        .with_stream(&stream);
    let mut file = MemoryFile::default();

    let done = download_track(
        session(&http).await.as_ref(),
        &cdn,
        TRACK,
        Quality::HiRes192,
        &mut file,
    )
    .await
    .unwrap();

    assert_eq!(done.route, QBZ1);
    assert_eq!(file.0, stream.flac);
    assert_eq!(
        cdn.opened()[0],
        legacy_file_url(),
        "the plain file was tried first"
    );
}

#[tokio::test]
async fn the_plain_file_downloads_through_legacy_when_it_works() {
    let http = Arc::new(qobuz(|h| qbz1_serving(&q::stream())(legacy_ok(h))));
    let cdn = FakeCdn::default().on(&legacy_file_url(), 200, b"fLaC-plain-file".to_vec());
    let mut file = MemoryFile::default();

    let done = download_track(
        session(&http).await.as_ref(),
        &cdn,
        TRACK,
        Quality::HiRes192,
        &mut file,
    )
    .await
    .unwrap();

    assert_eq!(done.route, LEGACY);
    assert_eq!(file.0, b"fLaC-plain-file");
    assert_eq!(
        http.count(&url("session/start")),
        0,
        "qbz-1 was never asked"
    );
}
