# Audyne

[![CI](https://github.com/davidjuarezdev/Audyne/actions/workflows/ci.yml/badge.svg)](https://github.com/davidjuarezdev/Audyne/actions/workflows/ci.yml)

A personal music downloader: a Rust core with one plugin per streaming service. It starts
as a command-line tool and is planned to grow into a home server with a web UI (also used
as a phone remote), a desktop app and a browser extension, whose user interfaces will be
written in TypeScript. Qobuz is the first service.

Rust for the core is checked again at Gate B, at the end of the command-line MVP: if the
Rust tagging library (`lofty`) can't write the tags today's tool writes, or AI tools keep
stalling on Rust, the core moves to TypeScript and keeps the same plugin contract and test
fixtures ([ADR 0001](docs/adr/0001-rust-core-typescript-uis.md)).

**Personal use only.** Audyne runs on its owner's devices with his own service accounts. It is
not published to any store and not distributed.

## Status

Phase 0 (research) is done:

- The Qobuz stream probe ([`probes/qobuz-probe`](probes/qobuz-probe)) proved both download
  routes on a real account, including a full 24-bit/192 kHz track through the encrypted
  qbz-1 stream.
- The service plugin contract ([`crates/plugin-api`](crates/plugin-api), design in
  [`docs/design/plugin-contract.md`](docs/design/plugin-contract.md)) merged in
  [PR #4](https://github.com/davidjuarezdev/Audyne/pull/4).

Phase 1, the command-line MVP for Qobuz, is under way: `audyne download` saves one track
from its link (see [Using the command line](#using-the-command-line)). It is tested against
recorded Qobuz responses; the live check waits for a Qobuz subscription. Phase 1 ends at
Gate B, the go/no-go review described above. The roadmap, its gates and the work are
tracked in the project's Jira and Confluence (see [Documentation](#documentation)).

## Repository layout

| Path | What it holds |
|---|---|
| [`docs/`](docs/) | Decision records (ADRs) and design docs |
| [`probes/qobuz-probe/`](probes/qobuz-probe) | The Phase 0 probe of Qobuz's stream routes, kept to record test fixtures |
| [`crates/`](crates/) | The Rust workspace: the plugin contract, the Qobuz plugin, the engine (HTTP client, download runner, file sink) and the CLI |
| [`.github/`](.github) | CI and the Claude Code workflows, and the pull request template |

## Building

You need Rust (stable). On Windows you also need the MSVC Build Tools.

```powershell
cargo build                 # the workspace
cargo test
```

The probe is a separate project; see its [README](probes/qobuz-probe/README.md) for how to
run it.

## Using the command line

Download one track from its Qobuz link, in the best quality your account allows (FLAC on a
lossless plan):

```powershell
cargo run --release -p audyne-cli -- download https://open.qobuz.com/track/123456789
```

- `--out <folder>` saves somewhere other than the current folder (created if missing). The
  file is named `Artist - Title (Version)` with the extension of the format Qobuz served,
  such as `.flac`.
- Sign-in opens qobuz.com in your browser by default. `--login password` uses email and
  password instead: `--email` or `QOBUZ_EMAIL` for the email, `QOBUZ_PASSWORD` for the
  password, or you are asked for whatever is missing.
- You sign in on every run for now; keeping the sign-in in the system keychain comes later.
- A download that fails or is interrupted leaves no file behind under the track's name.

## Documentation

- [Decision records](docs/adr/): why the project is built the way it is
- [Design docs](docs/design/): specs for features and contracts
- [Contributing](CONTRIBUTING.md): the git workflow, CI, and how to propose a change
- [Changelog](CHANGELOG.md)
- [Architecture plan](https://claude.ai/artifact/3iHkWZ5RVhgoePEcJzjmCF) (a candidate plan,
  not the source of truth)

The charter and the numbered requirements (R-xx) that ADRs and specs cite live in the
owner's Confluence space, and work is tracked in Jira; both need a login
([ADR 0007](docs/adr/0007-pm-docs-in-confluence-work-in-jira.md)).

## License

Code ported from qobine and streamrip is GPL-3.0, so Audyne is GPL-3.0-or-later (declared in
each crate's `Cargo.toml`).
