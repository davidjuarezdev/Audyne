//! Signing in from the terminal: in the browser (the default, R-30), or with email and
//! password.
//!
//! The CLI signs in on every run for now. Keeping the token in the OS keychain, so the user
//! signs in once, is AUD-32.

use audyne_plugin_api::{
    Credentials, HttpClient, LoginInput, Secret, ServiceError, ServicePlugin, async_trait,
};
use std::io::{self, BufRead, Write};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::time::{Instant, timeout_at};

/// How the CLI gets credentials for a plugin.
#[async_trait]
pub trait SignIn: Send + Sync {
    async fn sign_in(
        &self,
        plugin: &dyn ServicePlugin,
        http: Arc<dyn HttpClient>,
    ) -> Result<Credentials, ServiceError>;
}

/// Email and password. Whatever is not given is read from `QOBUZ_EMAIL` and
/// `QOBUZ_PASSWORD`, then asked for in the terminal (the password without echo).
pub struct PasswordSignIn {
    email: Option<String>,
    password: Option<Secret>,
}

impl PasswordSignIn {
    pub fn new(email: Option<String>, password: Option<Secret>) -> Self {
        Self { email, password }
    }
}

#[async_trait]
impl SignIn for PasswordSignIn {
    async fn sign_in(
        &self,
        plugin: &dyn ServicePlugin,
        http: Arc<dyn HttpClient>,
    ) -> Result<Credentials, ServiceError> {
        let username = match &self.email {
            Some(email) => email.clone(),
            None => match std::env::var("QOBUZ_EMAIL") {
                Ok(email) => email,
                Err(_) => prompt("Qobuz email: ").map_err(terminal_error)?,
            },
        };
        let password = match &self.password {
            Some(password) => password.clone(),
            None => match std::env::var("QOBUZ_PASSWORD") {
                Ok(password) => Secret::new(password),
                Err(_) => rpassword::prompt_password("Qobuz password: ")
                    .map(Secret::new)
                    .map_err(terminal_error)?,
            },
        };
        plugin
            .login(http, LoginInput::Password { username, password })
            .await
    }
}

fn prompt(question: &str) -> io::Result<String> {
    eprint!("{question}");
    io::stderr().flush()?;
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

fn terminal_error(error: io::Error) -> ServiceError {
    ServiceError::Auth(format!("could not read from the terminal: {error}"))
}

/// The browser sign-in: the user signs in on the service's own page, which sends the browser
/// back to a one-off listener on this machine with a one-time code. Audyne never sees the
/// password.
pub struct BrowserSignIn {
    /// How long to wait for the user to finish signing in.
    pub wait: Duration,
}

impl Default for BrowserSignIn {
    fn default() -> Self {
        Self {
            wait: Duration::from_secs(300),
        }
    }
}

#[async_trait]
impl SignIn for BrowserSignIn {
    async fn sign_in(
        &self,
        plugin: &dyn ServicePlugin,
        http: Arc<dyn HttpClient>,
    ) -> Result<Credentials, ServiceError> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| listener_error(&e))?;
        let port = listener
            .local_addr()
            .map_err(|e| listener_error(&e))?
            .port();
        let redirect_uri = format!("http://localhost:{port}");
        let page = plugin
            .browser_login_url(http.clone(), &redirect_uri)
            .await?;

        eprintln!("Opening your browser to sign in to Qobuz.");
        eprintln!(
            "If it doesn't open, paste this link into a browser on this computer:\n\n  {page}\n"
        );
        // Best effort: the link above works when no browser opens.
        let _ = open::that_detached(&page);

        let query =
            wait_for_redirect(&listener, Instant::now() + self.wait, PER_CONNECTION).await?;
        plugin
            .login(
                http,
                LoginInput::BrowserRedirect {
                    redirect_uri,
                    query,
                },
            )
            .await
    }
}

fn listener_error(error: &io::Error) -> ServiceError {
    ServiceError::Auth(format!(
        "could not listen on this computer for the browser sign-in: {error}"
    ))
}

/// How long one connection may take to send its request line, so a silent connection can't
/// hold the listener while the real redirect waits behind it.
const PER_CONNECTION: Duration = Duration::from_secs(10);

/// Accept connections until one asks for `/` with a query string (the redirect), and return
/// that query, decoded. Anything else, such as the browser asking for a favicon, is answered
/// and the wait goes on.
pub(crate) async fn wait_for_redirect(
    listener: &TcpListener,
    deadline: Instant,
    per_connection: Duration,
) -> Result<Vec<(String, String)>, ServiceError> {
    let timed_out = || {
        ServiceError::Auth(
            "timed out waiting for the browser sign-in; run the command again".into(),
        )
    };
    loop {
        let (stream, _) = timeout_at(deadline, listener.accept())
            .await
            .map_err(|_| timed_out())?
            .map_err(|e| listener_error(&e))?;
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        let mut limited = (&mut stream).take(8192);
        let read = limited.read_line(&mut line);
        let line_deadline = deadline.min(Instant::now() + per_connection);
        if !matches!(timeout_at(line_deadline, read).await, Ok(Ok(n)) if n > 0) {
            if Instant::now() >= deadline {
                return Err(timed_out());
            }
            continue;
        }
        // The redirect URI is the bare `http://localhost:<port>`, so the redirect asks for `/`.
        // Other paths, such as `/favicon.ico?v=1`, are not it, query or not.
        let query = line
            .split_whitespace()
            .nth(1)
            .and_then(|target| target.split_once('?'))
            .filter(|(path, _)| *path == "/")
            .map(|(_, query)| decode_query(query.split('#').next().unwrap_or_default()))
            .filter(|query| !query.is_empty());
        // The code is traded for a sign-in only after this reply, so it can't promise success.
        let message = if query.is_some() {
            "Sign-in received. You can close this tab; the terminal shows whether it worked."
        } else {
            "Waiting for the Qobuz sign-in..."
        };
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n<html><body><h3>{message}</h3></body></html>"
        );
        let _ = stream.get_mut().write_all(reply.as_bytes()).await;
        let _ = stream.get_mut().shutdown().await;
        if let Some(query) = query {
            return Ok(query);
        }
    }
}

/// Splits a query string into decoded name and value pairs (`+` is a space).
fn decode_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(name), decode(value))
        })
        .collect()
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len()
                && bytes[i + 1].is_ascii_hexdigit()
                && bytes[i + 2].is_ascii_hexdigit() =>
            {
                let hex = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u8;
                out.push(hex(bytes[i + 1]) * 16 + hex(bytes[i + 2]));
                i += 2;
            }
            byte => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpStream;

    async fn send(port: u16, request: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        reply
    }

    async fn listener() -> (TcpListener, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        (listener, port)
    }

    #[tokio::test]
    async fn the_redirect_query_comes_back_decoded() {
        let (listener, port) = listener().await;
        let wait = tokio::spawn(async move {
            wait_for_redirect(
                &listener,
                Instant::now() + Duration::from_secs(5),
                PER_CONNECTION,
            )
            .await
        });

        let reply = send(
            port,
            "GET /?code_autorisation=abc%2D123&note=a+b HTTP/1.1\r\nHost: localhost\r\n\r\n",
        )
        .await;

        assert!(reply.contains("Sign-in received"), "{reply}");
        assert!(!reply.contains("Signed in"), "{reply}");
        assert_eq!(
            wait.await.unwrap().unwrap(),
            [
                ("code_autorisation".to_string(), "abc-123".to_string()),
                ("note".to_string(), "a b".to_string()),
            ]
        );
    }

    #[tokio::test]
    async fn other_requests_are_answered_and_the_wait_goes_on() {
        let (listener, port) = listener().await;
        let wait = tokio::spawn(async move {
            wait_for_redirect(
                &listener,
                Instant::now() + Duration::from_secs(5),
                PER_CONNECTION,
            )
            .await
        });

        let favicon = send(port, "GET /favicon.ico HTTP/1.1\r\n\r\n").await;
        assert!(favicon.contains("Waiting"), "{favicon}");
        let favicon = send(port, "GET /favicon.ico?v=1 HTTP/1.1\r\n\r\n").await;
        assert!(favicon.contains("Waiting"), "{favicon}");
        send(port, "GET /?code_autorisation=xyz HTTP/1.1\r\n\r\n").await;

        let query = wait.await.unwrap().unwrap();
        assert_eq!(query[0].1, "xyz");
    }

    #[tokio::test]
    async fn a_silent_connection_does_not_block_the_redirect() {
        let (listener, port) = listener().await;
        let wait = tokio::spawn(async move {
            let per_connection = Duration::from_millis(200);
            wait_for_redirect(
                &listener,
                Instant::now() + Duration::from_secs(30),
                per_connection,
            )
            .await
        });
        // Connects first and never sends a byte.
        let _silent = TcpStream::connect(("127.0.0.1", port)).await.unwrap();

        send(port, "GET /?code_autorisation=late HTTP/1.1\r\n\r\n").await;

        assert_eq!(wait.await.unwrap().unwrap()[0].1, "late");
    }

    #[tokio::test]
    async fn no_redirect_in_time_is_a_clear_error() {
        let (listener, _port) = listener().await;
        let error = wait_for_redirect(
            &listener,
            Instant::now() + Duration::from_millis(50),
            PER_CONNECTION,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, ServiceError::Auth(_)), "{error:?}");
        assert!(error.to_string().contains("timed out"), "{error}");
    }

    #[test]
    fn decoding_keeps_a_broken_escape_as_it_is() {
        assert_eq!(decode("100%"), "100%");
        assert_eq!(decode("%zz"), "%zz");
        assert_eq!(decode("%41%42"), "AB");
        assert_eq!(decode("%+1"), "% 1");
        assert_eq!(decode("%C3%A9"), "é");
    }
}
