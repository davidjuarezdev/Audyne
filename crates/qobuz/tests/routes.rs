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

use audyne_plugin_api::{
    Codec, Container, Credentials, DownloadPlan, HttpRequest, Method, Quality, RouteId, Secret,
    ServiceError, ServicePlugin, ServiceSession, Source,
};
use audyne_qobuz::QobuzPlugin;
use common::fake_http::{FakeHttp, query_of};
use common::qbz1::{self as q, CONTENT_KEY, INFOS, SESSION_KEY};
use serde_json::{Value, json};
use std::sync::Arc;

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
