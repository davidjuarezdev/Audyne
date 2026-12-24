//! The reqwest client against a tiny HTTP server on 127.0.0.1, started inside each test.
//! No internet: every request goes to the local server.

use audyne_engine::{ClientConfig, MediaFetcher, ReqwestClient};
use audyne_plugin_api::{Body, HttpClient, HttpError, HttpRequest};
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

/// Start a server that runs `handle` for every connection. Returns its base URL.
async fn serve<F, Fut>(handle: F) -> String
where
    F: Fn(TcpStream) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            tokio::spawn(handle(stream));
        }
    });
    format!("http://{addr}")
}

/// Read one request: the head, then as many body bytes as Content-Length says.
async fn read_request(stream: &mut TcpStream) -> String {
    let mut data = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        let n = stream.read(&mut buf).await.unwrap();
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&data).to_string();
        if let Some(end) = text.find("\r\n\r\n") {
            let length = text[..end]
                .lines()
                .find_map(|l| {
                    let (name, value) = l.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            if data.len() >= end + 4 + length {
                break;
            }
        }
    }
    String::from_utf8_lossy(&data).to_string()
}

fn client(config: ClientConfig) -> ReqwestClient {
    ReqwestClient::new(config).unwrap()
}

#[tokio::test]
async fn status_headers_and_body_come_through() {
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel();
    let base = serve(move |mut stream| {
        let seen = seen_tx.clone();
        async move {
            seen.send(read_request(&mut stream).await).unwrap();
            let reply = "HTTP/1.1 404 Not Found\r\nX-Test: yes\r\nContent-Length: 7\r\nConnection: close\r\n\r\nmissing";
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
    })
    .await;

    let request = HttpRequest::post(
        format!("{base}/api/session/start?a=1"),
        Body::Form(vec![("profile".into(), "qbz-1".into())]),
    )
    .header("X-App-Id", "123");
    let response = client(ClientConfig::default()).send(request).await.unwrap();

    assert_eq!(response.status, 404, "a 404 is a response, not an error");
    assert_eq!(response.header("x-test"), Some("yes"));
    assert_eq!(response.body, b"missing");

    let seen = seen_rx.recv().await.unwrap().to_ascii_lowercase();
    assert!(
        seen.starts_with("post /api/session/start?a=1 http/1.1"),
        "{seen}"
    );
    assert!(seen.contains("x-app-id: 123"), "{seen}");
    assert!(
        seen.contains("content-type: application/x-www-form-urlencoded"),
        "{seen}"
    );
    assert!(seen.contains(&format!("user-agent: audyne/{}", env!("CARGO_PKG_VERSION"))));
    assert!(seen.ends_with("profile=qbz-1"), "{seen}");
}

#[tokio::test]
async fn a_json_body_is_sent_as_json() {
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel();
    let base = serve(move |mut stream| {
        let seen = seen_tx.clone();
        async move {
            seen.send(read_request(&mut stream).await).unwrap();
            let reply = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
    })
    .await;

    let request = HttpRequest::post(format!("{base}/x"), Body::Json(r#"{"a":1}"#.into()));
    client(ClientConfig::default()).send(request).await.unwrap();

    let seen = seen_rx.recv().await.unwrap();
    assert!(
        seen.to_ascii_lowercase()
            .contains("content-type: application/json")
    );
    assert!(seen.ends_with(r#"{"a":1}"#), "{seen}");
}

#[tokio::test]
async fn a_media_body_arrives_in_pieces() {
    let base = serve(|mut stream| async move {
        read_request(&mut stream).await;
        let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
        stream.write_all(head.as_bytes()).await.unwrap();
        stream.write_all(b"4\r\nfLaC\r\n").await.unwrap();
        stream.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        stream.write_all(b"6\r\n-audio\r\n0\r\n\r\n").await.unwrap();
    })
    .await;

    let fetcher = client(ClientConfig::default());
    let mut body = fetcher
        .open(HttpRequest::get(format!("{base}/file")))
        .await
        .unwrap();
    assert_eq!(body.status(), 200);

    let mut pieces = Vec::new();
    while let Some(piece) = body.next_chunk().await.unwrap() {
        pieces.push(piece);
    }
    assert!(
        pieces.len() >= 2,
        "expected the body in pieces, got {pieces:?}"
    );
    assert_eq!(pieces.concat(), b"fLaC-audio");
}

#[tokio::test]
async fn an_api_response_over_the_size_limit_is_refused() {
    // Chunked, with no Content-Length: the limit is checked while the body arrives.
    let base = serve(|mut stream| async move {
        read_request(&mut stream).await;
        let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
        stream.write_all(head.as_bytes()).await.unwrap();
        stream.write_all(b"6\r\n{\"a\":1\r\n").await.unwrap();
        stream.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        stream
            .write_all(b"6\r\n,\"b\":2\r\n0\r\n\r\n")
            .await
            .unwrap();
    })
    .await;
    let small = client(ClientConfig {
        max_response_bytes: 10,
        ..ClientConfig::default()
    });

    let error = small
        .send(HttpRequest::get(format!("{base}/api/big")))
        .await
        .unwrap_err();

    let HttpError::Network(message) = &error else {
        panic!("expected a network error, got {error:?}");
    };
    assert!(message.contains("10 bytes"), "{message}");
}

#[tokio::test]
async fn an_api_response_at_the_size_limit_comes_through() {
    let base = serve(|mut stream| async move {
        read_request(&mut stream).await;
        let reply = "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n0123456789";
        stream.write_all(reply.as_bytes()).await.unwrap();
    })
    .await;
    let small = client(ClientConfig {
        max_response_bytes: 10,
        ..ClientConfig::default()
    });

    let response = small
        .send(HttpRequest::get(format!("{base}/api/ok")))
        .await
        .unwrap();
    assert_eq!(response.body, b"0123456789");
}

#[tokio::test]
async fn no_more_than_the_limit_run_at_once() {
    let active = Arc::new(AtomicUsize::new(0));
    let most = Arc::new(AtomicUsize::new(0));
    let (a, m) = (active.clone(), most.clone());
    let base = serve(move |mut stream| {
        let (active, most) = (a.clone(), m.clone());
        async move {
            read_request(&mut stream).await;
            let now = active.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(150)).await;
            active.fetch_sub(1, Ordering::SeqCst);
            let reply = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
    })
    .await;

    let http = Arc::new(client(ClientConfig::default()));
    let mut tasks = Vec::new();
    for i in 0..5 {
        let (http, url) = (http.clone(), format!("{base}/{i}"));
        tasks.push(tokio::spawn(async move {
            http.send(HttpRequest::get(url)).await
        }));
    }
    for task in tasks {
        assert_eq!(task.await.unwrap().unwrap().status, 200);
    }
    assert_eq!(most.load(Ordering::SeqCst), 2, "the default limit is 2");
}

#[tokio::test]
async fn an_open_media_body_keeps_its_place_until_dropped() {
    let base = serve(|mut stream| async move {
        read_request(&mut stream).await;
        let reply = "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nfLaC";
        stream.write_all(reply.as_bytes()).await.unwrap();
    })
    .await;
    let http = client(ClientConfig {
        max_in_flight: 1,
        ..ClientConfig::default()
    });

    let body = http
        .open(HttpRequest::get(format!("{base}/a")))
        .await
        .unwrap();
    let waiting = tokio::time::timeout(
        Duration::from_millis(200),
        http.send(HttpRequest::get(format!("{base}/b"))),
    )
    .await;
    assert!(
        waiting.is_err(),
        "the second request should wait for the open body"
    );

    drop(body);
    let response = http
        .send(HttpRequest::get(format!("{base}/b")))
        .await
        .unwrap();
    assert_eq!(response.body, b"fLaC");
}

#[tokio::test]
async fn a_server_that_never_answers_times_out() {
    let base = serve(|mut stream| async move {
        read_request(&mut stream).await;
        tokio::time::sleep(Duration::from_secs(10)).await;
        drop(stream);
    })
    .await;
    let http = client(ClientConfig {
        read_timeout: Duration::from_millis(200),
        ..ClientConfig::default()
    });

    let error = http
        .send(HttpRequest::get(format!("{base}/slow")))
        .await
        .unwrap_err();

    assert_eq!(error, HttpError::Timeout);
}

#[tokio::test]
async fn a_body_that_stalls_partway_times_out() {
    let base = serve(|mut stream| async move {
        read_request(&mut stream).await;
        let head = "HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nfLaC";
        stream.write_all(head.as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_secs(10)).await;
        drop(stream);
    })
    .await;
    let http = client(ClientConfig {
        read_timeout: Duration::from_millis(200),
        ..ClientConfig::default()
    });

    let mut body = http
        .open(HttpRequest::get(format!("{base}/file")))
        .await
        .unwrap();
    let mut result = body.next_chunk().await;
    while let Ok(Some(_)) = result {
        result = body.next_chunk().await;
    }

    assert_eq!(result.unwrap_err(), HttpError::Timeout);
}

#[tokio::test]
async fn a_network_error_does_not_repeat_the_url() {
    // A port nothing listens on: bind one, note it, close it.
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };

    let error = client(ClientConfig::default())
        .send(HttpRequest::get(format!(
            "http://127.0.0.1:{port}/file?request_sig=secret-sig"
        )))
        .await
        .unwrap_err();

    let HttpError::Network(message) = &error else {
        panic!("expected a network error, got {error:?}");
    };
    assert!(!message.contains("secret-sig"), "{message}");
    assert!(!message.contains("/file"), "{message}");
}

// ------------------------------------------------------------------ redirects

/// A server that answers every request with `reply` and reports each request it read.
async fn recording(reply: &'static str) -> (String, mpsc::UnboundedReceiver<String>) {
    let (seen_tx, seen_rx) = mpsc::unbounded_channel();
    let base = serve(move |mut stream| {
        let seen = seen_tx.clone();
        async move {
            seen.send(read_request(&mut stream).await).unwrap();
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
    })
    .await;
    (base, seen_rx)
}

/// A server that redirects every request to `location` with `status`.
async fn redirecting(status: u16, location: String) -> String {
    serve(move |mut stream| {
        let location = location.clone();
        async move {
            read_request(&mut stream).await;
            let reply = format!(
                "HTTP/1.1 {status} Moved\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
    })
    .await
}

const OK_REPLY: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";

#[tokio::test]
async fn a_redirect_to_the_same_host_keeps_the_request_headers() {
    // One server: /start redirects to /end on the same host and port.
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel();
    let base = serve(move |mut stream| {
        let seen = seen_tx.clone();
        async move {
            let request = read_request(&mut stream).await;
            let reply = if request.starts_with("GET /start") {
                "HTTP/1.1 302 Found\r\nLocation: /end\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            } else {
                seen.send(request).unwrap();
                OK_REPLY
            };
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
    })
    .await;

    let response = client(ClientConfig::default())
        .send(HttpRequest::get(format!("{base}/start")).header("X-User-Auth-Token", "made-up"))
        .await
        .unwrap();

    assert_eq!(response.status, 200);
    let seen = seen_rx.recv().await.unwrap().to_ascii_lowercase();
    assert!(seen.starts_with("get /end"), "{seen}");
    assert!(seen.contains("x-user-auth-token: made-up"), "{seen}");
}

#[tokio::test]
async fn a_redirect_to_another_host_drops_the_request_headers() {
    // Another port is another origin: the token and app id must not reach it.
    let (target, mut seen_rx) = recording(OK_REPLY).await;
    let start = redirecting(302, format!("{target}/file")).await;

    let response = client(ClientConfig::default())
        .send(
            HttpRequest::get(format!("{start}/api"))
                .header("X-User-Auth-Token", "made-up")
                .header("X-App-Id", "123"),
        )
        .await
        .unwrap();

    assert_eq!(response.body, b"ok");
    let seen = seen_rx.recv().await.unwrap().to_ascii_lowercase();
    assert!(seen.starts_with("get /file"), "{seen}");
    assert!(!seen.contains("x-user-auth-token"), "{seen}");
    assert!(!seen.contains("x-app-id"), "{seen}");
    assert!(!seen.contains("referer"), "{seen}");
}

#[tokio::test]
async fn a_post_redirected_with_303_becomes_a_get_without_its_body() {
    let (target, mut seen_rx) = recording(OK_REPLY).await;
    let start = redirecting(303, format!("{target}/done")).await;

    client(ClientConfig::default())
        .send(HttpRequest::post(
            format!("{start}/form"),
            Body::Form(vec![("password".into(), "made-up".into())]),
        ))
        .await
        .unwrap();

    let seen = seen_rx.recv().await.unwrap();
    assert!(seen.starts_with("GET /done"), "{seen}");
    assert!(!seen.contains("made-up"), "{seen}");
}

#[tokio::test]
async fn a_body_is_not_resent_to_another_host() {
    // 307 and 308 keep the method and body; to another host that would leak the body.
    let (target, mut seen_rx) = recording(OK_REPLY).await;
    let start = redirecting(307, format!("{target}/form")).await;

    let error = client(ClientConfig::default())
        .send(HttpRequest::post(
            format!("{start}/form"),
            Body::Form(vec![("password".into(), "made-up".into())]),
        ))
        .await
        .unwrap_err();

    assert!(matches!(error, HttpError::Network(_)), "{error:?}");
    assert!(seen_rx.try_recv().is_err(), "the other host was asked");
}

#[tokio::test]
async fn endless_redirects_stop() {
    let (seen_tx, _seen_rx) = mpsc::unbounded_channel::<()>();
    let base = serve(move |mut stream| {
        let _keep = seen_tx.clone();
        async move {
            read_request(&mut stream).await;
            let reply = "HTTP/1.1 302 Found\r\nLocation: /again\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
    })
    .await;

    let error = client(ClientConfig::default())
        .send(HttpRequest::get(format!("{base}/again")))
        .await
        .unwrap_err();

    let HttpError::Network(message) = &error else {
        panic!("expected a network error, got {error:?}");
    };
    assert!(message.contains("redirects"), "{message}");
}
