# 0006. Plugins call service APIs through an `HttpClient` the host injects

- Status: **Proposed** (2026-12-07, in [PR #4](https://github.com/davidjuarezdev/Audyne/pull/4))
- Date: 2026-12-07
- Requirements: R-60, R-61, R-81
- Related: amends [0002](0002-build-time-sans-io-plugins.md); design doc
  `docs/design/plugin-contract.md` and crate `crates/plugin-api`, both added by PR #4

## Context

[0002](0002-build-time-sans-io-plugins.md) says plugins are "sans-IO": a plugin returns a
request, waits to be handed the response, and continues. Done strictly, every multi-step
flow becomes a hand-written state machine.

Qobuz's flows are multi-step: scrape the web player bundle, try each region secret, start
a streaming session, then call `file/url`. Hand-written state machines for each are exactly
the kind of code that sends AI tools into long compiler loops, which is the main risk
named in [0001](0001-rust-core-typescript-uis.md).

## Options considered

1. **Strict sans-IO state machines.** Pure and fully host-driven, but verbose and hard for
   AI tools and for a reader new to Rust.
2. **Plugins own an HTTP client.** Plain code, but rate limiting, retries, proxies and
   logging scatter across plugins again, and tests need a network or a mock server.
3. **Host injects an `HttpClient` trait.** Plugin code reads top to bottom with `.await`,
   and every API call still goes through the host's client.

## Decision (proposed)

We will pass plugins an `HttpClient` trait object owned by the host. Plugins make API
calls only through it. Everything else from 0002 stays:

- Plugins never open a socket or a file themselves.
- Media bytes are never fetched by the plugin: a download plan describes them, and the
  host fetches them.
- Decryption stays pure (bytes in, bytes out).
- Tests stay offline: a fake `HttpClient` replays recorded responses.
- The host, not the plugin, runs the route fallback loop of
  [0004](0004-qobuz-legacy-first-qbz1-fallback.md), because some failures (a 403 on the
  file URL, a segment that fails to decrypt) only show up during the download.

## Consequences

- Simpler plugin code; the contract is less "pure" than the plan's wording.
- The host keeps one place for rate limiting, retries, proxies and logging.
- This is a deliberate change from the plan, and worth stress-testing with other models
  before PR #4 merges.
- When PR #4 merges, set this ADR to Accepted (or Rejected, with the reason) and update
  the status line of 0002.
