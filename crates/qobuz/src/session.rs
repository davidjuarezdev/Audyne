//! The signed-in half of the plugin.

use crate::api;
use crate::parse::{self, Account, StreamSession};
use crate::routes::{LEGACY, QBZ1};
use audyne_plugin_api::{
    DownloadPlan, HttpClient, MediaKind, MediaRef, Quality, Resolved, RouteId, Secret,
    ServiceError, ServiceSession, async_trait,
};
use std::sync::{Arc, Mutex};

/// A signed-in Qobuz session, made by [`QobuzPlugin::connect`](crate::QobuzPlugin).
pub struct QobuzSession {
    pub(crate) http: Arc<dyn HttpClient>,
    pub(crate) app_id: String,
    pub(crate) token: Secret,
    pub(crate) user_id: String,
    pub(crate) account: Account,
    /// The web player's region secrets, once read; the one that last worked comes first.
    pub(crate) secrets: Mutex<Option<Vec<Secret>>>,
    /// The current qbz-1 streaming session, if one is running.
    pub(crate) stream: Mutex<Option<StreamSession>>,
}

impl QobuzSession {
    pub(crate) fn new(
        http: Arc<dyn HttpClient>,
        app_id: String,
        token: Secret,
        user_id: String,
        account: Account,
    ) -> Self {
        Self {
            http,
            app_id,
            token,
            user_id,
            account,
            secrets: Mutex::new(None),
            stream: Mutex::new(None),
        }
    }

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

    /// Legacy first, qbz-1 as the fallback (ADR 0004).
    fn routes(&self) -> Vec<RouteId> {
        vec![LEGACY, QBZ1]
    }

    async fn plan(
        &self,
        track_id: &str,
        max_quality: Quality,
        route: RouteId,
    ) -> Result<DownloadPlan, ServiceError> {
        match route {
            LEGACY => self.plan_legacy(track_id, max_quality).await,
            QBZ1 => self.plan_qbz1(track_id, max_quality).await,
            other => Err(ServiceError::Unsupported(format!("download route {other}"))),
        }
    }
}
