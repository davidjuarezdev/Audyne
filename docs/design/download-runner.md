# Host download runner

Status: accepted with PR #13 (2026-12-24; proposed 2026-12-20) and built in PR #16
(2026-12-24), with the file sink added by PR #18. Code:
[`crates/engine`](../../crates/engine). Jira:
[AUD-38](https://davidjuarez.atlassian.net/browse/AUD-38).
Requirements: R-15, R-22 (in part), R-61. Builds on [the plugin contract](plugin-contract.md).

The plugin contract covers the plugin's half: a plugin describes how to download a track
as a `DownloadPlan`. This doc covers the host's half: the code that sends the plugin's API
requests, fetches the bytes a plan describes, feeds them through the decryptor, and falls
back to the next route when one fails. The contract lists it under "Not in this contract
yet".

## The shape in one picture

```
CLI (AUD-8)
  │  download_track(session, track_id, max_quality, sink)
  ▼
runner (crates/engine)                               plugin session
  for route in session.routes() ────────────────────▶ [legacy, qbz-1]
    plan = session.plan(track, quality, route) ─────▶ DownloadPlan
    fetch plan.source with the media fetcher
      Direct:    stream chunks ─▶ decryptor? ─▶ sink
      Segmented: each segment  ─▶ decryptor  ─▶ sink
    decryptor.finish() ─▶ final bytes ─▶ sink
    ok  ──▶ return Downloaded { route, quality, format, bytes, attempts }
    err ──▶ sink.discard(); next route only if err.try_next_route()
```

## Decisions

### 1. A new crate, `crates/engine`

`audyne-engine` is the host's core library. It starts with two modules, `http` (the
reqwest client) and `runner`. The download database, tagging and the job queue join it
later. The CLI, server and desktop app all call it, so none of them repeats the loop.

### 2. One reqwest client, two faces

`ReqwestClient` wraps one `reqwest::Client` per service and offers:

- **`HttpClient`** (the contract's trait), for the plugin's API calls. It reads the whole
  response into memory, which is fine for JSON. A response over 16 MiB (`max_response_bytes`)
  is refused as it arrives, with or without a `Content-Length`, as `HttpError::Network`.
- **`MediaFetcher`** (an engine trait, not in the contract), for media bytes. It hands back
  the body in chunks as they arrive, so a 150 MB hi-res FLAC never sits in memory whole.
  Plugins never see this trait: the contract already says the host, not the plugin, fetches
  media bytes.

Both go through the same client, so its limits cover API calls and media alike:

- **At most 2 requests in flight per service by default** (R-22: low concurrency), set with a
  semaphore. A config setting can raise it later.
- Timeouts: 15 s to connect, 60 s without receiving a byte.
- A plain `Audyne/<version>` user agent; nothing that identifies the user.
- Redirects followed by the client itself, up to 10. A redirect to another host drops the
  plugin's headers (app id, token, session id) and never resends a request body; HTTPS never
  redirects to plain HTTP; no `Referer` is sent.
- No retries yet. Retry with back-off and honouring `Retry-After` is
  [AUD-19](https://davidjuarez.atlassian.net/browse/AUD-19) (R-22), which wraps this client.

Transport failures map to the contract's `HttpError` (`Network`, `Timeout`). An HTTP status
is never an error at this layer: a 404 is a response, and whoever asked decides what it means.

### 3. The fallback loop follows the contract exactly

For each route in `session.routes()`, in order:

1. Ask for a plan. If `plan()` fails, try the next route when `try_next_route()` is true;
   otherwise stop and return that error.
2. Fetch and decrypt. A failure here follows the same rule.
3. If the plan has a decryptor, call its `finish()`. On success, write the bytes it returns
   to the sink before returning: a decryptor that buffers (the contract's `finish` returns
   `Vec<u8>` for this) would otherwise leave the file short. Its error (a missing segment)
   follows the same rule.

What a media fetch failure means, since the plugin isn't there to judge it:

| During the media fetch | Becomes | Effect |
|---|---|---|
| HTTP 200 | (bytes) | continue |
| HTTP 429 | `RateLimited { retry_after }` | stop |
| Any other HTTP status (403 expired link, 404, 410, 5xx, or a 2xx such as 204 that can't carry the file) | `RouteFailed("segment 3: HTTP 403")` | next route |
| HTTP 200 whose body ends with no bytes | `RouteFailed("segment 3: empty body")` | next route |
| Transport error (reset, timeout) | `Http(..)` | stop (AUD-19 adds retries) |

Treating a 5xx as route trouble means one bad CDN response sends the track to qbz-1 instead
of failing it. That is the more useful outcome while there are no retries.

When every route fails, the runner returns all the attempts in order
(`Vec<(RouteId, ServiceError)>`), so the CLI can say why each route failed, and the failure
log (AUD-21) can store it.

### 4. Fetching each shape

- **Direct.** Stream the body. Without a decryptor, write each chunk to the sink. With one,
  feed each chunk to it with a running chunk index, as the contract says, and write what it
  returns.
- **Segmented.** Fetch the segments one at a time, strictly in list order. With a decryptor,
  feed each whole segment with its list index and write what it returns; without one, write
  each segment as it is, as the contract's test runner does. One at a time keeps memory to
  one segment (a 10-second 24/192 segment is a few MB) and keeps the load on Qobuz low. A
  segment held for a decryptor may not grow past 32 MiB (`MAX_SEGMENT_BYTES`); a larger one
  fails the route with `RouteFailed`, so the next route is tried.
  Fetching a few segments ahead in parallel can come later if downloads are too slow.

No resuming yet: an interrupted download starts again from zero. Range requests for direct
files without a decryptor can come with AUD-19.

### 5. The runner writes to a sink; the caller decides where it lands

The runner writes plain bytes to a `Sink` (`write`, `discard`). It never names files. That
keeps this story about fetching and fallback, and leaves R-18 (write to a `.part` file,
rename only when complete) to [AUD-17](https://davidjuarez.atlassian.net/browse/AUD-17),
which implements a file sink. When a route fails partway, the runner calls `discard` before
trying the next route, so bytes from two routes never mix. On success the runner returns and
the caller commits.

**The file sink (AUD-17).** `FileSink::new(target)` writes to `<target>.part`, created on
the first write that has bytes (a stale part file from an earlier crash is overwritten; an
empty write creates and changes nothing). `discard` removes it. `commit` flushes and syncs
the file, then renames it to `target`, replacing a file already there; committing a sink
that got no bytes, or one with a write that failed partway, is an error and creates
nothing. Dropping the sink without committing removes the part file, which covers a task
that stops partway or a panic. Removal is best effort: if it fails, the failure is logged
and the part file stays until the next download of that track overwrites it.
`download_to_file` runs `download_track` into a `FileSink` and commits only on success, so
the final name appears only after the last byte and the decryptor's `finish()` succeed.
The part file is locked while a sink writes it, so a second download of the same track at
the same time fails instead of mixing its bytes in. That needs a file system that can lock
files: on one that can't (some network shares), the sink writes without the lock and gives
no such protection. A target whose name ends in `.part` is refused, so one download's
final name can't be another's part file. Trailing dots and spaces are ignored for that
check, because Windows drops them (`track.flac.part.` opens `track.flac.part`). A part
entry that isn't a plain file (a symlink, a folder, a FIFO), or that is a hard link to the
track already saved, is refused before anything is emptied. A hard link to some other file
is not detected; nothing in Audyne makes hard links. A target that doesn't end in a file
name (an empty path, or one ending in a separator, `.` or `..`) is refused too. On Unix,
`commit` also tries to sync the folder, so the new name survives a power cut; that step is
best effort, and a commit still succeeds if it fails (the failure is logged). Power loss
mid-download can still leave a `.part` file behind; the next download of the same track
that writes bytes overwrites it.

**When the sink itself fails**, the download stops: no other route is tried, because a full
disk or a missing folder will fail the next route too. `ServiceError` describes the service,
not the local disk, so the runner's own error type carries a separate variant for it
(`DownloadError::Sink(io::Error)`, next to the per-route attempts). Specifically:

- `write` fails, or the route stops the download: return that error. The runner still calls
  `discard`, but a failure there doesn't replace the first error, which says what to do next
  (such as signing in again); it is logged as a warning instead.
- `discard` fails after a route failed: stop and return the sink error with the route
  attempts so far. The next route starts only after a successful `discard`, so bytes from two
  routes can never end up in one file.

Writes are small and synchronous for now. If they ever stall the network side, the sink can
move to a blocking thread without changing the runner.

### 6. Secrets stay out of logs

The runner logs route names, segment numbers, sizes and statuses, never URLs with their
query strings, headers or keys (R-32). `HttpRequest`'s `Debug` already hides those; the
runner's error messages name the segment by number, not by URL.

## Tests (all offline)

- **Runner:** a fake `MediaFetcher` and a fake `ServiceSession` with scripted routes. Cases:
  the first route works and the second is never asked; `plan()` says `RouteFailed` and the
  second route serves; a later segment answering 403, after earlier segments were written,
  falls back and the sink was discarded; a transport error partway through a direct body
  stops without trying another route; a 204 or an empty 200 falls back; a segmented plan
  without a decryptor writes each segment as it is; a decrypt error mid-stream falls back;
  `Unavailable`, `Auth` and 429 stop without trying another route; all routes failing
  returns every attempt in order; segments are fed in order with the right indexes; a direct
  download with a decryptor gets chunk indexes; bytes that `finish()` returns reach the sink
  after everything `feed` returned; a failing `write` stops without trying another route; a
  failing `discard` after a route failure stops before the next route starts; a segment too
  big to hold for its decryptor falls back.
- **ReqwestClient:** a tiny HTTP server on `127.0.0.1` inside the test (no internet): status,
  headers and body come through; a body arrives in chunks; no more than the limit run at
  once; a server that never answers times out as `HttpError::Timeout`; an API response over
  the size limit, sent without a `Content-Length`, is refused; a redirect to another host
  arrives without the request's headers, and a body is never resent there.

## Not in this story

- Retries, back-off and rate limits (AUD-19), progress events (AUD-28), the download
  database (AUD-20).
- Downloading several tracks at once. The CLI downloads one track at a time in Sprint 1.

## Open question

`file/url`'s `n_segments` decides how many segment requests the Qobuz plan lists (AUD-11),
and whether it counts the init segment is unconfirmed until the live check (AUD-39). The
runner doesn't care: it fetches the list it is given, and the decryptor's `finish()` fails
if the list was one short. If the list is one too long, the extra request fails (no such
segment) and the route falls back, which is noisy but never writes a broken file.
