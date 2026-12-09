# 0001. Use Rust for the core and plugins, TypeScript for every UI

- Status: Accepted (backfilled 2026-12-07; decided 2026-11-11). Revisit at Gate B.
- Date: 2026-11-11
- Requirements: R-56, R-57, R-80, R-82, R-83
- Related: [Architecture plan](https://claude.ai/artifact/3iHkWZ5RVhgoePEcJzjmCF), "Language decision" section

## Context

Audyne replaces a Python tool (a fork of streamrip) with a new codebase whose end state
runs as a CLI, a home server, desktop apps, a browser extension and a phone remote.
Python cannot run in a browser extension and has only niche mobile options, so the real
choice was a Rust core or TypeScript everywhere. Every UI will be TypeScript either way,
because extensions and Tauri apps use web technology.

The only developer is not fluent in Rust or Python and relies on AI coding tools, so the
language also has to catch mistakes the developer cannot spot in review.

## Options considered

1. **Rust core and plugins, TypeScript UIs.** Tauri 2 desktop apps are Rust, so the core is
   the app backend with no translation layer. `lofty` covers detailed tag writing. One
   binary runs in the CLI, server and desktop app. The compiler and clippy reject a large
   class of AI mistakes: three of the four defects found in the fork would have been
   compile or exhaustiveness errors. Risk: AI tools looping on borrow-checker or async
   lifetime errors the developer cannot untangle.
2. **TypeScript everywhere.** One language, AI tools strongest in it, native to
   extensions. Costs: weak tag-writing libraries, runtime errors types miss, Electron's
   weight, a CLI that ships a runtime.
3. **Go.** Good single binaries, but weak tagging and a weaker mobile and extension story.
4. **Rust core called from Python (PyO3).** Rejected: the CPU-heavy work is already in C.

## Decision

We will write the core and every plugin in Rust, and every user interface in TypeScript.
TypeScript types for the UIs are generated from the Rust models.

## Consequences

- Rust does not make downloads faster (they are network-bound) and does not prevent
  logic races; it buys correctness checks and one codebase across hosts.
- Guardrails for AI work: small crates with narrow interfaces, simple concurrency
  (channels and worker tasks), strict CI from day one (R-80), and tests
  against recorded responses.
- **Revisit at Gate B** (after the CLI MVP): if `lofty` cannot match today's tags, or AI
  tools keep stalling on the compiler, switch the core to TypeScript and keep the same
  plugin contract, repository layout and fixtures.
- Evidence so far: the Phase 0 probe (PR #2) was written in Rust with AI tools and runs on
  David's Windows machine.
