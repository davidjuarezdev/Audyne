//! A fake of the host's HTTP client: replays canned responses and records every request.

use audyne_plugin_api::{HttpClient, HttpError, HttpRequest, HttpResponse, async_trait};
use std::sync::Mutex;

type Matcher = Box<dyn Fn(&HttpRequest) -> bool + Send + Sync>;

/// Answers by URL path (the query string is ignored when matching, but recorded). The first
/// answer added for a path whose condition holds wins.
#[derive(Default)]
pub struct FakeHttp {
    responses: Vec<(String, Option<Matcher>, HttpResponse)>,
    pub seen: Mutex<Vec<HttpRequest>>,
}

impl FakeHttp {
    pub fn new() -> Self {
        Self::default()
    }

    /// Answer requests whose URL (without query) equals `path_url` with this status and body.
    pub fn on(self, path_url: &str, status: u16, body: impl Into<Vec<u8>>) -> Self {
        self.answer(path_url, None, status, body.into())
    }

    /// Like [`on`](Self::on), but only for requests where `when` holds. Add these before a
    /// plain `on` for the same path, which then answers everything else.
    pub fn on_if(
        self,
        path_url: &str,
        when: impl Fn(&HttpRequest) -> bool + Send + Sync + 'static,
        status: u16,
        body: impl Into<Vec<u8>>,
    ) -> Self {
        self.answer(path_url, Some(Box::new(when)), status, body.into())
    }

    fn answer(mut self, path_url: &str, when: Option<Matcher>, status: u16, body: Vec<u8>) -> Self {
        self.responses.push((
            path_url.to_string(),
            when,
            HttpResponse {
                status,
                headers: Vec::new(),
                body,
            },
        ));
        self
    }

    /// How many requests went to `path_url`.
    pub fn count(&self, path_url: &str) -> usize {
        self.requests()
            .iter()
            .filter(|r| r.url.split('?').next() == Some(path_url))
            .count()
    }

    /// Every request sent so far.
    pub fn requests(&self) -> Vec<HttpRequest> {
        self.seen.lock().unwrap().clone()
    }

    /// The query parameters of the last request to `path_url`, decoded.
    pub fn last_query(&self, path_url: &str) -> Vec<(String, String)> {
        let request = self
            .requests()
            .into_iter()
            .rev()
            .find(|r| r.url.split('?').next() == Some(path_url))
            .unwrap_or_else(|| panic!("no request to {path_url}"));
        query_of(&request.url)
    }
}

/// Splits and percent-decodes a URL's query string.
pub fn query_of(url: &str) -> Vec<(String, String)> {
    let Some((_, query)) = url.split_once('?') else {
        return Vec::new();
    };
    query
        .split('&')
        .map(|pair| {
            let (n, v) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(n), decode(v))
        })
        .collect()
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
            out.push(u8::from_str_radix(hex, 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

#[async_trait]
impl HttpClient for FakeHttp {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        self.seen.lock().unwrap().push(request.clone());
        let path = request.url.split('?').next().unwrap_or_default();
        self.responses
            .iter()
            .find(|(url, when, _)| url == path && when.as_ref().is_none_or(|w| w(&request)))
            .map(|(_, _, response)| response.clone())
            .ok_or_else(|| HttpError::Network(format!("no fake response for {path}")))
    }
}
