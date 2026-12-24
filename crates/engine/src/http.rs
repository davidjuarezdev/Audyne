//! The real HTTP client, built on reqwest.
//!
//! One [`ReqwestClient`] is made per service. It is both the contract's [`HttpClient`] (whole
//! responses, for the plugin's JSON API calls) and the engine's [`MediaFetcher`] (bodies in
//! pieces, for media). Both go through one semaphore, so the service never has more than a
//! few requests in flight from us (R-22).

use crate::fetch::{MediaBody, MediaFetcher};
use audyne_plugin_api::{
    Body, HttpClient, HttpError, HttpRequest, HttpResponse, Method, async_trait,
};
use reqwest::Url;
use reqwest::header::{CONTENT_TYPE, HeaderMap, LOCATION};
use std::error::Error as _;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Settings for one service's [`ReqwestClient`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientConfig {
    /// Requests in flight at once, API calls and media together. A media request holds its
    /// place until its body has been read or dropped.
    pub max_in_flight: usize,
    /// How long to wait for a connection.
    pub connect_timeout: Duration,
    /// How long to wait for the next byte, at any point of a response.
    pub read_timeout: Duration,
    /// The largest whole response [`HttpClient::send`] will hold in memory. API answers are
    /// small JSON; a bigger body is refused as it arrives, with or without a
    /// `Content-Length`. Media bodies are read in pieces and have no such limit here.
    pub max_response_bytes: usize,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            max_in_flight: 2,
            connect_timeout: Duration::from_secs(15),
            read_timeout: Duration::from_secs(60),
            max_response_bytes: 16 * 1024 * 1024,
        }
    }
}

/// The host's HTTP client for one service.
///
/// Redirects are followed here, not by reqwest (up to 10), so that a redirect to another
/// host never carries the plugin's headers: tokens such as `X-User-Auth-Token` are not ones
/// reqwest knows to strip. HTTPS never redirects to plain HTTP, and a request body is never
/// sent again to another host. There are no retries yet: retry with back-off and
/// honouring `Retry-After` is AUD-19, which wraps this client. The user agent is a plain
/// `Audyne/<version>`, with nothing that identifies the user.
#[derive(Debug, Clone)]
pub struct ReqwestClient {
    client: reqwest::Client,
    permits: Arc<Semaphore>,
    max_response_bytes: usize,
}

impl ReqwestClient {
    pub fn new(config: ClientConfig) -> Result<Self, HttpError> {
        let client = reqwest::Client::builder()
            .user_agent(concat!("Audyne/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(config.connect_timeout)
            .read_timeout(config.read_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .build()
            .map_err(transport_error)?;
        Ok(Self {
            client,
            permits: Arc::new(Semaphore::new(config.max_in_flight.max(1))),
            max_response_bytes: config.max_response_bytes,
        })
    }

    /// Wait for a free place, then send the request and wait for the status and headers,
    /// following redirects.
    async fn start(
        &self,
        mut request: HttpRequest,
    ) -> Result<(reqwest::Response, OwnedSemaphorePermit), HttpError> {
        let permit = self
            .permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| HttpError::Cancelled)?;

        for _ in 0..=MAX_REDIRECTS {
            let response = self.send_once(&request).await?;
            let Some(target) = redirect_target(&response) else {
                return Ok((response, permit));
            };
            request = follow(request, response.status().as_u16(), target)?;
        }
        Err(HttpError::Network(format!(
            "more than {MAX_REDIRECTS} redirects"
        )))
    }

    /// One request, no redirects followed.
    async fn send_once(&self, request: &HttpRequest) -> Result<reqwest::Response, HttpError> {
        let request = request.clone();
        let mut builder = match request.method {
            Method::Get => self.client.get(&request.url),
            Method::Post => self.client.post(&request.url),
        };
        for (name, value) in &request.headers {
            builder = builder.header(name, value);
        }
        builder = match request.body {
            Some(Body::Form(fields)) => builder.form(&fields),
            Some(Body::Json(json)) => builder.header(CONTENT_TYPE, "application/json").body(json),
            None => builder,
        };

        builder.send().await.map_err(transport_error)
    }
}

/// As many redirects as reqwest's default policy follows.
const MAX_REDIRECTS: usize = 10;

/// Where a redirect response points, resolved against the URL that answered. `None` when
/// the response is not a redirect (or names no usable target), so it is returned as is.
fn redirect_target(response: &reqwest::Response) -> Option<Url> {
    if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = response.headers().get(LOCATION)?.to_str().ok()?;
    response.url().join(location).ok()
}

/// The request to send after a redirect to `target`. Error messages never name either URL:
/// their query strings can carry signatures (R-32).
fn follow(mut request: HttpRequest, status: u16, target: Url) -> Result<HttpRequest, HttpError> {
    let from = Url::parse(&request.url)
        .map_err(|_| HttpError::Network("redirected from an unparsable URL".into()))?;
    if !matches!(target.scheme(), "http" | "https") {
        return Err(HttpError::Network(format!(
            "refused a redirect to a {} URL",
            target.scheme()
        )));
    }
    if from.scheme() == "https" && target.scheme() != "https" {
        return Err(HttpError::Network(
            "refused a redirect from HTTPS to plain HTTP".into(),
        ));
    }
    // 303 always, and 301 or 302 after a POST, become a GET without the body (what browsers
    // and reqwest do); 307 and 308 keep both.
    if status == 303 || (matches!(status, 301 | 302) && request.method == Method::Post) {
        request.method = Method::Get;
        request.body = None;
    }
    if target.origin() != from.origin() {
        if request.body.is_some() {
            return Err(HttpError::Network(
                "refused to send a request body again to another host".into(),
            ));
        }
        // App ids, tokens and session ids are for the host that was asked, not this one.
        request.headers.clear();
    }
    request.url = target.into();
    Ok(request)
}

#[async_trait]
impl HttpClient for ReqwestClient {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        let (mut response, _permit) = self.start(request).await?;
        let status = response.status().as_u16();
        let headers = header_list(response.headers());
        let limit = self.max_response_bytes;
        let too_big = || HttpError::Network(format!("response body is over {limit} bytes"));
        if response
            .content_length()
            .is_some_and(|length| length > limit as u64)
        {
            return Err(too_big());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
            if body.len() + chunk.len() > limit {
                return Err(too_big());
            }
            body.extend_from_slice(&chunk);
        }
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

#[async_trait]
impl MediaFetcher for ReqwestClient {
    async fn open(&self, request: HttpRequest) -> Result<Box<dyn MediaBody>, HttpError> {
        let (response, permit) = self.start(request).await?;
        Ok(Box::new(ReqwestBody {
            response,
            _permit: permit,
        }))
    }
}

/// A media response being read. Keeps its place in the semaphore until dropped.
struct ReqwestBody {
    response: reqwest::Response,
    _permit: OwnedSemaphorePermit,
}

#[async_trait]
impl MediaBody for ReqwestBody {
    fn status(&self) -> u16 {
        self.response.status().as_u16()
    }

    fn header(&self, name: &str) -> Option<String> {
        let value = self.response.headers().get(name)?;
        Some(String::from_utf8_lossy(value.as_bytes()).into_owned())
    }

    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, HttpError> {
        let chunk = self.response.chunk().await.map_err(transport_error)?;
        Ok(chunk.map(|b| b.to_vec()))
    }
}

fn header_list(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            (name.as_str().to_string(), value)
        })
        .collect()
}

/// A reqwest failure as the contract's error, without the URL: its query string can carry
/// tokens and request signatures (R-32).
fn transport_error(error: reqwest::Error) -> HttpError {
    if error.is_timeout() {
        return HttpError::Timeout;
    }
    let error = error.without_url();
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        message.push_str(": ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    HttpError::Network(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn https_never_redirects_to_plain_http() {
        let request = HttpRequest::get("https://api.example/a").header("X-Token", "made-up");
        let error = follow(request, 302, url("http://api.example/b")).unwrap_err();
        assert!(matches!(error, HttpError::Network(m) if m.contains("plain HTTP")));
    }

    #[test]
    fn plain_http_may_move_to_https() {
        let request = HttpRequest::get("http://api.example/a");
        let next = follow(request, 301, url("https://api.example/a")).unwrap();
        assert_eq!(next.url, "https://api.example/a");
    }

    #[test]
    fn a_307_to_the_same_host_keeps_the_method_and_body() {
        let request = HttpRequest::post(
            "https://api.example/a",
            Body::Form(vec![("k".into(), "v".into())]),
        );
        let next = follow(request, 307, url("https://api.example/b")).unwrap();
        assert_eq!(next.method, Method::Post);
        assert!(next.body.is_some());
    }

    #[test]
    fn only_web_urls_are_followed() {
        let request = HttpRequest::get("https://api.example/a");
        assert!(follow(request, 302, url("file:///etc/passwd")).is_err());
    }
}
