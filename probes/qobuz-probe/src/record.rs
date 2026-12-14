//! Saves every API response as a redacted JSON fixture.
//!
//! Redaction is deliberately aggressive: fixtures should be safe to commit later as
//! parser test data. Tokens, session ids, keys, personal fields and signed URL query
//! values are replaced with "<redacted>".

use anyhow::Result;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

const REDACT_KEYS: &[&str] = &[
    "user_auth_token",
    "token",
    "access_token",
    "refresh_token",
    "session_id",
    "infos",
    "key",
    "blob",
    "user_id",
    "email",
    "login",
    "firstname",
    "lastname",
    "display_name",
    "avatar",
    "zipcode",
    "city",
    "birthdate",
    "phone",
    "publicId",
    "private_key",
    "request_sig",
];

/// Inside a `user` object only these keys survive (subscription/plan info is the useful bit).
const USER_KEEP: &[&str] = &[
    "credential",
    "subscription",
    "country_code",
    "zone",
    "store",
    "store_features",
];

/// Signed-URL query params whose values are harmless and useful to keep.
const URL_KEEP_PARAMS: &[&str] = &["fmt", "profile", "segment", "format_id"];

/// Where file/url's `url_template` puts the segment number. Kept wherever it appears.
const SEGMENT_PLACEHOLDER: &str = "$SEGMENT$";

pub fn redact(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut out = Map::new();
            for (k, val) in m {
                let nv = if REDACT_KEYS.contains(&k.as_str()) && !val.is_null() {
                    json!("<redacted>")
                } else if k == "user" && val.is_object() {
                    let mut kept = Map::new();
                    for (uk, uv) in val.as_object().unwrap() {
                        if USER_KEEP.contains(&uk.as_str()) {
                            kept.insert(uk.clone(), redact(uv));
                        }
                    }
                    Value::Object(kept)
                } else {
                    redact(val)
                };
                out.insert(k.clone(), nv);
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(redact).collect()),
        Value::String(s) if s.starts_with("http") => Value::String(redact_url(s)),
        other => other.clone(),
    }
}

pub fn redact_url(u: &str) -> String {
    let Some((base, query)) = u.split_once('?') else {
        return u.to_string();
    };
    let params: Vec<String> = query
        .split('&')
        .map(|kv| match kv.split_once('=') {
            Some((k, v)) if URL_KEEP_PARAMS.contains(&k) || v == SEGMENT_PLACEHOLDER => {
                format!("{k}={v}")
            }
            Some((k, _)) => format!("{k}=<redacted>"),
            None => kv.to_string(),
        })
        .collect();
    format!("{base}?{}", params.join("&"))
}

pub struct Recorder {
    pub dir: PathBuf,
    n: usize,
}

impl Recorder {
    pub fn new(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir.join("fixtures"))?;
        Ok(Self {
            dir: dir.to_path_buf(),
            n: 0,
        })
    }

    /// Save one exchange. `body` is parsed as JSON when possible, else stored as text.
    pub fn save(&mut self, name: &str, endpoint: &str, status: u16, body: &str) -> Result<PathBuf> {
        self.n += 1;
        let parsed = serde_json::from_str::<Value>(body)
            .map(|v| redact(&v))
            .unwrap_or_else(|_| json!(truncate(body, 2000)));
        let doc = json!({
            "endpoint": endpoint,
            "status": status,
            "body": parsed,
        });
        let path = self
            .dir
            .join("fixtures")
            .join(format!("{:02}-{name}.json", self.n));
        std::fs::write(&path, serde_json::to_string_pretty(&doc)?)?;
        Ok(path)
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.len() <= n {
        s.to_string()
    } else {
        let mut end = n;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…[{} more bytes]", &s[..end], s.len() - end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_secrets_and_personal_fields() {
        let v = json!({
            "user_auth_token": "abc",
            "user": {"id": 1, "email": "x@y", "credential": {"parameters": {"lossless_streaming": true}}},
            "url": "https://s.example/file?uid=9&fmt=6&hmac=zz",
            "track_id": 123,
        });
        let r = redact(&v);
        assert_eq!(r["user_auth_token"], "<redacted>");
        assert!(r["user"].get("email").is_none());
        assert!(r["user"].get("id").is_none());
        assert_eq!(
            r["user"]["credential"]["parameters"]["lossless_streaming"],
            true
        );
        assert_eq!(
            r["url"],
            "https://s.example/file?uid=<redacted>&fmt=6&hmac=<redacted>"
        );
        assert_eq!(r["track_id"], 123);
    }

    #[test]
    fn keeps_the_segment_placeholder_in_url_templates() {
        // file/url's url_template marks where the segment number goes. The placeholder is
        // not a secret, and the plugin's tests need it to expand the template.
        assert_eq!(
            redact_url("https://s.example/file?uid=9&s=$SEGMENT$&hmac=zz"),
            "https://s.example/file?uid=<redacted>&s=$SEGMENT$&hmac=<redacted>"
        );
    }
}
