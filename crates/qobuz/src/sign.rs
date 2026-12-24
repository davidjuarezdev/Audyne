//! Request signatures for the download endpoints.
//!
//! Qobuz signs `track/getFileUrl`, `session/start` and `file/url` with an MD5 over the
//! endpoint's name, its arguments sorted by name, a Unix timestamp and a secret:
//!
//! - legacy (`track/getFileUrl`): a region secret from the web player's bundle;
//! - qbz-1 (`session/start`, `file/url`): a constant from the web player (`QBZ_IKM`), the same
//!   bytes the decryptor uses as its key-derivation input.
//!
//! Same scheme as the Phase 0 probe. Signatures are request parameters, so they are never
//! logged: `HttpRequest`'s `Debug` hides the query string.

/// `QBZ_IKM` from the web player, as the hex text the signatures append.
const QBZ_IKM_HEX: &str = "abb21364945c0583309667d13ca3d93a";

/// Seconds since 1970, for `request_ts`.
pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

fn md5_hex(text: &str) -> String {
    format!("{:x}", md5::compute(text.as_bytes()))
}

/// `method` (the endpoint without its slash, such as `trackgetFileUrl`), then each argument
/// as name and value in name order, then the timestamp and the secret.
fn signature(method: &str, sorted_args: &[(&str, &str)], ts: &str, secret: &str) -> String {
    let mut text = method.to_string();
    for (name, value) in sorted_args {
        text.push_str(name);
        text.push_str(value);
    }
    text.push_str(ts);
    text.push_str(secret);
    md5_hex(&text)
}

/// `track/getFileUrl`, signed with a region secret.
pub(crate) fn get_file_url(track_id: &str, format_id: &str, ts: &str, secret: &str) -> String {
    signature(
        "trackgetFileUrl",
        &[
            ("format_id", format_id),
            ("intent", "stream"),
            ("track_id", track_id),
        ],
        ts,
        secret,
    )
}

/// `session/start` for the qbz-1 profile.
pub(crate) fn session_start(ts: &str) -> String {
    signature("sessionstart", &[("profile", "qbz-1")], ts, QBZ_IKM_HEX)
}

/// `file/url`.
pub(crate) fn file_url(track_id: &str, format_id: &str, ts: &str) -> String {
    signature(
        "fileurl",
        &[
            ("format_id", format_id),
            ("intent", "stream"),
            ("track_id", track_id),
        ],
        ts,
        QBZ_IKM_HEX,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_the_way_the_probe_did() {
        // The probe's legacy signature, spelled out by hand.
        assert_eq!(
            get_file_url("1", "27", "1700000000", "s3cret"),
            md5_hex("trackgetFileUrlformat_id27intentstreamtrack_id11700000000s3cret")
        );
        assert_eq!(
            session_start("1700000000"),
            md5_hex("sessionstartprofileqbz-11700000000abb21364945c0583309667d13ca3d93a")
        );
    }

    #[test]
    fn md5_hex_is_lowercase_and_32_characters() {
        // MD5("abc"), from RFC 1321's test suite.
        assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
    }
}
