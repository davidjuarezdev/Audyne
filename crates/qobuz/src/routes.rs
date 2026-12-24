//! Qobuz's two download routes (AUD-11, R-15, ADR 0004), tried in this order:
//!
//! 1. [`LEGACY`]: `track/getFileUrl`, signed with a region secret from the web player, gives
//!    one plain file.
//! 2. [`QBZ1`]: `session/start` then `file/url` give encrypted CMAF segments, which
//!    [`Qbz1Decryptor`] turns back into FLAC.
//!
//! The host runs the fallback: it asks for a plan per route and moves on when the error says
//! the route is at fault (`ServiceError::try_next_route`).

use crate::parse::{self, StreamSession};
use crate::qbz1::Qbz1Decryptor;
use crate::session::QobuzSession;
use crate::{api, sign, web_player};
use audyne_plugin_api::{
    AudioFormat, Codec, Container, DownloadPlan, HttpRequest, Quality, RouteId, Secret,
    ServiceError, Source,
};

/// The most segments one track's plan may list. The recorded track has 30, so this leaves a
/// wide margin. The count comes from Qobuz and the plan is built before anything is fetched,
/// so a bad value must not size a huge list.
const MAX_SEGMENTS: u32 = 10_000;

/// The plain-file route: `track/getFileUrl`.
pub const LEGACY: RouteId = RouteId("legacy");
/// The encrypted-segments route: `session/start` and `file/url`.
pub const QBZ1: RouteId = RouteId("qbz-1");

/// A streaming session is replaced this long before Qobuz says it expires, so it never runs
/// out between planning a download and fetching its segments.
const SESSION_MARGIN_SECS: u64 = 300;

/// Qobuz's format id for the best tier up to `ceiling`.
fn format_id(ceiling: Quality) -> Result<u32, ServiceError> {
    match ceiling {
        Quality::HiRes192 => Ok(27),
        Quality::HiRes96 => Ok(7),
        Quality::Cd => Ok(6),
        Quality::Lossy320 => Ok(5),
        Quality::Lossy128 => Err(ServiceError::Unavailable(
            "Qobuz's lowest tier is MP3 320, above the quality ceiling".into(),
        )),
    }
}

/// The tier a file was served at, from its `format_id`, bit depth and sample rate (a track
/// with no 24/192 master comes back under format 27 at 24/96). Qobuz may serve less than
/// asked (R-14).
fn served_quality(
    endpoint: &str,
    format_id: u32,
    quality: Option<Quality>,
) -> Result<Quality, ServiceError> {
    quality.ok_or_else(|| ServiceError::Parse(format!("{endpoint}: unknown format_id {format_id}")))
}

impl QobuzSession {
    pub(crate) async fn plan_legacy(
        &self,
        track_id: &str,
        ceiling: Quality,
    ) -> Result<DownloadPlan, ServiceError> {
        const ENDPOINT: &str = "track/getFileUrl";
        let format = format_id(ceiling)?.to_string();
        let secrets = self.region_secrets().await?;
        for secret in &secrets {
            let ts = sign::unix_now().to_string();
            let sig = sign::get_file_url(track_id, &format, &ts, secret.expose());
            let params = [
                ("request_ts", ts.as_str()),
                ("request_sig", sig.as_str()),
                ("track_id", track_id),
                ("format_id", format.as_str()),
                ("intent", "stream"),
            ];
            let request = api::get(ENDPOINT, &params, &self.app_id, Some(&self.token));
            let response = self.http.send(request).await?;
            if response.status == 400 {
                // Signature refused: this secret is for another region. Try the next one.
                continue;
            }
            let body = match api::check(ENDPOINT, &response) {
                Ok(body) => body,
                // A bad token answers 401 and stays `Auth`. A 403 from this one endpoint can
                // mean it is blocked or retired (ADR 0004), which says nothing about qbz-1,
                // so let the host try it. If the account really is refused, qbz-1 says so.
                Err(ServiceError::Auth(m)) if response.status == 403 => {
                    return Err(ServiceError::RouteFailed(m));
                }
                Err(e) => return Err(e),
            };
            let file = parse::legacy_file(body)?;
            self.remember_secret(secret);
            if file.sample {
                return Err(ServiceError::Unavailable(format!(
                    "{ENDPOINT}: this account only gets a 30-second preview of track {track_id}"
                )));
            }
            let mp3 = file.format_id == 5
                || file
                    .mime_type
                    .as_deref()
                    .is_some_and(|m| m.contains("mpeg"));
            let (codec, container) = if mp3 {
                (Codec::Mp3, Container::Mp3)
            } else {
                (Codec::Flac, Container::Flac)
            };
            return Ok(DownloadPlan {
                track_id: track_id.to_string(),
                route: LEGACY,
                quality: served_quality(ENDPOINT, file.format_id, file.quality())?,
                format: AudioFormat {
                    codec,
                    container,
                    bit_depth: file.bit_depth,
                    sample_rate_hz: file.sample_rate_hz,
                },
                source: Source::Direct {
                    request: HttpRequest::get(file.url),
                    size: None,
                    decryptor: None,
                },
            });
        }
        self.forget_secrets();
        Err(ServiceError::RouteFailed(format!(
            "{ENDPOINT}: none of the {} region secrets signed the request",
            secrets.len()
        )))
    }

    pub(crate) async fn plan_qbz1(
        &self,
        track_id: &str,
        ceiling: Quality,
    ) -> Result<DownloadPlan, ServiceError> {
        const ENDPOINT: &str = "file/url";
        let format = format_id(ceiling)?.to_string();
        let stream = self.stream_session().await?;
        let ts = sign::unix_now().to_string();
        let sig = sign::file_url(track_id, &format, &ts);
        let params = [
            ("request_ts", ts.as_str()),
            ("request_sig", sig.as_str()),
            ("track_id", track_id),
            ("format_id", format.as_str()),
            ("intent", "stream"),
        ];
        let request = api::get(ENDPOINT, &params, &self.app_id, Some(&self.token))
            .header("X-Session-Id", stream.session_id.expose());
        let response = self.http.send(request).await?;
        let body = api::check(ENDPOINT, &response).inspect_err(|_| {
            // Its lifetime is unconfirmed (AUD-39): don't reuse a session that just failed.
            self.forget_stream_session(&stream);
        })?;
        let file = parse::segmented_file(body)?;

        let flac = file
            .mime_type
            .as_deref()
            .is_some_and(|m| m.contains("flac"));
        if file.format_id == 5 || !flac {
            return Err(ServiceError::RouteFailed(format!(
                "{ENDPOINT}: qbz-1 serves format {} as {}; only FLAC is supported so far",
                file.format_id,
                file.mime_type.as_deref().unwrap_or("an unknown type")
            )));
        }
        let infos = stream.infos.as_ref().ok_or_else(|| {
            ServiceError::RouteFailed("session/start sent no infos to derive keys from".into())
        })?;
        let key = file
            .key
            .as_ref()
            .ok_or_else(|| ServiceError::RouteFailed(format!("{ENDPOINT}: no track key")))?;
        let decryptor = Qbz1Decryptor::new(infos, key)?;
        if !file.url_template.contains("$SEGMENT$") {
            return Err(ServiceError::Parse(format!(
                "{ENDPOINT}: url_template has no $SEGMENT$ placeholder"
            )));
        }
        // Segment 0 is the init segment; then 1..=n_segments. Whether n_segments counts the
        // init segment is unconfirmed (AUD-39). If it does, segment n doesn't exist and its
        // fetch fails; were the list one short, the decryptor's finish() would fail. Either
        // way the download fails loudly instead of writing a short file.
        if file.n_segments > MAX_SEGMENTS {
            return Err(ServiceError::Parse(format!(
                "file/url: {} segments is more than the {MAX_SEGMENTS} a track can have",
                file.n_segments
            )));
        }
        let segments = (0..=file.n_segments)
            .map(|n| HttpRequest::get(file.url_template.replace("$SEGMENT$", &n.to_string())))
            .collect();

        Ok(DownloadPlan {
            track_id: track_id.to_string(),
            route: QBZ1,
            quality: served_quality(ENDPOINT, file.format_id, file.quality())?,
            format: AudioFormat {
                codec: Codec::Flac,
                container: Container::Flac,
                bit_depth: file.bit_depth,
                sample_rate_hz: file.sample_rate_hz,
            },
            source: Source::Segmented {
                segments,
                decryptor: Some(Box::new(decryptor)),
            },
        })
    }

    /// The region secrets, the one that last worked first. Read from the bundle once per
    /// session, and again after every cached secret was refused (the web player may have
    /// changed them). A bundle with none is remembered too, so later downloads go straight
    /// to qbz-1 instead of fetching the web player each time.
    async fn region_secrets(&self) -> Result<Vec<Secret>, ServiceError> {
        let cached = self.secrets.lock().expect("secrets lock").clone();
        if let Some(secrets) = cached {
            if secrets.is_empty() {
                return Err(ServiceError::RouteFailed(
                    "web player: no region secrets in bundle.js (read earlier this session)".into(),
                ));
            }
            return Ok(secrets);
        }
        match web_player::fetch_secrets(self.http.as_ref()).await {
            Ok(fetched) => {
                *self.secrets.lock().expect("secrets lock") = Some(fetched.clone());
                Ok(fetched)
            }
            Err(ServiceError::Parse(m)) => {
                // The page or bundle no longer looks the way we read it. That won't change
                // within this session. Another download may have read the secrets in the
                // meantime; keep those rather than overwrite them with the empty marker.
                self.secrets
                    .lock()
                    .expect("secrets lock")
                    .get_or_insert_with(Vec::new);
                Err(ServiceError::Parse(m))
            }
            // The web player's page and bundle are public and live on their own host, so a
            // 403, a 404, a 429 or a failed connection there says nothing about the account,
            // the track or the API. Only this route needs them: let the host try qbz-1. Not
            // remembered, since it may pass next time.
            Err(ServiceError::Auth(m) | ServiceError::NotFound(m)) => {
                Err(ServiceError::RouteFailed(m))
            }
            Err(ServiceError::Http(e)) => Err(ServiceError::RouteFailed(format!(
                "web player: could not be reached ({e})"
            ))),
            Err(ServiceError::RateLimited { .. }) => {
                Err(ServiceError::RouteFailed("web player: rate limited".into()))
            }
            Err(other) => Err(other),
        }
    }

    /// Drops the cached secrets, so the next download reads the bundle again.
    fn forget_secrets(&self) {
        *self.secrets.lock().expect("secrets lock") = None;
    }

    /// Moves `secret` to the front, so the next download signs with it first.
    fn remember_secret(&self, secret: &Secret) {
        if let Some(secrets) = self.secrets.lock().expect("secrets lock").as_mut()
            && let Some(at) = secrets.iter().position(|s| s == secret)
        {
            let found = secrets.remove(at);
            secrets.insert(0, found);
        }
    }

    /// The qbz-1 streaming session, started on first use and replaced before it expires.
    /// A session that gives no `expires_at` is not reused: its lifetime is unconfirmed
    /// (AUD-39), and one extra `session/start` per download is cheaper than a failed one.
    async fn stream_session(&self) -> Result<StreamSession, ServiceError> {
        let now = sign::unix_now();
        if let Some(session) = self.stream.lock().expect("stream lock").as_ref()
            && session
                .expires_at_unix
                .is_some_and(|expires| expires > now + SESSION_MARGIN_SECS)
        {
            return Ok(session.clone());
        }
        const ENDPOINT: &str = "session/start";
        let ts = now.to_string();
        let sig = sign::session_start(&ts);
        let form = [
            ("profile", "qbz-1"),
            ("request_ts", ts.as_str()),
            ("request_sig", sig.as_str()),
        ];
        let request = api::post_form(ENDPOINT, &form, &self.app_id, Some(&self.token));
        let response = self.http.send(request).await?;
        let session = parse::stream_session(api::check(ENDPOINT, &response)?)?;
        *self.stream.lock().expect("stream lock") = Some(session.clone());
        Ok(session)
    }

    /// Drops `failed` from the cache, unless another download has already replaced it.
    fn forget_stream_session(&self, failed: &StreamSession) {
        let mut cached = self.stream.lock().expect("stream lock");
        if cached
            .as_ref()
            .is_some_and(|s| s.session_id == failed.session_id)
        {
            *cached = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_ceiling_asks_for_its_own_format() {
        assert_eq!(format_id(Quality::HiRes192).unwrap(), 27);
        assert_eq!(format_id(Quality::HiRes96).unwrap(), 7);
        assert_eq!(format_id(Quality::Cd).unwrap(), 6);
        assert_eq!(format_id(Quality::Lossy320).unwrap(), 5);
        assert!(matches!(
            format_id(Quality::Lossy128),
            Err(ServiceError::Unavailable(_))
        ));
    }
}
