//! The two traits a service plugin implements.
//!
//! [`ServicePlugin`] is the signed-out half: what the service is, which URLs belong to it, and
//! how to sign in. [`ServiceSession`] is the signed-in half, returned by
//! [`ServicePlugin::connect`]: metadata, search and download plans. Splitting them means code
//! that needs a session cannot run before sign-in; the compiler checks it.

use crate::error::ServiceError;
use crate::http::HttpClient;
use crate::media::{MediaKind, MediaRef, Quality, Resolved, SearchHit};
use crate::plan::{DownloadPlan, RouteId};
use crate::secret::Secret;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;

/// What a plugin is and what it can do. Interfaces read this to show or hide features.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ServiceInfo {
    /// Short stable id used in config, the database and [`MediaRef::service`]: `"qobuz"`.
    pub id: &'static str,
    /// Display name: `"Qobuz"`.
    pub name: &'static str,
    pub login_methods: Vec<LoginMethod>,
    pub capabilities: Capabilities,
}

/// Optional features. A flag is added here together with the method it unlocks, so every
/// flag has something behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Capabilities {
    /// [`ServiceSession::search`] is implemented.
    pub search: bool,
    /// Highest tier this service can ever serve. The account may get less.
    pub max_quality: Quality,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoginMethod {
    /// The host opens [`ServicePlugin::browser_login_url`], listens on localhost for the
    /// redirect, and passes it back as [`LoginInput::BrowserRedirect`].
    Browser,
    /// Email or username plus password.
    Password,
    /// A token the user copied from another device or from the service's web player.
    Token,
}

/// What the user supplied to sign in.
///
/// `Debug` hides every secret: the password, the token, and the values of the browser
/// redirect's query parameters (one of them is a one-time sign-in code).
#[derive(Clone)]
pub enum LoginInput {
    /// The query parameters of the redirect the browser sent to the host's localhost listener.
    /// The plugin knows which parameter holds its code.
    BrowserRedirect {
        redirect_uri: String,
        query: Vec<(String, String)>,
    },
    Password {
        username: String,
        password: Secret,
    },
    Token(Secret),
}

impl fmt::Debug for LoginInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BrowserRedirect {
                redirect_uri,
                query,
            } => {
                let names: Vec<&str> = query.iter().map(|(n, _)| n.as_str()).collect();
                f.debug_struct("BrowserRedirect")
                    // Without its query, in case a host passed the full callback URL.
                    .field(
                        "redirect_uri",
                        &redirect_uri.split('?').next().unwrap_or_default(),
                    )
                    .field("query_names", &names)
                    .finish()
            }
            Self::Password { username, password } => f
                .debug_struct("Password")
                .field("username", username)
                .field("password", password)
                .finish(),
            Self::Token(token) => f.debug_tuple("Token").field(token).finish(),
        }
    }
}

/// The result of signing in. The host stores it in the OS keychain (never the config file)
/// and passes it to [`ServicePlugin::connect`] on later runs, so the user signs in once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credentials {
    pub token: Secret,
    pub user_id: Option<String>,
    /// Unix seconds, when the service says the token expires.
    pub expires_at_unix: Option<u64>,
}

/// A service plugin, signed out. One value per service, created when the app starts.
#[async_trait]
pub trait ServicePlugin: Send + Sync {
    fn info(&self) -> ServiceInfo;

    /// Recognise a URL the user pasted. Pure: no network. `None` if it is not this service's.
    fn parse_url(&self, url: &str) -> Option<MediaRef>;

    /// The page to open in a browser for [`LoginMethod::Browser`]. Async because a service
    /// may need a request first (Qobuz reads its app id from the web player).
    async fn browser_login_url(
        &self,
        http: Arc<dyn HttpClient>,
        redirect_uri: &str,
    ) -> Result<String, ServiceError> {
        let _ = (http, redirect_uri);
        Err(ServiceError::Unsupported("browser login".into()))
    }

    /// Exchange what the user supplied for stored credentials.
    async fn login(
        &self,
        http: Arc<dyn HttpClient>,
        input: LoginInput,
    ) -> Result<Credentials, ServiceError>;

    /// Open a signed-in session. Fails with [`ServiceError::Auth`] if the credentials no
    /// longer work, which tells the host to ask the user to sign in again.
    async fn connect(
        &self,
        http: Arc<dyn HttpClient>,
        credentials: Credentials,
    ) -> Result<Box<dyn ServiceSession>, ServiceError>;
}

/// A signed-in session with one service.
///
/// Methods take `&self` so the host can call them from several downloads at once. A plugin
/// that keeps changing state (Qobuz's streaming session, which expires) guards it with a lock
/// and refreshes it itself; the host never sees it.
#[async_trait]
pub trait ServiceSession: Send + Sync {
    /// Look up a track, album, playlist or artist.
    async fn resolve(&self, media: &MediaRef) -> Result<Resolved, ServiceError>;

    /// Search the catalogue. Only called when [`Capabilities::search`] is true.
    async fn search(
        &self,
        query: &str,
        kind: MediaKind,
        limit: u32,
    ) -> Result<Vec<SearchHit>, ServiceError> {
        let _ = (query, kind, limit);
        Err(ServiceError::Unsupported("search".into()))
    }

    /// Download routes in the order to try them, best first. For Qobuz:
    /// `[legacy, qbz-1]`. A plugin may reorder or drop a route at run time, for example
    /// after the service answers HTTP 410 for it.
    fn routes(&self) -> Vec<RouteId>;

    /// Describe how to download one track through one route, at the best tier up to
    /// `max_quality`.
    ///
    /// Return [`ServiceError::RouteFailed`] when this route cannot serve the track, so the
    /// host moves on to the next route. Return [`ServiceError::Unavailable`] when no route
    /// could (the account or region cannot play it), so the host stops trying.
    async fn plan(
        &self,
        track_id: &str,
        max_quality: Quality,
        route: RouteId,
    ) -> Result<DownloadPlan, ServiceError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_input_debug_hides_the_browser_code() {
        let input = LoginInput::BrowserRedirect {
            redirect_uri: "http://localhost:1234".into(),
            query: vec![("code_autorisation".into(), "one-time-code-123".into())],
        };
        let shown = format!("{input:?}");
        assert!(shown.contains("code_autorisation"));
        assert!(!shown.contains("one-time-code-123"));
    }

    #[test]
    fn login_input_debug_hides_a_code_in_the_redirect_uri() {
        let input = LoginInput::BrowserRedirect {
            redirect_uri: "http://localhost:1234/?code_autorisation=one-time-code-123".into(),
            query: Vec::new(),
        };
        let shown = format!("{input:?}");
        assert!(shown.contains("http://localhost:1234/"));
        assert!(!shown.contains("one-time-code-123"));
    }

    #[test]
    fn login_input_debug_hides_password_and_token() {
        let password = LoginInput::Password {
            username: "me@example.com".into(),
            password: Secret::new("hunter2"),
        };
        let token = LoginInput::Token(Secret::new("tok-456"));
        assert!(!format!("{password:?}").contains("hunter2"));
        assert!(!format!("{token:?}").contains("tok-456"));
    }
}
