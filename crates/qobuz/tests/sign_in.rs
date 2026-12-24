//! Signing in to Qobuz, offline (AUD-31, R-30).
//!
//! A fake HTTP client stands in for Qobuz. The responses are hand-written in the shapes the
//! Phase 0 probe saw; tokens here are made up. A manual sign-in against the real service is
//! part of Jira AUD-39, once the subscription is renewed.

mod common;

use audyne_plugin_api::{
    Credentials, LoginInput, LoginMethod, MediaKind, Resolved, Secret, ServiceError, ServicePlugin,
};
use audyne_qobuz::{QobuzPlugin, QobuzSession};
use common::fake_http::FakeHttp;
use std::sync::Arc;

const LOGIN_PAGE: &str = "https://play.qobuz.com/login";
const BUNDLE: &str = "https://play.qobuz.com/resources/8.3.0-b029/bundle.js";
const OAUTH_CALLBACK: &str = "https://www.qobuz.com/api.json/0.2/oauth/callback";
const USER_LOGIN: &str = "https://www.qobuz.com/api.json/0.2/user/login";
const TRACK_GET: &str = "https://www.qobuz.com/api.json/0.2/track/get";

const LOGIN_HTML: &str =
    r#"<html><script src="https://play.qobuz.com/resources/8.3.0-b029/bundle.js"></script>"#;
const BUNDLE_JS: &str = r#"x={production:{api:{appId:"123456789",appSecret:"s"}}}"#;

/// A web player that serves the app id 123456789.
fn web_player() -> FakeHttp {
    FakeHttp::new()
        .on(LOGIN_PAGE, 200, LOGIN_HTML)
        .on(BUNDLE, 200, BUNDLE_JS)
}

fn user_login_ok(lossless: bool) -> String {
    format!(
        r#"{{"user_auth_token":"made-up-token","user":{{"id":42,"credential":{{"parameters":
        {{"short_label":"Studio","lossless_streaming":{lossless},"hires_streaming":{lossless}}}}}}}}}"#
    )
}

const UNAUTHORIZED: &str =
    r#"{"status":"error","code":401,"message":"User authentication is required."}"#;

fn header<'a>(request: &'a audyne_plugin_api::HttpRequest, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

fn credentials(token: &str, user_id: Option<&str>) -> Credentials {
    Credentials {
        token: Secret::new(token),
        user_id: user_id.map(str::to_string),
        expires_at_unix: None,
    }
}

// ------------------------------------------------------------- what the plugin offers

#[test]
fn offers_browser_then_password_sign_in() {
    let info = QobuzPlugin::new().info();
    assert_eq!(info.id, "qobuz");
    assert_eq!(
        info.login_methods,
        [LoginMethod::Browser, LoginMethod::Password]
    );
}

#[test]
fn recognises_qobuz_links_only() {
    let plugin = QobuzPlugin::new();
    let track = plugin
        .parse_url("https://open.qobuz.com/track/394845155")
        .unwrap();
    assert_eq!(
        (track.kind, track.id.as_str()),
        (MediaKind::Track, "394845155")
    );
    assert_eq!(plugin.parse_url("https://example.com/track/1"), None);
}

// ------------------------------------------------------------- browser sign-in

#[tokio::test]
async fn browser_login_url_uses_the_web_players_app_id() {
    let http = Arc::new(web_player());
    let url = QobuzPlugin::new()
        .browser_login_url(http.clone(), "http://localhost:5555")
        .await
        .unwrap();
    assert_eq!(
        url,
        "https://www.qobuz.com/signin/oauth?ext_app_id=123456789&redirect_url=http%3A%2F%2Flocalhost%3A5555"
    );
}

#[tokio::test]
async fn the_app_id_is_read_once_and_reused() {
    let http = Arc::new(web_player().on(OAUTH_CALLBACK, 200, r#"{"token":"t","user_id":1}"#));
    let plugin = QobuzPlugin::new();
    plugin
        .browser_login_url(http.clone(), "http://localhost:1")
        .await
        .unwrap();
    let redirect = LoginInput::BrowserRedirect {
        redirect_uri: "http://localhost:1".into(),
        query: vec![("code_autorisation".into(), "c".into())],
    };
    plugin.login(http.clone(), redirect).await.unwrap();
    let pages = http
        .requests()
        .iter()
        .filter(|r| r.url == LOGIN_PAGE)
        .count();
    assert_eq!(pages, 1);
}

#[tokio::test]
async fn a_configured_app_id_skips_the_web_player() {
    let http = Arc::new(FakeHttp::new());
    let url = QobuzPlugin::with_app_id("999999999")
        .browser_login_url(http.clone(), "http://localhost:1")
        .await
        .unwrap();
    assert!(url.contains("ext_app_id=999999999"));
    assert!(http.requests().is_empty());
}

#[tokio::test]
async fn a_changed_web_player_is_a_parse_error() {
    let http = Arc::new(FakeHttp::new().on(LOGIN_PAGE, 200, "<html>new layout</html>"));
    let err = QobuzPlugin::new()
        .browser_login_url(http, "http://localhost:1")
        .await
        .unwrap_err();
    assert!(matches!(err, ServiceError::Parse(m) if m.contains("bundle.js")));
}

#[tokio::test]
async fn browser_redirect_is_traded_for_a_token() {
    let http = Arc::new(web_player().on(
        OAUTH_CALLBACK,
        200,
        r#"{"token":"made-up-token","user_id":42}"#,
    ));
    let redirect = LoginInput::BrowserRedirect {
        redirect_uri: "http://localhost:5555".into(),
        query: vec![
            ("state".into(), "x".into()),
            ("code_autorisation".into(), "one-time-code".into()),
        ],
    };
    let creds = QobuzPlugin::new()
        .login(http.clone(), redirect)
        .await
        .unwrap();
    assert_eq!(creds.token.expose(), "made-up-token");
    assert_eq!(creds.user_id.as_deref(), Some("42"));

    let query = http.last_query(OAUTH_CALLBACK);
    assert!(query.contains(&("code".into(), "one-time-code".into())));
    assert!(query.contains(&("private_key".into(), "6lz8C03UDIC7".into())));
    let call = http.requests().into_iter().last().unwrap();
    assert_eq!(header(&call, "X-App-Id"), Some("123456789"));
}

#[tokio::test]
async fn a_redirect_without_a_code_asks_to_sign_in_again() {
    let http = Arc::new(web_player());
    let redirect = LoginInput::BrowserRedirect {
        redirect_uri: "http://localhost:5555".into(),
        query: vec![("error".into(), "access_denied".into())],
    };
    let err = QobuzPlugin::new()
        .login(http.clone(), redirect)
        .await
        .unwrap_err();
    assert!(matches!(err, ServiceError::Auth(_)), "{err:?}");
    assert!(
        !http
            .requests()
            .iter()
            .any(|r| r.url.starts_with(OAUTH_CALLBACK))
    );
}

#[tokio::test]
async fn a_redirect_without_a_code_fails_before_any_call() {
    // No web player: the missing code must still be the error reported.
    let http = Arc::new(FakeHttp::new());
    let redirect = LoginInput::BrowserRedirect {
        redirect_uri: "http://localhost:5555".into(),
        query: vec![("error".into(), "access_denied".into())],
    };
    let err = QobuzPlugin::new()
        .login(http.clone(), redirect)
        .await
        .unwrap_err();
    assert!(matches!(err, ServiceError::Auth(_)), "{err:?}");
    assert!(http.requests().is_empty(), "no call is made");
}

// ------------------------------------------------------------- email and password

#[tokio::test]
async fn password_sign_in_sends_the_md5_of_the_password() {
    let http = Arc::new(web_player().on(USER_LOGIN, 200, user_login_ok(true)));
    let input = LoginInput::Password {
        username: "me@example.com".into(),
        password: Secret::new("hunter2"),
    };
    let creds = QobuzPlugin::new().login(http.clone(), input).await.unwrap();
    assert_eq!(creds.token.expose(), "made-up-token");
    assert_eq!(creds.user_id.as_deref(), Some("42"));

    let query = http.last_query(USER_LOGIN);
    assert!(query.contains(&("email".into(), "me@example.com".into())));
    // md5("hunter2"); the password itself never leaves the plugin.
    assert!(query.contains(&("password".into(), "2ab96390c7dbe3439de74d0c9b0b1767".into())));
    assert!(query.contains(&("app_id".into(), "123456789".into())));
    assert!(!http.requests().iter().any(|r| r.url.contains("hunter2")));
}

#[tokio::test]
async fn a_wrong_password_is_an_auth_error_with_qobuzs_message() {
    let body = r#"{"status":"error","code":401,"message":"Invalid username/email and password combination"}"#;
    let http = Arc::new(web_player().on(USER_LOGIN, 401, body));
    let input = LoginInput::Password {
        username: "me@example.com".into(),
        password: Secret::new("wrong"),
    };
    let err = QobuzPlugin::new().login(http, input).await.unwrap_err();
    assert_eq!(
        err,
        ServiceError::Auth("user/login: Invalid username/email and password combination".into())
    );
}

#[tokio::test]
async fn token_sign_in_is_not_offered() {
    let http = Arc::new(web_player());
    let err = QobuzPlugin::new()
        .login(http, LoginInput::Token(Secret::new("t")))
        .await
        .unwrap_err();
    assert!(matches!(err, ServiceError::Unsupported(_)));
}

#[tokio::test]
async fn token_sign_in_is_turned_away_before_any_call() {
    let http = Arc::new(FakeHttp::new());
    let err = QobuzPlugin::new()
        .login(http.clone(), LoginInput::Token(Secret::new("t")))
        .await
        .unwrap_err();
    assert!(matches!(err, ServiceError::Unsupported(_)), "{err:?}");
    assert!(http.requests().is_empty(), "no call is made");
}

// ------------------------------------------------------------- connect

#[tokio::test]
async fn connect_checks_the_token_and_reads_the_plan() {
    let http = Arc::new(web_player().on(USER_LOGIN, 200, user_login_ok(true)));
    let session = QobuzPlugin::new()
        .connect(http.clone(), credentials("made-up-token", Some("42")))
        .await
        .unwrap();
    let query = http.last_query(USER_LOGIN);
    assert!(query.contains(&("user_id".into(), "42".into())));
    assert!(query.contains(&("user_auth_token".into(), "made-up-token".into())));
    assert!(
        session.routes().is_empty(),
        "download routes arrive with AUD-11"
    );
}

#[tokio::test]
async fn connect_sends_a_browser_jwt_as_a_bearer_token() {
    let http = Arc::new(web_player().on(USER_LOGIN, 200, user_login_ok(true)));
    QobuzPlugin::new()
        .connect(http.clone(), credentials("made.up.jwt", Some("42")))
        .await
        .unwrap();
    let call = http
        .requests()
        .into_iter()
        .rfind(|r| r.url.starts_with(USER_LOGIN))
        .unwrap();
    assert_eq!(header(&call, "Authorization"), Some("Bearer made.up.jwt"));
    let query = http.last_query(USER_LOGIN);
    assert!(query.contains(&("user_auth_token".into(), "made.up.jwt".into())));
}

#[tokio::test]
async fn a_lapsed_subscription_shows_in_the_account() {
    let http = Arc::new(web_player().on(USER_LOGIN, 200, user_login_ok(false)));
    let plugin = QobuzPlugin::new();
    let creds = credentials("made-up-token", Some("42"));
    // Reach the concrete session type to read the account.
    let session = connect_concrete(&plugin, http, creds).await;
    assert_eq!(session.account().plan.as_deref(), Some("Studio"));
    assert_eq!(session.account().lossless_streaming, Some(false));
}

#[tokio::test]
async fn a_rejected_token_means_sign_in_again() {
    let http = Arc::new(web_player().on(USER_LOGIN, 401, UNAUTHORIZED));
    let err = QobuzPlugin::new()
        .connect(http, credentials("expired", Some("42")))
        .await
        .err()
        .unwrap();
    assert_eq!(
        err,
        ServiceError::Auth("user/login: User authentication is required.".into())
    );
}

#[tokio::test]
async fn credentials_without_a_user_id_mean_sign_in_again() {
    let http = Arc::new(web_player());
    let err = QobuzPlugin::new()
        .connect(http.clone(), credentials("t", None))
        .await
        .err()
        .unwrap();
    assert!(matches!(err, ServiceError::Auth(_)));
    assert!(http.requests().is_empty(), "no call is made");
}

#[tokio::test]
async fn the_session_looks_up_a_track_with_the_token() {
    let track_body = serde_json::to_vec(&common::load("synthetic-track-get.json")["body"]).unwrap();
    let http = Arc::new(
        web_player()
            .on(USER_LOGIN, 200, user_login_ok(true))
            .on(TRACK_GET, 200, track_body),
    );
    let plugin = QobuzPlugin::new();
    let session = plugin
        .connect(http.clone(), credentials("made-up-token", Some("42")))
        .await
        .unwrap();
    let media = plugin
        .parse_url("https://open.qobuz.com/track/100000001")
        .unwrap();
    let Resolved::Track(track) = session.resolve(&media).await.unwrap() else {
        panic!("expected a track");
    };
    assert_eq!(track.title, "Example Song");

    let call = http.requests().into_iter().last().unwrap();
    assert_eq!(
        http.last_query(TRACK_GET),
        [("track_id".into(), "100000001".into())]
    );
    assert_eq!(header(&call, "X-User-Auth-Token"), Some("made-up-token"));
    assert_eq!(header(&call, "X-App-Id"), Some("123456789"));
}

/// `connect` returns a trait object; tests that read Qobuz-only details build the session
/// through the same path and downcast it.
async fn connect_concrete(
    plugin: &QobuzPlugin,
    http: Arc<FakeHttp>,
    creds: Credentials,
) -> Box<QobuzSession> {
    plugin
        .connect_session(http, creds)
        .await
        .expect("connect succeeds")
}

// ------------------------------------------------------------- albums across pages

const ALBUM_GET: &str = "https://www.qobuz.com/api.json/0.2/album/get";

/// One `album/get` page: the synthetic album with tracks numbered `first..first + count`,
/// out of `total`.
fn album_page(first: u32, count: u32, total: Option<u32>) -> Vec<u8> {
    let mut body = common::load("synthetic-album-get.json")["body"].clone();
    let template = body["tracks"]["items"][0].clone();
    let items: Vec<serde_json::Value> = (first..first + count)
        .map(|n| {
            let mut item = template.clone();
            item["id"] = serde_json::json!(100_000_000 + n);
            item["track_number"] = serde_json::json!(n);
            item
        })
        .collect();
    body["tracks"]["items"] = serde_json::json!(items);
    body["tracks"]["offset"] = serde_json::json!(first - 1);
    body["tracks"]["total"] = serde_json::json!(total);
    serde_json::to_vec(&body).unwrap()
}

/// `page` with the album-level `tracks_count` set to `count` (`None` for null).
fn with_tracks_count(page: Vec<u8>, count: Option<u32>) -> Vec<u8> {
    let mut body: serde_json::Value = serde_json::from_slice(&page).unwrap();
    body["tracks_count"] = serde_json::json!(count);
    serde_json::to_vec(&body).unwrap()
}

fn offset_is(offset: &'static str) -> impl Fn(&audyne_plugin_api::HttpRequest) -> bool {
    move |request| {
        common::fake_http::query_of(&request.url)
            .iter()
            .any(|(name, value)| name == "offset" && value == offset)
    }
}

async fn resolve_album(
    pages: impl FnOnce(FakeHttp) -> FakeHttp,
) -> (Result<Resolved, ServiceError>, Arc<FakeHttp>) {
    let http = Arc::new(pages(web_player().on(USER_LOGIN, 200, user_login_ok(true))));
    let plugin = QobuzPlugin::new();
    let session = plugin
        .connect(http.clone(), credentials("made-up-token", Some("42")))
        .await
        .unwrap();
    let media = plugin
        .parse_url("https://open.qobuz.com/album/synthalbum01")
        .unwrap();
    (session.resolve(&media).await, http)
}

#[tokio::test]
async fn an_album_longer_than_one_page_is_fetched_whole() {
    let pages = |h: FakeHttp| {
        h.on_if(ALBUM_GET, offset_is("0"), 200, album_page(1, 3, Some(5)))
            .on_if(ALBUM_GET, offset_is("3"), 200, album_page(4, 2, Some(5)))
    };
    let (result, http) = resolve_album(pages).await;
    let Resolved::Album(album) = result.unwrap() else {
        panic!("expected an album");
    };
    let numbers: Vec<_> = album.tracks.iter().map(|t| t.track_number).collect();
    assert_eq!(numbers, [1, 2, 3, 4, 5].map(Some));
    assert_eq!(http.count(ALBUM_GET), 2);
    assert!(
        http.last_query(ALBUM_GET)
            .contains(&("limit".into(), "500".into()))
    );
}

#[tokio::test]
async fn an_album_whose_pages_run_out_early_is_an_error_not_a_short_album() {
    let pages = |h: FakeHttp| {
        h.on_if(ALBUM_GET, offset_is("0"), 200, album_page(1, 3, Some(5)))
            .on_if(ALBUM_GET, offset_is("3"), 200, album_page(4, 0, Some(5)))
    };
    let (result, _) = resolve_album(pages).await;
    let Err(ServiceError::Parse(message)) = result else {
        panic!("expected a parse error, got {result:?}");
    };
    assert!(message.contains('5') && message.contains('3'), "{message}");
}

#[tokio::test]
async fn an_album_without_a_total_follows_its_track_count() {
    let pages = |h: FakeHttp| {
        h.on_if(
            ALBUM_GET,
            offset_is("0"),
            200,
            with_tracks_count(album_page(1, 3, None), Some(5)),
        )
        .on_if(
            ALBUM_GET,
            offset_is("3"),
            200,
            with_tracks_count(album_page(4, 2, None), Some(5)),
        )
    };
    let (result, http) = resolve_album(pages).await;
    let Resolved::Album(album) = result.unwrap() else {
        panic!("expected an album");
    };
    assert_eq!(album.tracks.len(), 5);
    assert_eq!(http.count(ALBUM_GET), 2);
}

#[tokio::test]
async fn an_album_without_a_total_or_track_count_is_one_page() {
    let page = with_tracks_count(album_page(1, 3, None), None);
    let (result, http) = resolve_album(|h: FakeHttp| h.on(ALBUM_GET, 200, page)).await;
    let Resolved::Album(album) = result.unwrap() else {
        panic!("expected an album");
    };
    assert_eq!(album.tracks.len(), 3);
    assert_eq!(http.count(ALBUM_GET), 1);
}

#[tokio::test]
async fn an_unusable_total_is_a_parse_error_not_one_page() {
    let mut body: serde_json::Value = serde_json::from_slice(&album_page(1, 3, None)).unwrap();
    body["tracks"]["total"] = serde_json::json!(4_294_967_296u64);
    let page = serde_json::to_vec(&body).unwrap();
    let (result, _) = resolve_album(|h: FakeHttp| h.on(ALBUM_GET, 200, page)).await;
    let Err(ServiceError::Parse(message)) = result else {
        panic!("expected a parse error, got {result:?}");
    };
    assert!(message.contains("tracks.total"), "{message}");
}
