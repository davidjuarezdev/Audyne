//! Building Qobuz API requests and reading their status codes.
//!
//! The plugin never sends anything itself: it builds [`HttpRequest`]s here and hands them to
//! the host's `HttpClient`.

use crate::parse;
use audyne_plugin_api::{Body, HttpRequest, HttpResponse, Secret, ServiceError};
use std::time::Duration;

pub(crate) const API_URL: &str = "https://www.qobuz.com/api.json/0.2/";

/// A GET request to `endpoint` with the app id header and, when signed in, the token.
pub(crate) fn get(
    endpoint: &str,
    params: &[(&str, &str)],
    app_id: &str,
    token: Option<&Secret>,
) -> HttpRequest {
    let request = HttpRequest::get(with_query(&format!("{API_URL}{endpoint}"), params));
    authorize(request, app_id, token)
}

/// A form POST to `endpoint`, authorized like [`get`]. `session/start` is one.
pub(crate) fn post_form(
    endpoint: &str,
    form: &[(&str, &str)],
    app_id: &str,
    token: Option<&Secret>,
) -> HttpRequest {
    let fields = form
        .iter()
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect();
    let request = HttpRequest::post(format!("{API_URL}{endpoint}"), Body::Form(fields));
    authorize(request, app_id, token)
}

fn authorize(request: HttpRequest, app_id: &str, token: Option<&Secret>) -> HttpRequest {
    let request = request.header("X-App-Id", app_id);
    let Some(token) = token else {
        return request;
    };
    let token = token.expose();
    // Tokens from the browser sign-in can be JWTs, which Qobuz takes as bearer tokens.
    if token.matches('.').count() == 2 {
        request.header("Authorization", format!("Bearer {token}"))
    } else {
        request.header("X-User-Auth-Token", token)
    }
}

/// `base?name=value&...`, with names and values percent-encoded.
pub(crate) fn with_query(base: &str, params: &[(&str, &str)]) -> String {
    if params.is_empty() {
        return base.to_string();
    }
    let query: Vec<String> = params
        .iter()
        .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
        .collect();
    format!("{base}?{}", query.join("&"))
}

/// Percent-encodes everything but the URL-safe characters `A-Z a-z 0-9 - . _ ~`.
pub(crate) fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The body of a successful response, or the error its status code means.
///
/// The service's own error message is kept when it sends one, because it is usually the
/// clearest explanation ("Invalid username/email and password combination").
pub(crate) fn check<'a>(
    endpoint: &str,
    response: &'a HttpResponse,
) -> Result<&'a [u8], ServiceError> {
    if response.is_success() {
        return Ok(&response.body);
    }
    let detail = parse::api_error(&response.body)
        .map(|e| e.message)
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| format!("HTTP {}", response.status));
    let what = format!("{endpoint}: {detail}");
    Err(match response.status {
        401 | 403 => ServiceError::Auth(what),
        404 => ServiceError::NotFound(what),
        429 => ServiceError::RateLimited {
            retry_after: response
                .header("Retry-After")
                .and_then(|s| s.trim().parse().ok())
                .map(Duration::from_secs),
        },
        _ => ServiceError::RouteFailed(what),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(status: u16, body: &str) -> HttpResponse {
        HttpResponse {
            status,
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn encodes_reserved_characters() {
        assert_eq!(encode("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
        assert_eq!(encode("Safe-._~09"), "Safe-._~09");
        assert_eq!(
            with_query("https://x/y", &[("redirect_url", "http://localhost:1234")]),
            "https://x/y?redirect_url=http%3A%2F%2Flocalhost%3A1234"
        );
        assert_eq!(with_query("https://x/y", &[]), "https://x/y");
    }

    #[test]
    fn token_goes_in_the_right_header() {
        let plain = get("user/login", &[], "123", Some(&Secret::new("abc")));
        assert!(
            plain
                .headers
                .contains(&("X-User-Auth-Token".into(), "abc".into()))
        );
        let jwt = get("user/login", &[], "123", Some(&Secret::new("a.b.c")));
        assert!(
            jwt.headers
                .contains(&("Authorization".into(), "Bearer a.b.c".into()))
        );
        assert!(jwt.headers.contains(&("X-App-Id".into(), "123".into())));
        let signed_out = get("track/get", &[], "123", None);
        assert_eq!(signed_out.headers.len(), 1);
    }

    #[test]
    fn status_codes_map_to_errors() {
        let ok = response(200, "{}");
        assert_eq!(check("x", &ok).unwrap(), b"{}");

        let bad_password = response(
            401,
            r#"{"status":"error","code":401,"message":"Invalid username/email and password combination"}"#,
        );
        assert_eq!(
            check("user/login", &bad_password).unwrap_err(),
            ServiceError::Auth(
                "user/login: Invalid username/email and password combination".into()
            )
        );
        assert!(matches!(
            check("track/get", &response(404, "")).unwrap_err(),
            ServiceError::NotFound(m) if m == "track/get: HTTP 404"
        ));
        assert!(matches!(
            check("x", &response(503, "<html>")).unwrap_err(),
            ServiceError::RouteFailed(_)
        ));

        let mut limited = response(429, "");
        limited.headers.push(("retry-after".into(), "7".into()));
        assert_eq!(
            check("x", &limited).unwrap_err(),
            ServiceError::RateLimited {
                retry_after: Some(Duration::from_secs(7))
            }
        );
    }
}
