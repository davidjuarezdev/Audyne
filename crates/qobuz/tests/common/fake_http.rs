//! A fake of the host's HTTP client: replays canned responses and records every request.

use audyne_plugin_api::{HttpClient, HttpError, HttpRequest, HttpResponse, async_trait};
use std::sync::Mutex;

/// Answers by URL path (the query string is ignored when matching, but recorded).
#[derive(Default)]
pub struct FakeHttp {
    responses: Vec<(String, HttpResponse)>,
    pub seen: Mutex<Vec<HttpRequest>>,
}

impl FakeHttp {
    pub fn new() -> Self {
        Self::default()
    }

    /// Answer requests whose URL (without query) equals `path_url` with this status and body.
    pub fn on(mut self, path_url: &str, status: u16, body: impl Into<Vec<u8>>) -> Self {
        self.responses.push((
            path_url.to_string(),
            HttpResponse {
                status,
                headers: Vec::new(),
                body: body.into(),
            },
        ));
        self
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
            .find(|(url, _)| url == path)
            .map(|(_, response)| response.clone())
            .ok_or_else(|| HttpError::Network(format!("no fake response for {path}")))
    }
}
