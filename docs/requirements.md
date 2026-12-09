# Requirements

Numbered requirements for Audyne. Code, tests, specs, ADRs and pull requests refer to them by
ID (for example "Implements R-11").

- As of: 2026-12-07. Status: proposal for review; IDs are stable once this file is merged.
- Sources: the [architecture plan](https://claude.ai/artifact/3iHkWZ5RVhgoePEcJzjmCF),
  the Phase 0 probe (PR #2), and the [charter](charter.md).

## How to read and change this file

- **Priority:** Must (the phase is not done without it), Should (expected, can slip a
  phase), Could (nice to have).
- **Phase:** where it is planned, from the roadmap in the [charter](charter.md). "All" means
  it applies from now on.
- **Status:** Planned, In progress, Done, or Dropped.
- IDs are grouped by area in blocks of ten, so new ones fit without renumbering. Never reuse
  or renumber an ID: mark a requirement **Dropped** with a reason instead.
- A requirement says *what*, not *how*. The *how* goes in a design doc (`docs/design/`) or an
  ADR, which lists the IDs it covers.

## Scope (R-01 to R-09)

| ID | Requirement | Priority | Phase | Status |
|---|---|---|---|---|
| R-01 | Audyne is used only by David, on his own devices, with his own service accounts. It is never listed in an app or extension store and never distributed. | Must | All | Done (policy) |
| R-02 | Audyne only downloads from services and at qualities the signed-in account is entitled to. | Must | All | Planned |

## Downloading from Qobuz (R-10 to R-29)

| ID | Requirement | Priority | Phase | Status |
|---|---|---|---|---|
| R-10 | Download a single Qobuz track from its URL. | Must | 1 | Planned |
| R-11 | Download a Qobuz album from its URL: every track, in order, with disc and track numbers. | Must | 1 | Planned |
| R-12 | Download a Qobuz playlist from its URL. | Should | 1 | Planned |
| R-13 | Download an artist's discography and a label's releases from their URLs. | Could | 2 | Planned |
| R-14 | Download at the highest quality available up to a ceiling the user sets: MP3 320, CD (16/44.1), hi-res up to 96 kHz, hi-res up to 192 kHz. When the service serves less than asked, record what was served; it is not an error. | Must | 1 | Planned |
| R-15 | Support both Qobuz delivery routes, the plain file (`getFileUrl`) and the encrypted segmented stream (qbz-1). Try legacy first and fall back to qbz-1 automatically ([ADR 0004](adr/0004-qobuz-legacy-first-qbz1-fallback.md)). | Must | 1 | Planned (each route proven separately in the probe; the automatic fallback is not built or tested yet) |
| R-16 | Decrypt qbz-1 streams into a valid FLAC file that plays start to finish. | Must | 1 | Proven in the probe |
| R-17 | Record which route served each download. | Should | 1 | Planned |
| R-18 | Write each file under a temporary name and rename it only when complete, so a failed download never leaves a broken file under the final name. | Must | 1 | Planned |
| R-19 | Check that each downloaded file is valid audio of the expected format before marking it done. | Should | 1 | Planned |
| R-20 | Skip tracks already downloaded, using a local download database. | Must | 1 | Planned |
| R-21 | Record every failure with its reason, so it can be listed and retried. | Must | 1 | Planned |
| R-22 | Retry transient network errors with back-off, respect service rate limits, and keep concurrency low by default. | Must | 1 | Planned |
| R-23 | Preview what a URL would download without downloading it (dry run). | Could | 1 | Planned |

## Sign-in and secrets (R-30 to R-39)

| ID | Requirement | Priority | Phase | Status |
|---|---|---|---|---|
| R-30 | Sign in to Qobuz through the browser (OAuth), without typing the password into Audyne. Email and password stay available as a fallback. | Must | 1 | Proven in the probe |
| R-31 | Store service tokens in the operating system's keychain, never in the config file. | Must | 1 | Planned |
| R-32 | Never write tokens, passwords, request signatures, session IDs or decryption keys to logs, debug output, fixtures or the repository. | Must | All | In progress |
| R-33 | Sign in on a headless home server (for example by copying a token over once). | Should | 2 | Planned |

## Tags, files and folders (R-40 to R-49)

| ID | Requirement | Priority | Phase | Status |
|---|---|---|---|---|
| R-40 | Tag FLAC (Vorbis comments) and MP3 (ID3) files with full metadata, including multiple artists, composers, ISRC, label, release date, release type and service IDs. | Must | 1 | Planned |
| R-41 | Produce tags that match the current tool's output tag by tag on a reference set of files (Gate B). | Must | 1 | Planned |
| R-42 | Embed cover art, and optionally save it as a separate image at a configured size. | Should | 1 | Planned |
| R-43 | Name folders and files from configurable templates. | Must | 1 | Planned |
| R-44 | Save lyrics when the service provides them. | Could | 2 | Planned |
| R-45 | Add genres and descriptors from RateYourMusic through an optional sidecar, on desktop and server only. | Could | 2 | Planned |

## Interfaces (R-50 to R-59)

| ID | Requirement | Priority | Phase | Status |
|---|---|---|---|---|
| R-50 | A command-line tool that downloads one or more URLs. | Must | 1 | Planned |
| R-51 | Search a service from the command line and pick results to download. | Should | 1 | Planned |
| R-52 | Show progress per track and overall. | Should | 1 | Planned |
| R-53 | Read settings from a TOML config file, and keep its comments when Audyne edits it. | Should | 1 | Planned |
| R-54 | A home server with an HTTP API and a web UI. | Must | 2 | Planned |
| R-55 | The web UI works as an installed phone remote (PWA) on Android and iOS (Gate D). | Must | 4 | Planned |
| R-56 | A desktop app for Windows, macOS and Linux. | Should | 3 | Planned |
| R-57 | A browser extension that sends the current page's URL to the desktop app or server. | Should | 3 | Planned |

## Plugins and services (R-60 to R-69)

| ID | Requirement | Priority | Phase | Status |
|---|---|---|---|---|
| R-60 | Each service is a separate plugin behind one contract. Adding a service changes no core code beyond registering the plugin. | Must | 0 | Contract done (PR #4); first plugin planned |
| R-61 | Plugins never open network connections or files themselves; the host performs all network and disk I/O ([ADR 0002](adr/0002-build-time-sans-io-plugins.md), [ADR 0006](adr/0006-injected-http-client.md)). | Must | 0 | Contract done (PR #4); first plugin planned |
| R-62 | Plugins declare their capabilities (search, favorites, lossless, hi-res, lyrics) so each interface can adapt. | Should | 1 | Planned |
| R-63 | Parse service responses leniently: a missing or unknown field never crashes a download. | Must | 1 | Planned |
| R-64 | Support Tidal, Deezer and SoundCloud as plugins. | Should | 2 | Planned |
| R-65 | Feature plugins (enrichers, post-processors, exporters) follow the same plugin pattern. | Could | 2 | Planned |

## Engineering quality (R-80 to R-89)

| ID | Requirement | Priority | Phase | Status |
|---|---|---|---|---|
| R-80 | Every pull request passes CI before merging: build, tests, `cargo fmt --check` and `cargo clippy` with warnings as errors. `cargo audit` runs on every pull request and weekly; an audit failure caused by a new advisory for a dependency the pull request did not change is fixed in its own pull request rather than blocking unrelated work. | Must | All | Done (PR #5) |
| R-81 | Plugin tests run offline against recorded, redacted API responses, so CI needs no service account. | Must | All | In progress (contract tests in PR #4) |
| R-82 | The code builds and its tests pass on Windows and Linux. | Must | All | Done (PR #5) |
| R-83 | TypeScript types for the UIs are generated from the Rust models, not copied by hand. | Should | 2 | Planned |
