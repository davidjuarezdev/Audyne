//! Finds secrets that a fixture should not contain (R-32).
//!
//! Three checks, from exact to heuristic:
//!
//! 1. A field whose name says it holds a secret (`token`, `session_id`, `key`, ...) must be
//!    `"<redacted>"` or null.
//! 2. A URL's query values must be redacted, except a few harmless parameters (`fmt`,
//!    `profile`, ...) and the `$SEGMENT$` placeholder of qbz-1 URL templates. Qobuz signs
//!    file URLs in the query (`hmac`, `eid`, ...), so this is where signatures hide.
//! 3. Any string with a long run of letters and digits mixed is flagged, whatever its field
//!    name, because that is what tokens and keys look like.
//!
//! Reports name the JSON path of the problem, never the value: test output ends up in CI
//! logs.

use serde_json::Value;

pub const REDACTED: &str = "<redacted>";

/// Field names whose values are secrets or personal data (compared case-insensitively).
const SECRET_FIELDS: &[&str] = &[
    "user_auth_token",
    "token",
    "access_token",
    "refresh_token",
    "id_token",
    "session_id",
    "infos",
    "key",
    "private_key",
    "secret",
    "secrets",
    "app_secret",
    "password",
    "request_sig",
    "signature",
    "blob",
    "user_id",
    "email",
    "login",
];

/// URL query parameters whose values are safe to keep.
const SAFE_QUERY_PARAMS: &[&str] = &["fmt", "profile", "segment", "format_id"];

/// Where qbz-1 URL templates put the segment number. Not a secret.
const SEGMENT_PLACEHOLDER: &str = "$SEGMENT$";

/// A run of at least this many token-like characters is treated as a secret.
const OPAQUE_RUN: usize = 32;

/// Returns one line per suspected secret, naming where it is but never what it is.
pub fn find_leaks(fixture: &Value) -> Vec<String> {
    let mut leaks = Vec::new();
    walk(fixture, "", &mut leaks);
    leaks
}

fn walk(value: &Value, path: &str, leaks: &mut Vec<String>) {
    match value {
        Value::Object(fields) => {
            for (name, field) in fields {
                let field_path = if path.is_empty() {
                    name.clone()
                } else {
                    format!("{path}.{name}")
                };
                if is_secret_field(name) {
                    if !is_redacted(field) {
                        leaks.push(format!("{field_path} is not redacted"));
                    }
                } else {
                    walk(field, &field_path, leaks);
                }
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                walk(item, &format!("{path}[{i}]"), leaks);
            }
        }
        Value::String(text) => check_string(text, path, leaks),
        _ => {}
    }
}

fn is_secret_field(name: &str) -> bool {
    SECRET_FIELDS.iter().any(|s| s.eq_ignore_ascii_case(name))
}

fn is_redacted(value: &Value) -> bool {
    value.is_null() || value.as_str() == Some(REDACTED)
}

fn check_string(text: &str, path: &str, leaks: &mut Vec<String>) {
    let is_url = text.starts_with("http://") || text.starts_with("https://");
    if let Some((_, query)) = text.split_once('?').filter(|_| is_url) {
        for pair in query.split('&') {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            let safe = value.is_empty()
                || value == REDACTED
                || value == SEGMENT_PLACEHOLDER
                || SAFE_QUERY_PARAMS.contains(&name);
            if !safe {
                leaks.push(format!("{path} has an unredacted query value for `{name}`"));
            }
        }
    }
    if has_opaque_run(text) {
        leaks.push(format!(
            "{path} holds a long opaque string that looks like a secret"
        ));
    }
}

/// True if `text` has a run of at least [`OPAQUE_RUN`] characters from the base64 and
/// base64url alphabets (minus `/` and `-`, which also split ordinary paths, ids and UUIDs),
/// with both letters and digits in it.
fn has_opaque_run(text: &str) -> bool {
    let is_token_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '=' | '_');
    text.split(|c: char| !is_token_char(c)).any(|run| {
        run.len() >= OPAQUE_RUN
            && run.chars().any(|c| c.is_ascii_digit())
            && run.chars().any(|c| c.is_ascii_alphabetic())
    })
}
