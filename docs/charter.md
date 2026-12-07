# Audyne project charter

- Owner: David (davidjuarezdev)
- As of: 2026-12-07
- Status: proposal for review. The [architecture plan](https://claude.ai/artifact/3iHkWZ5RVhgoePEcJzjmCF)
  is a candidate, not the source of truth; this charter and the [ADRs](adr/) record what has
  been decided.

## Purpose

Audyne downloads music from streaming services David subscribes to, at the best quality each
service offers, with complete tags, for his own library. It replaces a Python tool (a fork of
streamrip) with a new codebase that can grow from a command-line tool into a home server,
desktop app, browser extension and phone remote.

## Goals

1. Download Qobuz tracks, albums and playlists at up to 24-bit/192 kHz, with tags at least as
   complete as the current tool's.
2. Keep working when a service changes its API: support more than one delivery route and fall
   back automatically ([ADR 0004](adr/0004-qobuz-legacy-first-qbz1-fallback.md)).
3. Add services (Tidal, Deezer, SoundCloud) as separate plugins without changing the core
   ([ADR 0002](adr/0002-build-time-sans-io-plugins.md)).
4. Be buildable and maintainable by one developer working mostly through AI coding tools
   ([ADR 0001](adr/0001-rust-core-typescript-uis.md)).

## Out of scope

- **Any store listing.** No Chrome Web Store, Firefox Add-ons listing, Play Store or App Store.
  Apps are installed by hand on David's own devices.
- **Sharing.** The tool, builds and credentials are for David's own devices and accounts only.
- **Services David has no account for**, and any attempt to bypass a subscription.
- **Running plugins on the phone.** The phone is a remote for the home server (a PWA).
- **WebAssembly plugins**, until reinstalling a build becomes a real chore.

## Success criteria

The roadmap is gated: each phase ends at a gate that must pass before the next starts.

| Phase | Delivers | Gate at the end | Status |
|---|---|---|---|
| 0. Research | Qobuz stream probe, API fixtures, plugin contract | **A:** a Qobuz download route is proven and the contract is drafted | Probe done (PR #2); contract in review (PR #4) |
| 1. CLI MVP | Core, tagger, download database, Qobuz plugin, CLI. Sized at 2 to 3 weeks | **B (go/no-go):** tags match today's tool tag by tag, and AI tools stay productive in Rust. If not, the core switches to TypeScript | Not started |
| 2. Server | Other services, HTTP API and web UI, optional RYM sidecar | **C:** every service passes the recorded-response test suite | Not started |
| 3. Desktop | Tauri 2 desktop app; browser extension as a remote | | Not started |
| 4. Mobile | Web UI installed as a phone remote (PWA); native app only if needed | **D:** the web UI works as a phone remote on Android and iOS | Not started |

Numbered requirements are in [requirements.md](requirements.md).

## Constraints

- One developer, not fluent in Rust, relying on Claude Code and other AI tools. The developer
  reviews specs and diffs; writing Rust unaided is not required.
- Plans are stress-tested with models from several providers before being committed to.
- Paid service accounts cannot be used in CI, so tests run offline against recorded,
  redacted responses.
- David's main machine runs Windows; the code must build and run there.
- Code ported from qobine or streamrip is GPL-3.0, so Audyne is GPL-3.0-or-later.

## Top risks

| Risk | Impact | Mitigation |
|---|---|---|
| Qobuz changes its stream route again | Downloads stop | Two routes with automatic fallback; fixtures of both; route recorded per download |
| Account restriction for automated downloading | Loss of a paid account | Low default concurrency, request pacing, never share credentials or the tool |
| `lofty` cannot reproduce today's tags | Tag regressions | Gate B compares tags against files the current tool produced |
| AI tools stall on Rust compiler errors | Slow progress | Small crates, simple concurrency, strict CI, Gate B fallback to TypeScript |
| Unofficial APIs change without notice | Frequent fixes | Lenient response parsing; recorded-response tests; small plugin crates |

## How work happens

- Specs first for features: a short design doc (requirements, interface, acceptance criteria)
  in `docs/design/`, reviewed before the code. Tests first where they are cheap and valuable:
  parsing, signing, decryption, the plugin contract.
- Decisions that are hard to undo get an [ADR](adr/).
- One short-lived branch and pull request per piece of work; `main` stays known-good
  ([ADR 0005](adr/0005-main-known-good-branch-per-change.md), [CONTRIBUTING.md](../CONTRIBUTING.md)).
