# Audyne

[![CI](https://github.com/davidjuarezdev/Audyne/actions/workflows/ci.yml/badge.svg)](https://github.com/davidjuarezdev/Audyne/actions/workflows/ci.yml)

A personal music downloader: a Rust core with one plugin per streaming service, and
TypeScript user interfaces. It starts as a command-line tool and is planned to grow into a
home server with a web UI (also used as a phone remote), a desktop app and a browser
extension. Qobuz is the first service.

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

Next is Phase 1, the command-line MVP for Qobuz. The roadmap, its gates and the work are
tracked in the project's Jira and Confluence (see [Documentation](#documentation)).

## Repository layout

| Path | What it holds |
|---|---|
| [`docs/`](docs/) | Decision records (ADRs) and design docs |
| [`probes/qobuz-probe/`](probes/qobuz-probe) | Phase 0 throwaway probe of Qobuz's stream routes |
| [`crates/`](crates/) | The Rust workspace: the plugin contract and the Qobuz plugin (being built); the core next |
| [`.github/workflows/`](.github/workflows) | CI and the Claude Code review workflows |

## Building

You need Rust (stable). On Windows you also need the MSVC Build Tools.

```powershell
cargo build                 # the workspace
cargo test
```

The probe is a separate project; see its [README](probes/qobuz-probe/README.md) for how to
run it.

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
