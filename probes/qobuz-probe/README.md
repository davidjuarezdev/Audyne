# qobuz-probe (Audyne Phase 0)

A throwaway tool that answered one question before the Qobuz plugin was designed:
**which Qobuz stream route works for this account today?** Both did (see
[ADR 0004](../../docs/adr/0004-qobuz-legacy-first-qbz1-fallback.md)), and the plugin is now
built in [`crates/qobuz`](../../crates/qobuz). The probe stays in the repository to record
new API fixtures for the plugin's tests (see the
[fixtures README](../../crates/qobuz/tests/fixtures/README.md)).

| Route | Calls | What comes back |
|---|---|---|
| Legacy | `track/getFileUrl`, signed with a region secret scraped from the web player | A direct, unencrypted file URL (what streamrip uses) |
| Session (qbz-1) | `session/start`, then `file/url` with `X-Session-Id` | Segmented CMAF with AES-encrypted FLAC frames (what the web player uses) |

For each format (5 = MP3 320, 6 = FLAC 16/44.1, 7 = 24-bit up to 96 kHz, 27 = 24-bit up to 192 kHz),
it records the HTTP status and what came back. It also checks that the audio is real:

- **Legacy:** it reads the first bytes of the file to confirm `fLaC` or MP3, and flags 30-second samples.
- **Session:** it fetches the init segment and the first audio segment, decrypts them, and checks for a FLAC frame sync and the expected length.

This code is not the plugin. Its `crypto.rs` and `cmaf.rs` were ported into the plugin
(`crates/qobuz/src/qbz1`); what it is still used for is recording fixtures.

## Run it (Windows, PowerShell)

You need Rust (`cargo --version` should print a version). Then:

```powershell
cd D:\projects\audyne\probes\qobuz-probe
cargo run --release
```

A browser tab opens to sign in to Qobuz. After you sign in, the probe runs on its own and prints a report.

Useful options:

```powershell
cargo run --release -- --track-id 12345678     # a track you know is hi-res in your region
cargo run --release -- --full                  # also download that track via qbz-1 to a playable .flac
cargo run --release -- --login password        # email + password instead of browser sign-in (prompts)
cargo run --release -- --help
```

To find a track id, open the track on play.qobuz.com. The number at the end of the URL is the id.

## What it writes

Output goes in `probe-output/<unix-time>/` (gitignored):

- `report.md`: the results table and a one-line verdict per route
- `fixtures/NN-*.json`: every API response, redacted (including a `track/get` lookup of the track, kept
  as a fixture for the Qobuz plugin's tests)
- `audio/*.flac`: only with `--full`

Redaction replaces tokens, session ids, keys, request signatures, personal account fields and signed URL
query values with `<redacted>`. The `$SEGMENT$` placeholder in qbz-1 URL templates is kept. Skim the files before you share them anyway.

## Privacy

Your credentials stay on your machine. They are sent only to `qobuz.com` and are never written to disk.
The browser sign-in returns a token through a one-shot listener on `127.0.0.1`.

## Credits

The qbz-1 key derivation, CMAF parsing and bundle regexes are ported from
[SofusA/qobine](https://github.com/SofusA/qobine) (GPL-3.0). The legacy signing scheme comes from
[nathom/streamrip](https://github.com/nathom/streamrip).
