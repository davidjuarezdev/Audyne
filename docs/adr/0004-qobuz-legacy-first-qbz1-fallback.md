# 0004. Qobuz downloads try legacy `getFileUrl` first, then fall back to qbz-1 automatically

- Status: Accepted (proposed 2026-12-05 from Phase 0 results; backfilled 2026-12-07)
- Date: 2026-12-05
- Requirements: R-14, R-15, R-16, R-17
- Related: PR #2 (probe, [`probes/qobuz-probe`](../../probes/qobuz-probe)), PR #4 (plugin contract)

## Context

Qobuz serves the same track two ways:

| Route | Calls | What comes back |
|---|---|---|
| Legacy | Signed `track/getFileUrl` | One plain, unencrypted file at one URL |
| qbz-1 | `session/start`, then `file/url` | An init segment and N CMAF segments with AES-encrypted FLAC frames (HKDF-SHA256 session key, AES-128-CBC key unwrap, AES-128-CTR frames) |

The web player uses qbz-1. Reports in 2026 conflicted on whether legacy still worked.

The Phase 0 probe (PR #2, run on David's Studio account on 2026-12-05, test track
64868955) found:

- **Legacy works** for MP3 320, FLAC 16/44.1 and FLAC 24/96.
- **qbz-1 works** for FLAC 16/44.1 and 24/96; segments decrypted correctly.
- A **full 24/192 track** downloaded through qbz-1 (`--full`) decrypted into a FLAC file
  that played start to finish.
- Asking for 24/192 on a track without a 192 kHz master returns 24/96 on both routes.
  That is the track, not the account (`FormatRestrictedByFormatAvailability`).

## Options considered

1. **Legacy only.** Simplest, but stops working the day Qobuz retires `getFileUrl`.
2. **qbz-1 only.** Matches the web player, but every download pays for decryption and
   session handling, and it is the newer, less understood path.
3. **Both, legacy first, qbz-1 as automatic fallback.** More code, but survives the most
   likely change without a release.

## Decision

We will implement both routes in the Qobuz plugin. Legacy `getFileUrl` is built first
because it needs no decryption. qbz-1 is the automatic fallback when legacy fails for a
route reason (for example HTTP 410 or 403, or a file that fails validation).

## Consequences

- The plugin contract's download plan carries one of two shapes: a direct file URL, or a
  list of encrypted segments with a decryptor. PR #4 implements this shape and an ordered
  route list that the host runs.
- Each download records which route served it, so the database shows when Qobuz starts
  retiring a route.
- Offline tests replay fixtures of both routes, so the fallback path stays tested even
  while legacy works.
- Open questions for the Qobuz plugin phase: whether `n_segments` counts the init segment,
  whether MP3 via qbz-1 (MP3 inside MP4) is worth supporting, and how long a qbz-1 session
  lives.
- Gotcha found on the way: play.qobuz.com (web player 8.3.0) links `bundle.js` by absolute
  URL, which breaks the relative-path regex streamrip and qobine use to find the app ID and
  secrets.
