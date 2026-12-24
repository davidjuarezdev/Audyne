//! The signed-in half of the plugin.

use crate::api;
use crate::parse::{self, Account};
use audyne_plugin_api::{
    AlbumInfo, DownloadPlan, HttpClient, MediaKind, MediaRef, Quality, Resolved, RouteId, Secret,
    ServiceError, ServiceSession, async_trait,
};
use std::sync::Arc;

/// Tracks asked for per `album/get` page: the most Qobuz's public clients ask for.
const ALBUM_PAGE: u32 = 500;

/// A signed-in Qobuz session, made by [`QobuzPlugin::connect`](crate::QobuzPlugin).
pub struct QobuzSession {
    pub(crate) http: Arc<dyn HttpClient>,
    pub(crate) app_id: String,
    pub(crate) token: Secret,
    pub(crate) user_id: String,
    pub(crate) account: Account,
}

impl QobuzSession {
    /// The account's plan, as Qobuz reported it at sign-in. A lapsed subscription shows
    /// here first (no lossless streaming), before any download fails.
    pub fn account(&self) -> &Account {
        &self.account
    }

    pub fn user_id(&self) -> &str {
        &self.user_id
    }

    /// `album/get`, following its track pages: a box set can list more tracks than one
    /// response holds, and a partial album must never pass for a whole one.
    async fn album(&self, album_id: &str) -> Result<AlbumInfo, ServiceError> {
        let first = self.album_page(album_id, 0).await?;
        let mut album = parse::album(&first)?;
        let Some(total) = parse::album_track_total(&first)? else {
            return Ok(album);
        };
        let total = total as usize;
        while album.tracks.len() < total {
            let more = parse::album(&self.album_page(album_id, album.tracks.len()).await?)?.tracks;
            if more.is_empty() {
                return Err(ServiceError::Parse(format!(
                    "album/get: the album lists {total} tracks but Qobuz returned only {}",
                    album.tracks.len()
                )));
            }
            album.tracks.extend(more);
        }
        Ok(album)
    }

    async fn album_page(&self, album_id: &str, offset: usize) -> Result<Vec<u8>, ServiceError> {
        let (limit, offset) = (ALBUM_PAGE.to_string(), offset.to_string());
        let params = [
            ("album_id", album_id),
            ("limit", &limit),
            ("offset", &offset),
        ];
        self.call("album/get", &params).await
    }

    async fn call(&self, endpoint: &str, params: &[(&str, &str)]) -> Result<Vec<u8>, ServiceError> {
        let request = api::get(endpoint, params, &self.app_id, Some(&self.token));
        let response = self.http.send(request).await?;
        api::check(endpoint, &response).map(<[u8]>::to_vec)
    }
}

#[async_trait]
impl ServiceSession for QobuzSession {
    async fn resolve(&self, media: &MediaRef) -> Result<Resolved, ServiceError> {
        match media.kind {
            MediaKind::Track => {
                let body = self.call("track/get", &[("track_id", &media.id)]).await?;
                parse::track(&body).map(Resolved::Track)
            }
            MediaKind::Album => self.album(&media.id).await.map(Resolved::Album),
            MediaKind::Playlist | MediaKind::Artist => Err(ServiceError::Unsupported(format!(
                "{:?} links (Phase 1 downloads tracks and albums)",
                media.kind
            ))),
        }
    }

    /// No download routes yet: legacy and qbz-1 arrive with AUD-11.
    fn routes(&self) -> Vec<RouteId> {
        Vec::new()
    }

    async fn plan(
        &self,
        _track_id: &str,
        _max_quality: Quality,
        route: RouteId,
    ) -> Result<DownloadPlan, ServiceError> {
        Err(ServiceError::Unsupported(format!(
            "download route {route} (not built yet, AUD-11)"
        )))
    }
}
