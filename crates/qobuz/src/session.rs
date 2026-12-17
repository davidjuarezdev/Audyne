//! The signed-in half of the plugin.

use crate::api;
use crate::parse::{self, Account};
use audyne_plugin_api::{
    DownloadPlan, HttpClient, MediaKind, MediaRef, Quality, Resolved, RouteId, Secret,
    ServiceError, ServiceSession, async_trait,
};
use std::sync::Arc;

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
            MediaKind::Album => {
                let body = self.call("album/get", &[("album_id", &media.id)]).await?;
                parse::album(&body).map(Resolved::Album)
            }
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
