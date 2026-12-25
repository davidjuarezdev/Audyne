# Service plugin contract

Status: accepted with [PR #4](https://github.com/davidjuarezdev/Audyne/pull/4)
(2026-12-09; proposed 2026-12-07). Code: [`crates/plugin-api`](../../crates/plugin-api). The
Qobuz plugin ([`crates/qobuz`](../../crates/qobuz), PRs #9 to #14) is the first plugin
built on it.

Every streaming service (Qobuz first) is one plugin. This doc explains the traits and types a
plugin implements, and why they look the way they do. It builds on the plan doc's
"Plugin model" section and on the Phase 0 probe results.

## What Phase 0 told us

Qobuz serves the same track in two shapes, and both worked on David's account on 2026-12-05:

| Route | Shape | Decryption |
|---|---|---|
| Legacy `track/getFileUrl` | One plain FLAC file at one URL (up to 24/96 in the run) | None |
| `session/start` + `file/url` (qbz-1) | Init segment, then N CMAF audio segments | AES (per-session key, per-track key, per-frame CTR) |

Decision: a plugin supports both, tries legacy first, and falls back to qbz-1 by itself.
The contract has to carry both shapes and make the fallback automatic.

## The shape in one picture

```
host (CLI / server / desktop)                     plugin (e.g. qobuz)
─────────────────────────────                     ────────────────────
                    ServicePlugin   (signed out)
  info(), parse_url(url)  ───────────────────────▶  pure, no network
  browser_login_url(), login(input) ─────────────▶  API calls via HttpClient
  connect(credentials)    ───────────────────────▶  returns a ServiceSession

                    ServiceSession  (signed in)
  resolve(media), search(...) ───────────────────▶  metadata
  routes()                ───────────────────────▶  [legacy, qbz-1]
  plan(track, quality, route) ───────────────────▶  DownloadPlan
      │
      ▼
  DownloadPlan { route, quality, format, source }
      source = Direct    { request, size, decryptor? }
             | Segmented { segments[], decryptor? }
      │
      ▼
  host fetches the bytes ──▶ decryptor.feed(i, bytes) ──▶ host writes plain bytes
                             decryptor.finish()       ──▶ host renames .part to final file
```

## Decisions

### 1. Two traits: signed out, then signed in

`ServicePlugin` covers what works without an account: its id and capabilities, URL
recognition, and sign-in. `connect` returns a `ServiceSession`, and only a session can resolve
metadata or plan downloads. The compiler enforces "sign in first", which is the kind of check
the plan wants Rust for.

### 2. The host does the I/O, through an `HttpClient` it hands the plugin

The plan says "plugins describe work; the host performs all I/O". Strictly sans-IO plugins
return a request, wait to be handed the response, and continue as a hand-written state
machine. Qobuz's flows are multi-step (scrape the bundle, try each region secret, start a
streaming session, then call `file/url`), and writing each of those as a state machine is
exactly the kind of code that sends AI tools into long compiler loops.

So this contract keeps what sans-IO is for and drops the state machines:

- The plugin never opens a socket or a file. Every API call goes through the
  `HttpClient` trait the host passes in, so rate limiting, retries, proxies and logging
  still live in one place.
- Plugin code reads top to bottom with `.await`.
- Tests stay offline: a fake `HttpClient` replays recorded responses (see
  `tests/fallback_flow.rs`).
- Media bytes are never fetched by the plugin. A plan describes them; the host fetches them.
- Decryption stays pure: bytes in, bytes out, no I/O (decision 4).

This is a deliberate change from the plan's wording. It is worth stress-testing with the
other models.

### 3. Fallback is an ordered list of routes, run by the host

`routes()` returns the routes best first (`[legacy, qbz-1]` for Qobuz). For each one the host
asks for a plan and runs it. It moves to the next route when the error says the route is at
fault (`ServiceError::try_next_route()`: `RouteFailed`, `Parse`, `Decrypt`), and stops on
anything else (`Unavailable`, `Auth`, `RateLimited`, network errors).

Why the host and not the plugin: some failures only show up during the download, which the
host performs. A legacy URL that answers 403, or a segment that fails to decrypt, happens
after `plan()` returned. With the loop in the host, those fall back too.
The plugin still decides the order, and may drop a route at run time (for example after
`getFileUrl` answers 410), so the next track skips it.

The plan records which route it came from, so the database can show when a service starts
retiring a route.

### 4. Decryption is a small stateful object the plugin owns

`Decryptor` has two methods: `feed(index, bytes) -> plain bytes` and `finish()`. For
qbz-1, `feed(0, init)` reads the FLAC header and the length table and returns the header;
`feed(n, segment)` decrypts the frames and checks the length; `finish()` fails if segments are
missing. The probe's `crypto.rs` and `cmaf.rs` move into it almost unchanged.

Either shape can carry a decryptor, because Deezer encrypts single files (Blowfish). For a
direct file the host feeds arbitrary chunks, and the decryptor buffers across chunk edges.
A direct download without a decryptor can resume with an HTTP Range request; with one, it
restarts from zero.

### 5. Quality is a shared ladder; the plan says what was actually served

`Quality` is ordered: `Lossy128 < Lossy320 < Cd < HiRes96 < HiRes192`. The host asks for "the
best up to X", and the plan's `quality` and `format` say what the service will really serve.
The probe saw Qobuz serve 24/96 when 24/192 was asked for a track with no 192 kHz master; that
is a normal answer, not an error.

### 6. Secrets are a type

Tokens and passwords are `Secret`, whose `Debug` prints `<redacted>`. `HttpRequest`'s `Debug`
hides header values and query strings, since Qobuz signs requests in the query. Logging a
request or a credentials struct by accident cannot leak a token. `Credentials` is
serializable so the host can store it in the OS keychain.

### 7. One crate for now

The plan's layout has `crates/model` (shared types) and `crates/plugin-api` (the traits).
Until a second crate needs the model types, both live in `plugin-api` under `media.rs`.
Splitting later is a mechanical move.

## How the Qobuz plugin maps onto it

| Contract | Qobuz |
|---|---|
| `browser_login_url` | Scrape app id from the web player bundle, build `signin/oauth?ext_app_id=…` |
| `login(BrowserRedirect)` | `oauth/callback` → token, user id |
| `connect` | Check the token (`user/login`). The region secrets are read from the web player on the first legacy plan and kept for the session, and read again if every cached secret is refused; the qbz-1 session starts on the first qbz-1 plan. Both sit behind a lock |
| `routes()` | `[legacy, qbz-1]` |
| `plan(legacy)` | Signed `track/getFileUrl` → `Source::Direct`, no decryptor |
| `plan(qbz-1)` | `session/start` (cached until it expires) + `file/url` → `Source::Segmented` with `url_template` expanded, decryptor holds the unwrapped key |
| Quality map | `Lossy320`→5, `Cd`→6, `HiRes96`→7, `HiRes192`→27 |

## Not in this contract yet

Added with the feature that needs them, so every type has a user:

- Favorites, lyrics and other capability flags, with their methods.
- Feature plugins (`Enricher`, `PostProcessor`, `Exporter`).
- Generated TypeScript types (ts-rs or specta) for the UIs.
- The rest of the host side: the job engine and the keychain. The download runner and the
  reqwest-backed `HttpClient` are in [`crates/engine`](../../crates/engine), designed in
  [download-runner.md](download-runner.md).

## Open questions

The Qobuz plugin is built, but these need a live account to answer, so they wait for the
live checks in [AUD-39](https://davidjuarez.atlassian.net/browse/AUD-39):

1. Does `file/url`'s `n_segments` count the init segment? The probe built its full download
   from the init segment's length table instead. Either way, `finish()` catches a mismatch.
2. Is MP3 (format 5) worth supporting through qbz-1, where it arrives inside MP4? Legacy
   serves plain MP3, so the plugin could treat qbz-1 MP3 as `RouteFailed` at first.
3. How long does a qbz-1 session live? It decides how often `plan()` refreshes it.
