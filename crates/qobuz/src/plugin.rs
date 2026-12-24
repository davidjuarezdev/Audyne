//! The signed-out half of the plugin: what Qobuz is, its links, and signing in (AUD-31).
//!
//! Sign-in methods, as the Phase 0 probe proved them:
//!
//! - **Browser (preferred, R-30).** The host opens [`QobuzPlugin::browser_login_url`]; the
//!   user signs in on qobuz.com, which redirects to the host's localhost listener with a
//!   one-time `code_autorisation`. [`login`](ServicePlugin::login) trades it for a token at
//!   `oauth/callback`. Audyne never sees the password.
//! - **Email and password (fallback).** `user/login` with the password's MD5, which is what
//!   Qobuz's own clients send.
//!
//! [`connect`](ServicePlugin::connect) checks the stored token with `user/login` and reads
//! the account's plan on the way.

use crate::api;
use crate::parse;
use crate::session::QobuzSession;
use crate::urls;
use crate::web_player;
use audyne_plugin_api::{
    Capabilities, Credentials, HttpClient, LoginInput, LoginMethod, MediaRef, Quality, Secret,
    ServiceError, ServiceInfo, ServicePlugin, ServiceSession, async_trait,
};
use std::sync::{Arc, Mutex};

/// The web player's constant for the OAuth code exchange. Public: it ships in the web
/// player's JavaScript (the probe and qobine use the same value).
const OAUTH_PRIVATE_KEY: &str = "6lz8C03UDIC7";

/// The query parameter that carries the one-time code in the browser redirect.
const OAUTH_CODE_PARAM: &str = "code_autorisation";

const SIGN_IN_PAGE: &str = "https://www.qobuz.com/signin/oauth";

/// The Qobuz plugin. Create one when the app starts.
#[derive(Default)]
pub struct QobuzPlugin {
    /// Read from the web player the first time it is needed, then reused.
    app_id: Mutex<Option<String>>,
}

impl QobuzPlugin {
    pub fn new() -> Self {
        Self::default()
    }

    /// Uses this app id instead of reading one from the web player (a config override, and
    /// a way out if the web player changes its layout).
    pub fn with_app_id(app_id: impl Into<String>) -> Self {
        Self {
            app_id: Mutex::new(Some(app_id.into())),
        }
    }

    /// [`connect`](ServicePlugin::connect), returning the Qobuz session itself so callers
    /// can read Qobuz-only details such as [`QobuzSession::account`].
    pub async fn connect_session(
        &self,
        http: Arc<dyn HttpClient>,
        credentials: Credentials,
    ) -> Result<Box<QobuzSession>, ServiceError> {
        let user_id = credentials.user_id.clone().ok_or_else(|| {
            ServiceError::Auth("stored credentials have no user id; sign in again".into())
        })?;
        let app_id = self.app_id(http.as_ref()).await?;
        let params = [
            ("user_id", user_id.as_str()),
            ("user_auth_token", credentials.token.expose()),
        ];
        // The token goes in the query and, as the probe sent it, in its header too: a browser
        // token can be a JWT, which Qobuz reads from `Authorization: Bearer`.
        let request = api::get("user/login", &params, &app_id, Some(&credentials.token));
        let response = http.send(request).await?;
        let checked = parse::sign_in("user/login", api::check("user/login", &response)?)?;
        Ok(Box::new(QobuzSession {
            http,
            app_id,
            // Qobuz may hand back a fresh token; use it for this session.
            token: checked.token,
            user_id,
            account: checked.account,
        }))
    }

    async fn app_id(&self, http: &dyn HttpClient) -> Result<String, ServiceError> {
        if let Some(id) = self.app_id.lock().expect("app id lock").clone() {
            return Ok(id);
        }
        let id = web_player::fetch_app_id(http).await?;
        *self.app_id.lock().expect("app id lock") = Some(id.clone());
        Ok(id)
    }
}

/// A sign-in input that passed the checks that need no network.
enum SignInStep<'a> {
    Callback {
        code: &'a str,
    },
    Password {
        username: &'a str,
        password: &'a Secret,
    },
}

#[async_trait]
impl ServicePlugin for QobuzPlugin {
    fn info(&self) -> ServiceInfo {
        ServiceInfo {
            id: "qobuz",
            name: "Qobuz",
            login_methods: vec![LoginMethod::Browser, LoginMethod::Password],
            capabilities: Capabilities {
                search: false,
                max_quality: Quality::HiRes192,
            },
        }
    }

    fn parse_url(&self, url: &str) -> Option<MediaRef> {
        urls::parse_url(url)
    }

    async fn browser_login_url(
        &self,
        http: Arc<dyn HttpClient>,
        redirect_uri: &str,
    ) -> Result<String, ServiceError> {
        let app_id = self.app_id(http.as_ref()).await?;
        Ok(api::with_query(
            SIGN_IN_PAGE,
            &[("ext_app_id", &app_id), ("redirect_url", redirect_uri)],
        ))
    }

    async fn login(
        &self,
        http: Arc<dyn HttpClient>,
        input: LoginInput,
    ) -> Result<Credentials, ServiceError> {
        // Turn away what cannot sign in before any network call: reading the app id may
        // need one, and its failure would hide the real reason.
        let step = match &input {
            LoginInput::BrowserRedirect { query, .. } => {
                let code = query
                    .iter()
                    .find(|(name, _)| name == OAUTH_CODE_PARAM)
                    .map(|(_, value)| value.as_str())
                    .filter(|code| !code.is_empty())
                    .ok_or_else(|| {
                        ServiceError::Auth(
                            "the browser sign-in came back without a code; try again".into(),
                        )
                    })?;
                SignInStep::Callback { code }
            }
            LoginInput::Password { username, password } => {
                SignInStep::Password { username, password }
            }
            LoginInput::Token(_) => {
                return Err(ServiceError::Unsupported(
                    "token sign-in (use the browser or email and password)".into(),
                ));
            }
        };
        let app_id = self.app_id(http.as_ref()).await?;
        let (endpoint, request) = match step {
            SignInStep::Callback { code } => {
                let params = [("code", code), ("private_key", OAUTH_PRIVATE_KEY)];
                (
                    "oauth/callback",
                    api::get("oauth/callback", &params, &app_id, None),
                )
            }
            SignInStep::Password { username, password } => {
                let hash = format!("{:x}", md5::compute(password.expose().as_bytes()));
                let params = [
                    ("email", username),
                    ("password", hash.as_str()),
                    ("app_id", app_id.as_str()),
                ];
                ("user/login", api::get("user/login", &params, &app_id, None))
            }
        };
        let response = http.send(request).await?;
        let signed_in = parse::sign_in(endpoint, api::check(endpoint, &response)?)?;
        Ok(Credentials {
            token: signed_in.token,
            user_id: signed_in.user_id,
            expires_at_unix: None,
        })
    }

    async fn connect(
        &self,
        http: Arc<dyn HttpClient>,
        credentials: Credentials,
    ) -> Result<Box<dyn ServiceSession>, ServiceError> {
        let session: Box<dyn ServiceSession> = self.connect_session(http, credentials).await?;
        Ok(session)
    }
}
