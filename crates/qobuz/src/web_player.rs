//! Reads Qobuz's public app id from the web player (play.qobuz.com).
//!
//! Every API call needs an app id, and the browser sign-in page needs it too. Qobuz does not
//! publish one; the web player's JavaScript bundle carries it. This follows what the Phase 0
//! probe does (which follows qobine and streamrip), with plain string searches instead of
//! regular expressions.

use crate::api;
use audyne_plugin_api::{HttpClient, HttpRequest, ServiceError};

pub(crate) const PLAY_URL: &str = "https://play.qobuz.com";

/// Fetches the login page, then its bundle, and returns the app id.
pub(crate) async fn fetch_app_id(http: &dyn HttpClient) -> Result<String, ServiceError> {
    let login = http
        .send(HttpRequest::get(format!("{PLAY_URL}/login")))
        .await?;
    let html = String::from_utf8_lossy(api::check("web player login page", &login)?).into_owned();
    let path = bundle_path(&html).ok_or_else(|| {
        ServiceError::Parse("web player: no bundle.js on the login page (layout changed?)".into())
    })?;

    let bundle = http
        .send(HttpRequest::get(format!("{PLAY_URL}{path}")))
        .await?;
    let script = String::from_utf8_lossy(api::check("web player bundle", &bundle)?).into_owned();
    app_id(&script).ok_or_else(|| {
        ServiceError::Parse("web player: no app id in bundle.js (format changed?)".into())
    })
}

/// The bundle's path from the login page's `<script src="...">`. The page names it either
/// relative (`/resources/x/bundle.js`) or, since web player 8.3, absolute.
pub(crate) fn bundle_path(html: &str) -> Option<String> {
    html.split(r#"<script src=""#).skip(1).find_map(|rest| {
        let src = rest.split('"').next()?;
        let path = src.strip_prefix(PLAY_URL).unwrap_or(src);
        (path.starts_with("/resources/") && path.ends_with("/bundle.js")).then(|| path.to_string())
    })
}

/// The 9-digit app id. The production config is preferred over any other `appId` in the
/// bundle (it also holds ids for test environments).
pub(crate) fn app_id(script: &str) -> Option<String> {
    for marker in [r#"production:{api:{appId:""#, r#"appId:""#] {
        for (at, _) in script.match_indices(marker) {
            let rest = &script[at + marker.len()..];
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if digits.len() == 9 && rest[digits.len()..].starts_with('"') {
                return Some(digits);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_bundle_path_relative_and_absolute() {
        let abs =
            r#"<script src="https://play.qobuz.com/resources/8.3.0-b029/bundle.js"></script>"#;
        let rel = r#"<head><script src="/js/other.js"></script><script src="/resources/7.1.0-b011/bundle.js"></script>"#;
        assert_eq!(
            bundle_path(abs).as_deref(),
            Some("/resources/8.3.0-b029/bundle.js")
        );
        assert_eq!(
            bundle_path(rel).as_deref(),
            Some("/resources/7.1.0-b011/bundle.js")
        );
        assert_eq!(bundle_path("<html>no scripts</html>"), None);
        // Another site's bundle is not ours.
        assert_eq!(
            bundle_path(r#"<script src="https://evil.example/resources/x/bundle.js">"#),
            None
        );
    }

    #[test]
    fn prefers_the_production_app_id() {
        let script = r#"a={test:{api:{appId:"111111111",appSecret:"x"}},production:{api:{appId:"123456789",appSecret:"y"}}}"#;
        assert_eq!(app_id(script).as_deref(), Some("123456789"));
    }

    #[test]
    fn falls_back_to_any_nine_digit_app_id() {
        assert_eq!(
            app_id(r#"config={appId:"987654321"}"#).as_deref(),
            Some("987654321")
        );
        assert_eq!(app_id(r#"appId:"12345""#), None, "too short");
        assert_eq!(app_id(r#"appId:"1234567890""#), None, "too long");
        assert_eq!(app_id("nothing here"), None);
    }
}
