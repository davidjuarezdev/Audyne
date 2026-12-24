//! Reads Qobuz's public app id and region secrets from the web player (play.qobuz.com).
//!
//! Every API call needs an app id, and the browser sign-in page needs it too. The legacy
//! download route also needs a region secret to sign `track/getFileUrl`. Qobuz does not
//! publish one; the web player's JavaScript bundle carries it. This follows what the Phase 0
//! probe does (which follows qobine and streamrip), with plain string searches instead of
//! regular expressions.

use crate::api;
use audyne_plugin_api::{HttpClient, HttpRequest, Secret, ServiceError};
use base64::{Engine, engine::general_purpose::URL_SAFE};

pub(crate) const PLAY_URL: &str = "https://play.qobuz.com";

/// Fetches the login page, then its bundle, and returns the app id.
pub(crate) async fn fetch_app_id(http: &dyn HttpClient) -> Result<String, ServiceError> {
    let script = fetch_bundle(http).await?;
    app_id(&script).ok_or_else(|| {
        ServiceError::Parse("web player: no app id in bundle.js (format changed?)".into())
    })
}

/// Fetches the bundle and returns the region secrets that sign `track/getFileUrl`, in the
/// order the bundle lists them. Fails with `Parse` (the legacy route then gives way to
/// qbz-1) when the bundle has none.
pub(crate) async fn fetch_secrets(http: &dyn HttpClient) -> Result<Vec<Secret>, ServiceError> {
    let script = fetch_bundle(http).await?;
    let found: Vec<Secret> = secrets(&script)
        .into_iter()
        .map(|(_, secret)| Secret::new(secret))
        .collect();
    if found.is_empty() {
        return Err(ServiceError::Parse(
            "web player: no region secrets in bundle.js (format changed?)".into(),
        ));
    }
    Ok(found)
}

/// The web player's JavaScript bundle, found through its login page.
async fn fetch_bundle(http: &dyn HttpClient) -> Result<String, ServiceError> {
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
    Ok(String::from_utf8_lossy(api::check("web player bundle", &bundle)?).into_owned())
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

/// The region secrets in the bundle, as (time zone, secret).
///
/// The bundle hides each one in three pieces: `x.initialSeed("SEED",window.utimezone.berlin)`
/// and, in the time zone list, `name:"Europe/Berlin",info:"INFO",extras:"EXTRAS"`. The secret
/// is base64url(SEED + INFO + EXTRAS without its last 44 characters). Same reading as the
/// probe (which follows qobine and streamrip), with string searches instead of regexes.
pub(crate) fn secrets(script: &str) -> Vec<(String, String)> {
    const SEED: &str = ".initialSeed(\"";
    let mut found = Vec::new();
    for (at, _) in script.match_indices(SEED) {
        if !script[..at].ends_with(|c: char| c.is_ascii_lowercase()) {
            continue;
        }
        let Some((seed, rest)) = script[at + SEED.len()..].split_once('"') else {
            continue;
        };
        let Some(rest) = rest.strip_prefix(",window.utimezone.") else {
            continue;
        };
        let zone: String = rest.chars().take_while(char::is_ascii_lowercase).collect();
        if !is_b64_word(seed) || zone.is_empty() || !rest[zone.len()..].starts_with(')') {
            continue;
        }
        let city = format!("{}{}", zone[..1].to_ascii_uppercase(), &zone[1..]);
        for (name, info, extras) in time_zones(script) {
            let Some((area, place)) = name.split_once('/') else {
                continue;
            };
            let Some(suffix) = place.strip_prefix(&city) else {
                continue;
            };
            let word = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if area.is_empty() || !word(area) || suffix.len() > 1 {
                continue;
            }
            if !suffix.chars().all(|c| c.is_ascii_lowercase()) {
                continue;
            }
            let joined = format!("{seed}{info}{extras}");
            let Some(encoded) = joined.get(..joined.len().saturating_sub(44)) else {
                continue;
            };
            if encoded.is_empty() {
                continue;
            }
            if let Some(secret) = URL_SAFE
                .decode(encoded)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
            {
                found.push((place.to_string(), secret));
            }
        }
    }
    found
}

/// Every `name:"...",info:"...",extras:"..."` in the bundle.
fn time_zones(script: &str) -> Vec<(&str, &str, &str)> {
    const NAME: &str = "name:\"";
    script
        .match_indices(NAME)
        .filter_map(|(at, _)| {
            let (name, rest) = script[at + NAME.len()..].split_once('"')?;
            let (info, rest) = rest.strip_prefix(",info:\"")?.split_once('"')?;
            let (extras, _) = rest.strip_prefix(",extras:\"")?.split_once('"')?;
            (is_b64_word(info) && is_b64_word(extras)).then_some((name, info, extras))
        })
        .collect()
}

/// Non-empty, and only the base64url alphabet (letters, digits, `-`, `_`) and `=`.
fn is_b64_word(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '='))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_region_secrets() {
        // base64url("made-up-secret-berlin-0123456789") split 20/24, then 44 extra characters.
        let script = concat!(
            r#"m.initialSeed("bWFkZS11cC1zZWNyZXQt",window.utimezone.berlin);"#,
            r#"{name:"Europe/Berlin",info:"YmVybGluLTAxMjM0NTY3ODk=","#,
            r#"extras:"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQR"}"#,
        );
        assert_eq!(
            secrets(script),
            [(
                "Berlin".to_string(),
                "made-up-secret-berlin-0123456789".to_string()
            )]
        );
    }

    #[test]
    fn reads_a_secret_whose_encoding_has_a_dash() {
        // base64url uses `-` as well as `_`: "made-up-secret-with-a-dash~>>>>9" encodes to
        // a string with two dashes in it.
        let script = concat!(
            r#"m.initialSeed("bWFkZS11cC1zZWNyZXQt",window.utimezone.london);"#,
            r#"{name:"Europe/London",info:"d2l0aC1hLWRhc2h-Pj4-Pjk=","#,
            r#"extras:"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQR"}"#,
        );
        assert_eq!(
            secrets(script),
            [(
                "London".to_string(),
                "made-up-secret-with-a-dash~>>>>9".to_string()
            )]
        );
    }

    #[test]
    fn ignores_look_alikes() {
        for script in [
            // No time zone entry for the seed.
            r#"m.initialSeed("bWFk",window.utimezone.berlin);"#,
            // The seed is not called on an object.
            r#"(initialSeed("bWFk",window.utimezone.berlin));{name:"Europe/Berlin",info:"x",extras:"y"}"#,
            // Another city.
            r#"m.initialSeed("bWFk",window.utimezone.berlin);{name:"Europe/Paris",info:"x",extras:"y"}"#,
            // Too short to hold anything once the last 44 characters go.
            r#"m.initialSeed("bWFk",window.utimezone.berlin);{name:"Europe/Berlin",info:"x",extras:"y"}"#,
        ] {
            assert!(secrets(script).is_empty(), "{script}");
        }
    }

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
