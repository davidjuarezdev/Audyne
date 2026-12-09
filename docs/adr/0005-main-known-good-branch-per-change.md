# 0005. `main` stays known-good; one short-lived branch and pull request per piece of work

- Status: Accepted (proposed 2026-12-05, followed since PR #2; backfilled 2026-12-07)
- Date: 2026-12-05
- Requirements: R-80
- Related: [CONTRIBUTING.md](../../CONTRIBUTING.md)

## Context

One developer, learning git, working mostly through AI coding tools that run in several
places (cloud sessions, a local Windows machine via Remote Control). Several pieces of work
can be in flight at once (for example the docs and CI work alongside the plugin contract
in PR #4). AI-written changes need a review point before they land.

## Options considered

1. **Commit straight to `main`.** No ceremony, but a broken change breaks everything, and
   there is no review point for AI-written code.
2. **Git Flow** (a long-lived `develop` branch plus feature, release and hotfix branches).
   Built for teams shipping versioned releases; too much ceremony for one person.
3. **Trunk-based with short-lived branches.** `main` always builds and passes CI. Each
   piece of work gets its own branch, opened as a pull request, reviewed, merged and
   deleted.

## Decision

We will keep `main` known-good. Every piece of work gets one short-lived branch and one
pull request against `main`. There is no long-lived development branch.

## Consequences

- Every change has a review point: the PR diff, CI results and the AI review workflow.
- Two open PRs that touch the same file can conflict; keep PRs small and merge them soon.
- CI must pass before merging (R-80). Recommended: protect `main` in the repository
  settings so GitHub enforces this (steps in CONTRIBUTING.md). That is a setting David
  turns on himself.
- Recommended: turn on "Automatically delete head branches" so merged branches disappear
  from GitHub; local copies are deleted by hand.
