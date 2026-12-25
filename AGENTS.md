# AGENTS.md

Instructions for AI coding agents (Claude Code, Codex and others) working in this
repository. It is the short version of the rules, aimed at the mistakes an agent is most
likely to make. The full workflow is in [CONTRIBUTING.md](CONTRIBUTING.md). If this file and
CONTRIBUTING disagree, CONTRIBUTING wins, and this file gets fixed.

## What Audyne is

A personal music downloader: a Rust core with one plugin per streaming service, and
TypeScript user interfaces later. Rust for the core is reviewed at Gate B, after the
command-line MVP ([ADR 0001](docs/adr/0001-rust-core-typescript-uis.md)). Qobuz is the
first service. Phase 1, the command-line MVP, is under way. Audyne is for its owner's own
use: it is not published to any store or distributed. The [README](README.md) has the
status and how to use the CLI.

## Where things are

| Path | What it holds |
|---|---|
| `crates/plugin-api` | The service plugin contract: traits, download plans, route fallback, the `Secret` type. Spec: [docs/design/plugin-contract.md](docs/design/plugin-contract.md) |
| `crates/qobuz` | The Qobuz plugin: sign-in, request signing, response parsers, download routes, qbz-1 decryption |
| `crates/engine` | The host side: HTTP client, download runner, file sink. Spec: [docs/design/download-runner.md](docs/design/download-runner.md) |
| `crates/cli` | The `audyne` command line |
| `probes/qobuz-probe` | The Phase 0 probe: a separate Cargo project, outside the workspace on purpose |
| `docs/adr`, `docs/design` | Decision records (why it is built this way) and feature specs |
| `.github` | CI and the Claude workflows (`workflows/`), and the pull request template |

The charter and the numbered requirements (R-xx) live in the project's Confluence space,
and work is tracked in Jira. Both need a login
([ADR 0007](docs/adr/0007-pm-docs-in-confluence-work-in-jira.md)). If you can't open them,
ask instead of guessing an R-ID or an issue key.

## Build, test, lint

Rust stable, edition 2024. Run these from the repository root before you commit. They are
what CI runs, and Lint and Test must pass before a merge:

```sh
cargo fmt --all                                    # CI checks this with --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo audit                                        # once: cargo install cargo-audit
```

The probe is checked the same way from `probes/qobuz-probe`. CI tests on Linux and
Windows, so keep paths and file names portable. A new standalone Cargo project needs an
entry in each job's matrix in [`.github/workflows/ci.yml`](.github/workflows/ci.yml).

## Rules that are easy to get wrong

**Secrets and Qobuz data**

- Never commit a secret: tokens, passwords, cookies, session IDs, keys, request
  signatures, the app secrets read from Qobuz's web player, or unredacted API responses.
  Hold secrets in `audyne_plugin_api::Secret`, which prints as `<redacted>`, and keep them
  and signed URLs out of logs and error messages.
- Tests never call Qobuz or any other live service. Use the redacted recordings in
  [`crates/qobuz/tests/fixtures`](crates/qobuz/tests/fixtures/README.md) and the fake
  `HttpClient` in `crates/qobuz/tests/common`. Recordings come from the probe, which
  redacts as it records; hand-written ones are named `synthetic-*`.
- If the `fixtures` test flags a file, fix the probe's redaction and record again. Never
  weaken the test or edit values by hand to make it pass.
- Don't run the probe or the CLI against the real Qobuz unless the owner asks: they sign
  in with the owner's account.
- No real audio in the repository. The only audio file is the made-up tone in
  `crates/cli/tests/fixtures`.

**Code**

- Plugins never open a socket or a file. They make API calls through the `HttpClient` the
  host passes in, and the host fetches media and runs the route fallback
  ([ADR 0006](docs/adr/0006-injected-http-client.md)).
- Features start with a short spec in `docs/design/`. A decision that is hard to undo gets
  an ADR ([how](docs/adr/README.md)), which starts as Proposed. Never rewrite an accepted
  ADR: supersede it with a new one.
- Write the tests first for parsing, request signing, decryption and the plugin contract.
- Code ported from qobine or streamrip keeps a comment naming its source. The project is
  GPL-3.0-or-later.
- If a PR changes what Audyne does, add one line to [CHANGELOG.md](CHANGELOG.md) under
  **Unreleased**.
- Docs change in the same PR as the code. Update every doc your change makes out of date
  (README, this file, CONTRIBUTING, a design doc's interface or status, a fixture or probe
  README), or write `None affected` under **Docs** in the PR description. The map of which
  doc covers what is in [Keep the docs current](CONTRIBUTING.md#keep-the-docs-current).
  Pages in Confluence can't change in a PR: name the one that needs an update under
  **Docs**.

**Git, Jira and pull requests**

- Never commit or push to `main`. One Jira issue = one branch = one pull request. Every
  PR has an issue, even a one-line fix. New work found along the way becomes a new issue,
  not part of the current PR.
- The Jira key comes first in PR titles and commit messages: `AUD-12: Decrypt qbz-1
  segments` for a PR, `AUD-12 Check the segment index` for a commit (imperative, under
  about 70 characters). Name branches after the issue too (`AUD-12-qbz1-decrypt`) unless
  your tool picks the branch name.
- Keep the PR title current, because it becomes the merge commit's message. When the PR is
  ready, give a two- or three-line description to paste into the merge
  ([how](CONTRIBUTING.md#the-merge-commits-text)).
- In PR descriptions, PR comments and review replies, the first mention of an issue gives
  its type, linked key and short name, such as
  `Story [AUD-31](https://davidjuarez.atlassian.net/browse/AUD-31) (Qobuz sign-in)`.
- Reply to every review comment before you resolve it: say what you changed (with the
  commit) or why you didn't. Never resolve a thread silently. A finding that has no thread
  gets its answer in a PR comment.
- A PR is clear to merge when Lint and Test pass and every reviewer (CI, CodeQL, Claude's
  review, Greptile, Codex, CodeRabbit) has finished on its newest commit. A reviewer that
  failed, declined or never started holds the merge until it is retried and finishes, or
  until the owner decides to merge without it; that decision never covers Lint and Test.
  No comments doesn't mean reviewed: see
  [Check that every reviewer finished](CONTRIBUTING.md#check-that-every-reviewer-finished).
- Don't merge PRs or change repository settings: the owner does both by hand.

**Writing**

- The repository is public. Keep personal details out of code, docs, commits and PR text.
- Write docs and PR text in plain words for a reader who is new to Rust and git, and say
  why as well as what.

## About this file

This is the one instruction file for every agent. Claude Code reads `AGENTS.md` only when
there is no `CLAUDE.md` or `CLAUDE.local.md` in the folder it starts in or any folder
above it, so don't add one. If one is ever needed, it should hold the single line
`@AGENTS.md`, which imports this file.

On a pull request, the Claude workflows on GitHub follow the copy of this file on `main`,
not the pull request's copy, so a change to it takes effect once it merges.
