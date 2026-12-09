# Architecture decision records

An ADR is a short note that records one decision: the situation, the options, what was
chosen, and what follows from it. When someone (you, or an AI tool months from now) asks
"why is it built this way?", the answer is here.

## When to write one

Write an ADR when a choice is hard to undo or shapes later work: a language, a crate that
everything depends on, the plugin contract, a storage format, a workflow rule. Small,
local choices belong in code comments or the PR description instead.

## How

1. Copy [`0000-template.md`](0000-template.md) to the next free number, for example
   `0007-tag-writing-library.md`.
2. Fill it in with status **Proposed**, and open it in the same PR as the work it
   describes (or on its own, if the decision comes first).
3. When you merge the PR, the status becomes **Accepted** with the date.
4. Never rewrite an accepted ADR to change the decision. Write a new one that
   supersedes it, and set the old one's status to **Superseded by NNNN**. Fixing typos
   or adding links is fine.

Statuses: Proposed · Accepted · Rejected · Deprecated · Superseded by NNNN.

## Index

| ADR | Decision | Status |
|---|---|---|
| [0001](0001-rust-core-typescript-uis.md) | Rust for the core and plugins, TypeScript for every UI | Accepted, revisit at Gate B |
| [0002](0002-build-time-sans-io-plugins.md) | Service plugins are build-time Rust crates that do no I/O; WebAssembly plugins deferred | Accepted, amended by 0006 |
| [0003](0003-qobuz-first.md) | Qobuz is the first service | Accepted |
| [0004](0004-qobuz-legacy-first-qbz1-fallback.md) | Qobuz downloads try legacy `getFileUrl` first, then qbz-1 automatically | Accepted |
| [0005](0005-main-known-good-branch-per-change.md) | `main` stays known-good; one short-lived branch and PR per piece of work | Accepted |
| [0006](0006-injected-http-client.md) | Plugins call service APIs through an `HttpClient` the host injects | Accepted (PR #4) |
| [0007](0007-pm-docs-in-confluence-work-in-jira.md) | Work is tracked in Jira; project-management docs live in Confluence | Accepted (PR #7) |

Every decision here is open to challenge. Plans are stress-tested with models from other
providers before they are committed to, and an ADR is the right place to record the outcome.
