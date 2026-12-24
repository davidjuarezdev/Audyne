//! Turns Qobuz API response bodies into Audyne's types (AUD-14, R-63).
//!
//! One function per endpoint. Each takes the raw body bytes the host's `HttpClient` returned
//! and either gives back a value or `ServiceError::Parse` naming what was missing. None of
//! them panic, whatever the bytes. How lenient they are is decided in [`json`]: unknown
//! fields are ignored, optional fields that are missing or of the wrong type become `None`,
//! and only the fields a download cannot do without are required.
//!
//! | Function | Endpoint | Required fields |
//! |---|---|---|
//! | [`track`] | `track/get` | `id`, `title` |
//! | [`album`] | `album/get` | `id`, `title`, and `id` + `title` of each listed track |
//! | [`legacy_file`] | `track/getFileUrl` | `url` |
//! | [`stream_session`] | `session/start` | `session_id` |
//! | [`segmented_file`] | `file/url` | `url_template`, `n_segments` |
//! | [`sign_in`] | `oauth/callback`, `user/login` | a token |
//! | [`api_error`] | any error body | (none: returns `None` if it is not one) |
//!
//! Turning HTTP status codes into errors (401 means sign in again, and so on) belongs to the
//! routes that make the calls, not here.

mod json;

use audyne_plugin_api::{AlbumInfo, Artist, Quality, Secret, ServiceError, TrackInfo};
use json::Node;
use std::collections::BTreeMap;
use std::fmt;

// ------------------------------------------------------------- formats and quality

/// Maps a Qobuz `format_id` to Audyne's quality tier.
pub fn quality_of_format(format_id: u32) -> Option<Quality> {
    match format_id {
        5 => Some(Quality::Lossy320),
        6 => Some(Quality::Cd),
        7 => Some(Quality::HiRes96),
        27 => Some(Quality::HiRes192),
        _ => None,
    }
}

/// The best tier a track or album lists, from its maximum bit depth and sample rate.
///
/// Qobuz gives the rate in kHz here (44.1, 96, 192). Both values are needed: 24-bit alone
/// could be 24/96 or 24/192.
fn quality_from_max(bit_depth: Option<f64>, rate_khz: Option<f64>) -> Option<Quality> {
    match (bit_depth?, rate_khz?) {
        (b, r) if b >= 24.0 && r > 96.0 => Some(Quality::HiRes192),
        (b, _) if b >= 24.0 => Some(Quality::HiRes96),
        (b, _) if b >= 16.0 => Some(Quality::Cd),
        _ => None,
    }
}

/// The tier a file was actually served at. `format_id` is the tier Qobuz delivered under, but
/// a track with no 24/192 master comes back under format 27 at 24/96 (see the plugin
/// contract, "Quality is a shared ladder"). So for lossless files the returned bit depth and
/// sample rate win when both are present, never raising the tier above the format's.
fn served_quality(format_id: u32, bit_depth: Option<u8>, rate_hz: Option<u32>) -> Option<Quality> {
    let tier = quality_of_format(format_id)?;
    if tier < Quality::Cd {
        return Some(tier);
    }
    let measured = quality_from_max(
        bit_depth.map(f64::from),
        rate_hz.map(|hz| f64::from(hz) / 1000.0),
    );
    Some(measured.map_or(tier, |m| m.min(tier)))
}

/// A sample rate in Hz. `track/getFileUrl` sends kHz (44.1) and `file/url` sends Hz
/// (44100); no real rate is below 1000 Hz, so the size tells them apart.
fn rate_hz(node: Node<'_>) -> Option<u32> {
    let rate = node.number().filter(|r| *r > 0.0)?;
    let hz = if rate < 1000.0 { rate * 1000.0 } else { rate };
    u32::try_from(hz.round() as u64).ok()
}

// ------------------------------------------------------------- errors

/// The body Qobuz sends with most errors: `{"status": "error", "code": 400, "message": ...}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    pub code: Option<u32>,
    pub message: String,
}

/// Reads an error body. `None` if the body is not one (including a normal response).
pub fn api_error(body: &[u8]) -> Option<ApiError> {
    let doc = json::parse("error", body).ok()?;
    let root = doc.root();
    let status = root.get("status").text();
    // An explicit success is never an error, even when it carries a message.
    if matches!(status.as_deref(), Some("success" | "ok")) {
        return None;
    }
    let is_error = status.as_deref() == Some("error");
    let message = root.get("message").text();
    if !is_error && message.is_none() {
        return None;
    }
    Some(ApiError {
        code: root.get("code").u32(),
        message: message.unwrap_or_default(),
    })
}

// ------------------------------------------------------------- sign-in

/// What a sign-in call returned: the token, who it belongs to, and the account's plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignIn {
    pub token: Secret,
    pub user_id: Option<String>,
    pub account: Account,
}

/// The account's subscription, as far as `user/login` says. All `None` when the endpoint
/// does not include it (`oauth/callback` never does).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Account {
    /// The plan's short name, such as "Studio".
    pub plan: Option<String>,
    pub lossless_streaming: Option<bool>,
    pub hires_streaming: Option<bool>,
}

/// `oauth/callback` (browser sign-in) or `user/login` (password or token sign-in).
///
/// `oauth/callback` puts `token` and `user_id` at the top; `user/login` sends
/// `user_auth_token` and a `user` object. Both shapes are accepted from either endpoint.
pub fn sign_in(endpoint: &'static str, body: &[u8]) -> Result<SignIn, ServiceError> {
    let doc = json::parse(endpoint, body)?;
    let root = doc.root();
    let token = root
        .get("user_auth_token")
        .text()
        .or_else(|| root.get("token").text())
        .ok_or_else(|| root.get("user_auth_token").missing())?;
    let user = root.get("user");
    let params = user.get("credential").get("parameters");
    Ok(SignIn {
        token: Secret::new(token),
        user_id: user.get("id").text().or_else(|| root.get("user_id").text()),
        account: Account {
            plan: params.get("short_label").text(),
            lossless_streaming: params.get("lossless_streaming").flag(),
            hires_streaming: params.get("hires_streaming").flag(),
        },
    })
}

// ------------------------------------------------------------- metadata

/// `track/get`: one track, with a summary of its album.
pub fn track(body: &[u8]) -> Result<TrackInfo, ServiceError> {
    let doc = json::parse("track/get", body)?;
    let root = doc.root();
    read_track(&root, &root.get("album"))
}

/// `album/get`: an album and, when listed, its tracks in order.
pub fn album(body: &[u8]) -> Result<AlbumInfo, ServiceError> {
    let doc = json::parse("album/get", body)?;
    let root = doc.root();
    let mut album = read_album_summary(&root)?;
    for item in root.get("tracks").get("items").items() {
        let mut track = read_track(&item, &root)?;
        // Tracks inside an album do not repeat the album; fill it in.
        track.album_id.get_or_insert_with(|| album.id.clone());
        track.album_title.get_or_insert_with(|| album.title.clone());
        album.tracks.push(track);
    }
    Ok(album)
}

/// How many tracks an `album/get` album has across all its pages: `tracks.total`, or the
/// album's `tracks_count` when the page leaves the total out. `None` when neither is given.
///
/// A `tracks.total` that is there but unusable is an error, not "one page": guessing would
/// let a partial album pass for a whole one.
pub fn album_track_total(body: &[u8]) -> Result<Option<u32>, ServiceError> {
    let doc = json::parse("album/get", body)?;
    let root = doc.root();
    let total = root.get("tracks").get("total");
    if !total.is_null() {
        return total.require_u32().map(Some);
    }
    Ok(root.get("tracks_count").u32())
}

/// Reads a track object. `album` is the album it belongs to (the nested `album` field of
/// `track/get`, or the album itself for `album/get`), used for the album fields and as the
/// fallback artist.
fn read_track(node: &Node<'_>, album: &Node<'_>) -> Result<TrackInfo, ServiceError> {
    let mut artists: Vec<Artist> = read_artist(&node.get("performer")).into_iter().collect();
    if artists.is_empty() {
        artists.extend(read_artist(&album.get("artist")));
    }

    let mut extra = BTreeMap::new();
    for (key, value) in [
        ("composer", node.get("composer").get("name").text()),
        ("work", node.get("work").text()),
        ("copyright", node.get("copyright").text()),
        ("performers", node.get("performers").text()),
    ] {
        if let Some(value) = value {
            extra.insert(key.to_string(), value);
        }
    }

    Ok(TrackInfo {
        id: node.get("id").require_text()?,
        title: node.get("title").require_text()?,
        version: node.get("version").text(),
        artists,
        album_id: album.get("id").text(),
        album_title: album.get("title").text(),
        track_number: node.get("track_number").u32(),
        disc_number: node.get("media_number").u32(),
        duration_secs: node.get("duration").u32(),
        isrc: node.get("isrc").text(),
        explicit: node.get("parental_warning").flag().unwrap_or(false),
        max_quality: quality_from_max(
            node.get("maximum_bit_depth").number(),
            node.get("maximum_sampling_rate").number(),
        ),
        // A missing flag is no proof the track is blocked; planning a route will say so.
        streamable: node.get("streamable").flag().unwrap_or(true),
        extra,
    })
}

/// Everything about an album except its tracks.
fn read_album_summary(node: &Node<'_>) -> Result<AlbumInfo, ServiceError> {
    let mut artists: Vec<Artist> = node
        .get("artists")
        .items()
        .iter()
        .filter_map(read_artist)
        .collect();
    if artists.is_empty() {
        artists.extend(read_artist(&node.get("artist")));
    }

    // `label` is usually an object, sometimes a bare name.
    let label = node.get("label");
    let label = label.get("name").text().or_else(|| label.text());

    let mut extra = BTreeMap::new();
    if let Some(qobuz_id) = node.get("qobuz_id").text() {
        extra.insert("qobuz_id".to_string(), qobuz_id);
    }
    if let Some(copyright) = node.get("copyright").text() {
        extra.insert("copyright".to_string(), copyright);
    }

    Ok(AlbumInfo {
        id: node.get("id").require_text()?,
        title: node.get("title").require_text()?,
        version: node.get("version").text(),
        artists,
        release_date: node
            .get("release_date_original")
            .text()
            .or_else(|| node.get("release_date").text()),
        label,
        upc: node.get("upc").text(),
        genres: node.get("genre").get("name").text().into_iter().collect(),
        cover_url: ["mega", "large", "small", "thumbnail"]
            .iter()
            .find_map(|size| node.get("image").get(size).text()),
        track_count: node.get("tracks_count").u32(),
        disc_count: node.get("media_count").u32(),
        tracks: Vec::new(),
        extra,
    })
}

/// An `{ "id": ..., "name": ... }` object. Needs at least a name.
fn read_artist(node: &Node<'_>) -> Option<Artist> {
    if !node.is_object() {
        return None;
    }
    Some(Artist {
        id: node.get("id").text(),
        name: node.get("name").text()?,
    })
}

// ------------------------------------------------------------- legacy route

/// `track/getFileUrl`: one plain file (the legacy route).
///
/// Its `Debug` output hides the URL's query string, which carries the signature.
#[derive(Clone, PartialEq, Eq)]
pub struct LegacyFile {
    pub track_id: String,
    pub format_id: u32,
    /// Signed and short-lived. Never log it with its query string.
    pub url: String,
    pub mime_type: Option<String>,
    pub bit_depth: Option<u8>,
    pub sample_rate_hz: Option<u32>,
    pub duration_secs: Option<u32>,
    /// True when Qobuz only offers a 30-second preview to this account.
    pub sample: bool,
}

impl LegacyFile {
    /// What was actually served: see [`served_quality`].
    pub fn quality(&self) -> Option<Quality> {
        served_quality(self.format_id, self.bit_depth, self.sample_rate_hz)
    }
}

impl fmt::Debug for LegacyFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LegacyFile")
            .field("track_id", &self.track_id)
            .field("format_id", &self.format_id)
            .field("url", &SignedUrl(&self.url))
            .field("mime_type", &self.mime_type)
            .field("bit_depth", &self.bit_depth)
            .field("sample_rate_hz", &self.sample_rate_hz)
            .field("duration_secs", &self.duration_secs)
            .field("sample", &self.sample)
            .finish()
    }
}

pub fn legacy_file(body: &[u8]) -> Result<LegacyFile, ServiceError> {
    let doc = json::parse("track/getFileUrl", body)?;
    let root = doc.root();
    Ok(LegacyFile {
        url: root.get("url").require_string()?,
        track_id: root.get("track_id").text().unwrap_or_default(),
        format_id: root.get("format_id").u32().unwrap_or_default(),
        mime_type: root.get("mime_type").text(),
        bit_depth: root.get("bit_depth").u8(),
        sample_rate_hz: rate_hz(root.get("sampling_rate")),
        duration_secs: root.get("duration").u32(),
        sample: root.get("sample").flag().unwrap_or(false),
    })
}

// ------------------------------------------------------------- qbz-1 route

/// `session/start`: the streaming session every `file/url` call needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamSession {
    pub session_id: Secret,
    /// `"salt.info"` (both base64url): the qbz-1 decryptor derives the session key from it.
    /// Optional here so a parse never fails on it; the decryptor reports its absence.
    pub infos: Option<Secret>,
    /// Unix seconds.
    pub expires_at_unix: Option<u64>,
    /// `"qbz-1"` so far.
    pub profile: Option<String>,
}

pub fn stream_session(body: &[u8]) -> Result<StreamSession, ServiceError> {
    let doc = json::parse("session/start", body)?;
    let root = doc.root();
    Ok(StreamSession {
        session_id: Secret::new(root.get("session_id").require_text()?),
        infos: root.get("infos").text().map(Secret::new),
        expires_at_unix: root.get("expires_at").uint(),
        profile: root.get("profile").text(),
    })
}

/// `file/url`: an encrypted, segmented stream (the qbz-1 route).
///
/// Its `Debug` output hides the URL template's query string, which carries the signature.
#[derive(Clone, PartialEq, Eq)]
pub struct SegmentedFile {
    pub track_id: String,
    pub format_id: u32,
    /// Segment URL with a `$SEGMENT$` placeholder. Signed and short-lived.
    pub url_template: String,
    /// Segment count as Qobuz reports it. It differs by format; whether it includes the
    /// init segment is not confirmed yet (AUD-39).
    pub n_segments: u32,
    /// The wrapped track key. The decryptor unwraps it with the session's key.
    pub key: Option<Secret>,
    pub key_id: Option<String>,
    pub mime_type: Option<String>,
    pub bit_depth: Option<u8>,
    pub sample_rate_hz: Option<u32>,
    pub duration_secs: Option<u32>,
}

impl SegmentedFile {
    /// What was actually served: see [`served_quality`].
    pub fn quality(&self) -> Option<Quality> {
        served_quality(self.format_id, self.bit_depth, self.sample_rate_hz)
    }
}

impl fmt::Debug for SegmentedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SegmentedFile")
            .field("track_id", &self.track_id)
            .field("format_id", &self.format_id)
            .field("url_template", &SignedUrl(&self.url_template))
            .field("n_segments", &self.n_segments)
            .field("key", &self.key)
            .field("key_id", &self.key_id)
            .field("mime_type", &self.mime_type)
            .field("bit_depth", &self.bit_depth)
            .field("sample_rate_hz", &self.sample_rate_hz)
            .field("duration_secs", &self.duration_secs)
            .finish()
    }
}

/// Prints a signed URL without its query string, so logs never carry a usable link.
struct SignedUrl<'a>(&'a str);

impl fmt::Debug for SignedUrl<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.split_once('?') {
            Some((base, _)) => write!(f, "\"{base}?<redacted>\""),
            None => write!(f, "{:?}", self.0),
        }
    }
}

pub fn segmented_file(body: &[u8]) -> Result<SegmentedFile, ServiceError> {
    let doc = json::parse("file/url", body)?;
    let root = doc.root();
    Ok(SegmentedFile {
        url_template: root.get("url_template").require_string()?,
        n_segments: root.get("n_segments").require_u32()?,
        track_id: root.get("track_id").text().unwrap_or_default(),
        format_id: root.get("format_id").u32().unwrap_or_default(),
        key: root.get("key").text().map(Secret::new),
        key_id: root.get("key_id").text(),
        mime_type: root.get("mime_type").text(),
        // Spelled `bits_depth` by this endpoint; accept the usual spelling too.
        bit_depth: root
            .get("bits_depth")
            .u8()
            .or_else(|| root.get("bit_depth").u8()),
        sample_rate_hz: rate_hz(root.get("sampling_rate")),
        duration_secs: root.get("duration").u32(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_ids_map_to_tiers() {
        assert_eq!(quality_of_format(5), Some(Quality::Lossy320));
        assert_eq!(quality_of_format(6), Some(Quality::Cd));
        assert_eq!(quality_of_format(7), Some(Quality::HiRes96));
        assert_eq!(quality_of_format(27), Some(Quality::HiRes192));
        assert_eq!(quality_of_format(4), None);
    }

    #[test]
    fn max_quality_needs_depth_and_rate() {
        assert_eq!(
            quality_from_max(Some(24.0), Some(192.0)),
            Some(Quality::HiRes192)
        );
        assert_eq!(
            quality_from_max(Some(24.0), Some(176.4)),
            Some(Quality::HiRes192)
        );
        assert_eq!(
            quality_from_max(Some(24.0), Some(96.0)),
            Some(Quality::HiRes96)
        );
        assert_eq!(
            quality_from_max(Some(24.0), Some(44.1)),
            Some(Quality::HiRes96)
        );
        assert_eq!(quality_from_max(Some(16.0), Some(44.1)), Some(Quality::Cd));
        assert_eq!(quality_from_max(Some(24.0), None), None);
        assert_eq!(quality_from_max(None, Some(96.0)), None);
    }

    #[test]
    fn sign_in_from_oauth_callback() {
        let s = sign_in("oauth/callback", br#"{"token":"t-1","user_id":42}"#).unwrap();
        assert_eq!(s.token.expose(), "t-1");
        assert_eq!(s.user_id.as_deref(), Some("42"));
        assert_eq!(s.account, Account::default());
    }

    #[test]
    fn sign_in_from_user_login_with_plan() {
        let body = br#"{"user_auth_token":"t-2","user":{"id":7,"credential":{"parameters":
            {"short_label":"Studio","lossless_streaming":true,"hires_streaming":false}}}}"#;
        let s = sign_in("user/login", body).unwrap();
        assert_eq!(s.token.expose(), "t-2");
        assert_eq!(s.user_id.as_deref(), Some("7"));
        assert_eq!(s.account.plan.as_deref(), Some("Studio"));
        assert_eq!(s.account.lossless_streaming, Some(true));
        assert_eq!(s.account.hires_streaming, Some(false));
    }

    #[test]
    fn sign_in_without_a_token_names_the_field() {
        let err = sign_in("user/login", br#"{"user":{"id":7}}"#).unwrap_err();
        assert_eq!(
            err,
            ServiceError::Parse("user/login: missing or unusable `user_auth_token`".into())
        );
    }

    #[test]
    fn error_bodies_are_recognised_loosely() {
        let e = api_error(
            br#"{"status":"error","code":"401","message":"User authentication is required."}"#,
        )
        .unwrap();
        assert_eq!(e.code, Some(401));
        // No `status` field, but a message: still an error body.
        assert!(api_error(br#"{"message":"Not found"}"#).is_some());
        assert!(api_error(br#"{"status":"error"}"#).is_some());
        assert!(api_error(br#"{"url":"https://x"}"#).is_none());
    }
}
