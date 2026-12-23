# Qobuz API fixtures

Real Qobuz API responses, recorded by the Phase 0 probe
([`probes/qobuz-probe`](../../../../probes/qobuz-probe)) on David's account and redacted, so
the Qobuz plugin can be tested offline (R-81).

Each file is one exchange, in the shape the probe writes:

```json
{ "endpoint": "track/getFileUrl", "status": 200, "body": { "...": "..." } }
```

## What is here

All of them are for track `394845155` (a 24-bit/192 kHz track).

| File | Endpoint | What it shows |
|---|---|---|
| `get-file-url-fmt{5,6,7,27}.json` | `track/getFileUrl` (legacy) | One plain file URL per format: MP3 320, FLAC 16/44.1, 24/96, 24/192 |
| `get-file-url-bad-signature.json` | `track/getFileUrl` | HTTP 400 when the request is signed with the wrong region secret |
| `session-start.json` | `session/start` (qbz-1) | A streaming session and when it expires |
| `file-url-fmt{5,6,7,27}.json` | `file/url` (qbz-1) | Segment URL template, segment count, wrapped track key (redacted) |

### Hand-written (synthetic) fixtures

| File | Endpoint | Why it is hand-written |
|---|---|---|
| `synthetic-track-get.json` | `track/get` | Never recorded: it needs a signed-in probe run, and the Qobuz subscription lapsed in Dec 2026 |
| `synthetic-album-get.json` | `album/get` | Same |

Their names start with `synthetic-` and each carries a `"synthetic"` note at the top. The
ids, names and URLs are made up; the field names follow what public Qobuz clients read
(streamrip's `metadata/track.py` and `metadata/album.py`). Replace them with recorded ones
when the account is active again (Jira AUD-39), and fix the parsers if the real shape
differs.

Format ids: 5 = MP3 320, 6 = FLAC 16/44.1, 7 = 24-bit up to 96 kHz, 27 = 24-bit up to
192 kHz. No audio is committed.

## How they are kept free of secrets

The probe redacts as it records: tokens, session ids, keys, request signatures, personal
account fields and signed URL query values become `"<redacted>"`. The `fixtures` test
(`tests/fixtures.rs`) then checks every file here and fails if it finds an unredacted
token, signature, session id or key (R-32), or any long string that looks like one. Its
report names the field, never the value.

Because the secrets are gone, tests cannot replay signatures or decrypt with these keys.
They test parsing and the plugin's decisions; crypto tests use their own made-up keys.

## One hand edit: the `$SEGMENT$` placeholder

The `file/url` fixtures were recorded before the probe learned to keep the placeholder
that marks where the segment number goes in `url_template`, so redaction replaced it.
It was put back by hand as `s=$SEGMENT$`: `s` is the only parameter whose name fits a
segment number, but the recording no longer shows which one it was. Tests only rely on
the template holding `$SEGMENT$` once, which the `fixtures` test checks. Re-recording
these files (AUD-39, which needs a Qobuz subscription) will confirm the position.

## Adding or refreshing fixtures

1. Run the probe (see its README). It writes `probe-output/<time>/fixtures/` (gitignored).
2. Copy the files you need here under a descriptive name, keeping the JSON unchanged.
3. Skim them, then run `cargo test -p audyne-qobuz`. If the `fixtures` test flags a file,
   fix the probe's redaction and record again rather than editing values by hand.
