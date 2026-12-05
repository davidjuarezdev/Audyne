//! Thin Qobuz API wrapper: adds the auth headers and records every response.

use crate::record::Recorder;
use anyhow::{Context, Result, bail};
use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

pub const API_URL: &str = "https://www.qobuz.com/api.json/0.2/";
/// Public constant used by the web player's OAuth code exchange (same value qobine uses).
const OAUTH_PRIVATE_KEY: &str = "6lz8C03UDIC7";

pub struct Api {
    pub http: Client,
    pub app_id: String,
    pub token: Option<String>,
    pub rec: Recorder,
}

pub struct Reply {
    pub status: u16,
    pub body: String,
}

impl Reply {
    pub fn json(&self) -> Option<Value> {
        serde_json::from_str(&self.body).ok()
    }
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

impl Api {
    fn headers(&self, session_id: Option<&str>) -> Result<HeaderMap> {
        let mut h = HeaderMap::new();
        h.insert("X-App-Id", HeaderValue::from_str(&self.app_id)?);
        if let Some(t) = &self.token {
            // Tokens delegated over OAuth/LAN can be JWTs, which Qobuz takes as bearer tokens.
            if t.matches('.').count() == 2 {
                h.insert(
                    "Authorization",
                    HeaderValue::from_str(&format!("Bearer {t}"))?,
                );
            } else {
                h.insert("X-User-Auth-Token", HeaderValue::from_str(t)?);
            }
        }
        if let Some(s) = session_id {
            h.insert("X-Session-Id", HeaderValue::from_str(s)?);
        }
        Ok(h)
    }

    pub fn get(
        &mut self,
        name: &str,
        endpoint: &str,
        params: &[(&str, &str)],
        session_id: Option<&str>,
    ) -> Result<Reply> {
        let resp = self
            .http
            .get(format!("{API_URL}{endpoint}"))
            .headers(self.headers(session_id)?)
            .query(params)
            .send()
            // The URL can hold the email and password hash (password login): strip it.
            .map_err(|e| e.without_url())
            .with_context(|| format!("network error calling {endpoint}"))?;
        self.finish(name, endpoint, resp)
    }

    pub fn post_form(
        &mut self,
        name: &str,
        endpoint: &str,
        form: &[(&str, &str)],
    ) -> Result<Reply> {
        let resp = self
            .http
            .post(format!("{API_URL}{endpoint}"))
            .headers(self.headers(None)?)
            .form(form)
            .send()
            // The URL can hold the email and password hash (password login): strip it.
            .map_err(|e| e.without_url())
            .with_context(|| format!("network error calling {endpoint}"))?;
        self.finish(name, endpoint, resp)
    }

    fn finish(
        &mut self,
        name: &str,
        endpoint: &str,
        resp: reqwest::blocking::Response,
    ) -> Result<Reply> {
        let status = resp.status().as_u16();
        let body = resp
            .text()
            .map_err(|e| e.without_url())
            .with_context(|| format!("network error reading the {endpoint} response"))?;
        self.rec.save(name, endpoint, status, &body)?;
        Ok(Reply { status, body })
    }
}

pub fn now_ts() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        .to_string()
}

pub fn md5_hex(s: &str) -> String {
    format!("{:x}", md5::compute(s.as_bytes()))
}

// ---------- login ----------

pub struct Login {
    pub token: String,
    pub user_id: Option<String>,
}

/// Classic email + password login (the route streamrip uses). May be blocked by Qobuz.
pub fn login_password(api: &mut Api, email: &str, password: &str) -> Result<Login> {
    let pw = md5_hex(password);
    let r = api.get(
        "login-password",
        "user/login",
        &[
            ("email", email),
            ("password", &pw),
            ("app_id", &api.app_id.clone()),
        ],
        None,
    )?;
    if !r.ok() {
        bail!(
            "user/login failed with HTTP {}: {}",
            r.status,
            short(&r.body)
        );
    }
    let v = r.json().context("user/login: response is not JSON")?;
    Ok(Login {
        token: v["user_auth_token"]
            .as_str()
            .context("user/login: no user_auth_token")?
            .to_string(),
        user_id: v["user"]["id"].as_i64().map(|i| i.to_string()),
    })
}

/// Browser OAuth: open qobuz.com sign-in, catch the redirect on a local port.
pub fn login_oauth(api: &mut Api) -> Result<Login> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let url = format!(
        "https://www.qobuz.com/signin/oauth?ext_app_id={}&redirect_url=http%3A%2F%2Flocalhost%3A{port}",
        api.app_id
    );
    println!("Opening your browser to sign in to Qobuz.");
    println!("If it doesn't open, paste this URL into a browser on this machine:\n\n  {url}\n");
    let _ = open::that(&url);

    let deadline = Instant::now() + Duration::from_secs(300);
    let code = wait_for_code(&listener, deadline, PER_CONNECTION)?;

    let r = api.get(
        "oauth-callback",
        "oauth/callback",
        &[("code", &code), ("private_key", OAUTH_PRIVATE_KEY)],
        None,
    )?;
    if !r.ok() {
        bail!(
            "oauth/callback failed with HTTP {}: {}",
            r.status,
            short(&r.body)
        );
    }
    let v = r.json().context("oauth/callback: response is not JSON")?;
    let token = v["token"]
        .as_str()
        .or_else(|| v["user_auth_token"].as_str())
        .context("oauth/callback: no token in response")?
        .to_string();
    let user_id = v["user_id"]
        .as_i64()
        .map(|i| i.to_string())
        .or_else(|| v["user_id"].as_str().map(str::to_string));
    Ok(Login { token, user_id })
}

/// How long one connection to the redirect listener may take to send its request line.
/// A silent or slow connection is dropped after this, so a real callback behind it
/// still gets accepted before the overall deadline.
const PER_CONNECTION: Duration = Duration::from_secs(10);

/// Accept connections until one carries `code_autorisation=...`, or `deadline` passes.
fn wait_for_code(listener: &TcpListener, deadline: Instant, per_conn: Duration) -> Result<String> {
    listener.set_nonblocking(true)?;
    loop {
        if Instant::now() > deadline {
            bail!("timed out after 5 minutes waiting for the Qobuz sign-in redirect");
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream.set_nonblocking(false)?;
                // Each connection gets at most `per_conn`, and never past the overall
                // deadline, so neither a silent nor a dripping client can hold the loop.
                let conn_deadline = deadline.min(Instant::now() + per_conn);
                let Some(line) = read_request_line(&stream, conn_deadline) else {
                    continue;
                };
                let code = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|path| path.split_once("code_autorisation="))
                    .map(|(_, rest)| rest.split(['&', ' ', '#']).next().unwrap_or("").to_string());
                let msg = if code.is_some() {
                    "Signed in. You can close this tab and go back to the terminal."
                } else {
                    "No authorization code in this request. Waiting..."
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<html><body><h3>{msg}</h3></body></html>"
                );
                if let Some(c) = code.filter(|c| !c.is_empty()) {
                    return Ok(c);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// Read one HTTP request line (up to 8 KiB), giving up at `deadline`.
fn read_request_line(mut stream: &std::net::TcpStream, deadline: Instant) -> Option<String> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while buf.len() < 8192 {
        let left = deadline.checked_duration_since(Instant::now())?;
        stream
            .set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .ok()?;
        match stream.read(&mut byte) {
            Ok(1) if byte[0] == b'\n' => return String::from_utf8(buf).ok(),
            Ok(1) => buf.push(byte[0]),
            _ => return None,
        }
    }
    None
}

/// Fetch the account's plan so the report can explain quality restrictions. Non-fatal.
pub fn account_summary(api: &mut Api, user_id: Option<&str>) -> Option<String> {
    let token = api.token.clone()?;
    let uid = user_id?.to_string();
    let r = api
        .get(
            "account",
            "user/login",
            &[("user_id", &uid), ("user_auth_token", &token)],
            None,
        )
        .ok()?;
    let v = r.json()?;
    let p = &v["user"]["credential"]["parameters"];
    Some(format!(
        "plan={} lossless_streaming={} hires_streaming={}",
        p["short_label"].as_str().unwrap_or("?"),
        p["lossless_streaming"],
        p["hires_streaming"],
    ))
}

pub fn short(s: &str) -> String {
    let s = s.trim();
    if s.len() > 200 {
        let mut end = 200;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…", &s[..end])
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;

    #[test]
    fn dripping_client_cannot_outlast_the_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let mut s = TcpStream::connect(addr).unwrap();
            // One byte every 50 ms, never a newline, for up to 2 s.
            for _ in 0..40 {
                if s.write_all(b"x").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let (stream, _) = listener.accept().unwrap();
        let start = Instant::now();
        let line = read_request_line(&stream, start + Duration::from_millis(300));
        assert!(line.is_none());
        assert!(start.elapsed() < Duration::from_millis(1000));
        drop(stream);
        client.join().unwrap();
    }

    #[test]
    fn reads_a_complete_request_line() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let mut s = TcpStream::connect(addr).unwrap();
            s.write_all(b"GET /?code_autorisation=abc HTTP/1.1\r\n")
                .unwrap();
        });
        let (stream, _) = listener.accept().unwrap();
        let line = read_request_line(&stream, Instant::now() + Duration::from_secs(2)).unwrap();
        assert!(line.starts_with("GET /?code_autorisation=abc"));
        client.join().unwrap();
    }

    #[test]
    fn silent_connection_does_not_block_a_real_callback() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            // Connects and never sends anything.
            let silent = TcpStream::connect(addr).unwrap();
            std::thread::sleep(Duration::from_millis(50));
            let mut real = TcpStream::connect(addr).unwrap();
            real.write_all(b"GET /?code_autorisation=xyz&x=1 HTTP/1.1\r\n")
                .unwrap();
            let mut sink = Vec::new();
            let _ = real.read_to_end(&mut sink);
            drop(silent);
        });
        let start = Instant::now();
        let code = wait_for_code(
            &listener,
            start + Duration::from_secs(10),
            Duration::from_millis(300),
        )
        .unwrap();
        assert_eq!(code, "xyz");
        assert!(start.elapsed() < Duration::from_secs(3));
        client.join().unwrap();
    }
}
