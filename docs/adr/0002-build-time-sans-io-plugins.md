# 0002. Service plugins are build-time Rust crates that do no I/O; WebAssembly plugins are deferred

- Status: Accepted (backfilled 2026-12-07; decided 2026-11-11). Amended by
  [0006](0006-injected-http-client.md) (accepted 2026-12-09): plugins make API calls through a
  host-injected `HttpClient` instead of strict sans-IO state machines. The rest stands.
- Date: 2026-11-11
- Requirements: R-60, R-61, R-62, R-81
- Related: [Architecture plan](https://claude.ai/artifact/3iHkWZ5RVhgoePEcJzjmCF), "Plugin model" section

## Context

Each streaming service (Qobuz, then Tidal, Deezer, SoundCloud) must be a separate plugin,
and the same plugin must work in every host: CLI, server, desktop app. The services'
unofficial APIs break often: Tidal changed credentials, endpoint and manifest format within
one year, and Qobuz moved its web player to an encrypted, segmented stream in 2026.

In the streamrip fork, each service client did its own networking, so rate limiting and
retries were reimplemented per service.

Two separate questions: **what a plugin may do** (the contract) and **how plugins are
loaded** (the mechanism).

## Options considered

Contract:

1. **Sans-IO.** A plugin builds requests and parses responses; the host performs all
   network and file I/O. Rate limiting, retries, proxies and logging live in one place,
   and plugins are testable offline against recorded responses.
2. **Plugins do their own I/O.** Simplest to write, but repeats the fork's problems.

Loading:

1. **Build-time crates**, one per service behind a `Service` trait, selected with Cargo
   features. Simplest for a developer and for AI tools. A fix needs a new app build.
2. **WebAssembly plugins** (component model via wasmtime, or Extism). Sandboxed and
   hot-updatable, but more moving parts, interface definitions to maintain, and iOS needs
   an interpreter (wasmtime's Pulley is Tier 2; `aarch64-apple-ios` is Tier 3).
3. **External process** speaking JSON over stdin/stdout. Desktop and server only; useful as
   a side path for Python code such as RYM enrichment.

## Decision

We will design the plugin contract first, with plugins that never open a socket or file
themselves. We will load plugins as build-time Rust crates. WebAssembly plugins are
deferred; an external-process sidecar stays available for Python-only features.

## Consequences

- For a personal tool, a broken service is fixed by rebuilding and reinstalling on your
  own machines, and the phone is a remote that never runs plugins. Revisit WebAssembly only
  if reinstalling becomes a real chore.
- Decryption is a pure bytes-in, bytes-out step owned by the plugin, so a service's new
  encryption trick never needs a core change.
- Credentials are stored by the host in the OS keychain (R-31), never by the plugin.
- Plugins declare capabilities (search, favorites, hi-res, lyrics) so each UI can adapt.
- How strictly "no I/O" applies to API calls is settled by
  [0006](0006-injected-http-client.md): API calls go through the host's `HttpClient`;
  plugins still never open a socket or file, and never fetch media bytes.
