# Changelog

Notable changes to Audyne, newest first. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). There are no releases yet, so
everything is under **Unreleased**, grouped by the date its pull request merged.

How to add an entry: in the same pull request as the change, add one line under
**Unreleased** in the right group (Added, Changed, Fixed, Removed, Security), with the PR
number. Write it for a reader who wants to know what changed, not how.

## [Unreleased]

### Added
- `AGENTS.md`: the repository's rules for AI coding agents in one short file that Claude
  Code, Codex and the review bots read, with the commands CI runs and links to
  CONTRIBUTING and the design docs. (#22)
- The `audyne` command line: `audyne download <Qobuz track link>` signs in (in the browser,
  or with email and password), looks the track up and saves it as
  `Artist - Title (Version)` with the served format's extension (`.flac` on a lossless
  plan), plain file first and the encrypted stream as the
  fallback. A link from another site, a broken link or an album link gets a clear message.
  Tested end to end against recorded Qobuz responses with a small real FLAC, which the tests
  decode start to finish. (#19)
- Qobuz download routes: the plain file (`getFileUrl`, signed with the web player's region
  secrets) first, the encrypted qbz-1 stream second, each reporting the quality Qobuz really
  serves (read from the file's bit depth and sample rate, or from its format when Qobuz
  leaves those out). Tested against the recorded responses, including whole downloads through the
  runner that fall back to qbz-1 when getFileUrl is refused or its link has expired. (#14)
- Downloads are saved atomically: the bytes go to `<name>.part`, which is renamed to the
  final name only once the whole track has arrived and decrypted. A download that fails or
  is interrupted leaves no file under the final name, and a file already there is replaced
  only by a complete one. Two downloads of the same track at once can't mix their bytes,
  and a finished download also reports the routes that failed before the one that served.
  (#18)
- The download runner (`crates/engine`): it tries each route in order, fetches the file or
  its segments, feeds them through the decryptor and writes the result, falling back to the
  next route only when another route could help. Sign-in, rights, rate limits and network
  errors stop the download; bytes from a failed route are thrown away first. Its HTTP
  client sends at most 2 requests at a time per service and keeps URLs out of error
  messages. Tested offline, the client against a server on the test machine. (#16)
- qbz-1 decryption: Qobuz's encrypted segments are turned back into the original FLAC. The
  decryptor refuses a skipped or repeated segment index, a segment with the wrong structure
  or a length other than the init segment promised, and a stream that ends before every
  promised segment, instead of writing a file that cuts out. Tested with streams the tests
  encrypt themselves. (#12)
- Qobuz sign-in: browser (OAuth) first, email and password as the fallback; the session
  checks the token, reports the account's plan and looks up tracks and albums. Qobuz links
  are recognised. Tested offline with a fake HTTP client. (#11)
- Lenient parsers for the Qobuz responses the plugin needs (track and album metadata,
  `getFileUrl`, `session/start`, `file/url`, error bodies): unknown or missing optional
  fields never stop a parse, and a missing required field is reported by name. (#10)
- Qobuz plugin crate (`crates/qobuz`), with redacted Qobuz API responses as test
  fixtures and a test that fails if any fixture holds a token, signature, session id or
  key. The probe now also records a track lookup. (#9)
- Service plugin contract: the `plugin-api` crate (traits, download plans, route
  fallback, redacted secrets) and `docs/design/plugin-contract.md`. (#4)
- Project docs: charter, numbered requirements, decision records (ADRs 0001 to 0006),
  README, this changelog and a contributing guide. (#5)
- CI workflow: build, tests, `cargo fmt`, `cargo clippy` and `cargo audit` on every pull
  request and push to `main`, on Linux and Windows; weekly audit. (#5)

### Changed
- Docs are kept current with the code. Each PR updates the docs it makes out of date or
  says under **Docs** in its description that none are affected (CONTRIBUTING rule 7, with
  a map of which doc covers what, and a new pull request template); Claude's automatic
  review checks this and adds a **Docs** line to its summary; and closing a sprint now
  includes checking the Confluence pages. A sweep fixed what was out of date: the README
  now says Rust for the core is reviewed at Gate B, both design docs say they were
  accepted, the probe README says the probe is kept to record fixtures, and CONTRIBUTING's
  notes on Codex, the CI commands and the repository settings match what happens. (#23)
- CONTRIBUTING says a PR merges only when all six reviewers (CI, CodeQL, Claude's review,
  Greptile, Codex, CodeRabbit) have finished on its newest commit, or David has decided to
  go ahead without one, and how to check each and ask it again. Lint and Test must still
  pass, and an unrelated `Audit` failure is still allowed. (#20)
- CONTRIBUTING says what a merge commit's text should be: the PR title with its number as
  the message, kept current as the PR changes, and a short description of the final PR
  that its author gives when it is ready to merge. (#17)
- Work is tracked in Jira and the charter and requirements moved to Confluence; ADR 0007
  records the split, and CONTRIBUTING describes the Jira workflow and issue-key convention.
  (#7)
- CONTRIBUTING says how to name Jira issues in PR text: type, linked key and short name
  on first mention, such as "Story AUD-31 (Qobuz sign-in)". (#15)
- CONTRIBUTING describes the Jira **In Review** status: an issue moves there when its PR
  is ready for review. (#8)
- ADR 0006 (plugins call APIs through a host-injected `HttpClient`) accepted with PR #4;
  ADR 0002 amended to match. (#5)

### Fixed
- Claude's automatic PR review now reviews the newest commit on every push to a PR that is
  open for review, and names the commit in its comment. Before, it stopped once it had
  commented on a PR, and its "No issues found" comments came from runs that skipped the
  review plugin's review agents. The `claude-review` check now fails if no review of the
  commit was posted, and CONTRIBUTING's reviewer table says how to read it. (#21)

### Security
- qobuz-probe: update `serde_json` 1.0.154 to 1.0.157 for RUSTSEC-2026-0649 and
  RUSTSEC-2026-0650. (#5)

## 2026-12-05

### Added
- Claude Code GitHub workflows: `@claude` assistant and automatic PR review. (#3)
- Phase 0 Qobuz stream probe (`probes/qobuz-probe`): tests both stream routes, saves
  redacted fixtures, and can download a full track through qbz-1. (#2)

## 2026-11-02

### Removed
- An unrelated "VaultDraft" project, reverted to leave the repository empty. (#1)
