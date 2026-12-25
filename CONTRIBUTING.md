# Contributing to Audyne

Audyne has one developer, working mostly through AI coding tools. This guide is the
checklist for every change, whoever (or whatever) writes it. The reasoning behind the
workflow is in [ADR 0005](docs/adr/0005-main-known-good-branch-per-change.md).

## The rules in one minute

1. **`main` is always known-good.** It builds, its tests pass, and CI is green. Nobody
   commits to it directly.
2. **One piece of work = one Jira issue = one branch = one pull request (PR).** Branches
   are short-lived: hours or days, not weeks. The issue key (for example `AUD-12`) starts
   the PR title (see [Tracking work in Jira](#tracking-work-in-jira)).
3. **CI must pass before you merge.** The one exception is a failing `cargo audit` caused
   by a newly published advisory for a dependency this PR did not touch: that gets its own
   fix PR instead of blocking unrelated work (R-80). If this PR added or updated the
   flagged dependency, fix it here. See [CI](#ci) below.
4. **Every reviewer must finish before you merge.** CI, CodeQL, Claude's review, Greptile,
   Codex and CodeRabbit each review the PR. A reviewer that failed, declined or never
   started holds the merge until it is retried and finishes, or until David decides to
   merge without it (see [Check that every reviewer finished](#check-that-every-reviewer-finished)).
   David's go-ahead does not cover the `Lint` and `Test` checks, which must pass (rule 3),
   and the unrelated `Audit` failure that rule 3 allows needs no go-ahead.
5. **Never commit secrets:** tokens, passwords, cookies, session IDs, keys, or unredacted
   API responses. If one slips in, change the password or revoke the token first, then
   clean up.
6. **Big decisions get an ADR** ([docs/adr](docs/adr/)); **features get a short spec first**
   (see [Spec first](#spec-first-for-features)).
7. **Docs change with the code.** A PR updates every doc its change makes out of date, in
   the same PR, or says under **Docs** in its description that none are affected (see
   [Keep the docs current](#keep-the-docs-current)).

## Words you will see

| Word | Meaning |
|---|---|
| Repository (repo) | The project folder plus its full history. There is a copy on GitHub ("remote", called `origin`) and one on your PC ("local"). |
| Commit | A saved snapshot of changes, with a message saying what changed. |
| Branch | A named line of commits. `main` is the main one; each piece of work gets its own. |
| Fetch | Download new commits and branches from GitHub, without changing your files. |
| Pull | Fetch, then bring the new commits into the branch you are on. |
| Push | Upload your branch's new commits to GitHub. |
| Switch (checkout) | Change which branch your files show. |
| Pull request (PR) | A request on GitHub to merge a branch into `main`. It shows the diff, CI results and review comments. |
| Merge | Bring a branch's commits into `main`. |
| Issue (work item) | One piece of work in Jira, with a key such as `AUD-12`. Types: Epic, Story, Task, Bug. |
| Epic | A large piece of work made of several stories, for example "Qobuz plugin". |
| Story | A piece of work that delivers something you can see, usually one requirement (R-xx). |
| Sprint | A fixed two-week period with a chosen set of issues and a goal. |
| Release (version) | A phase of the roadmap, for example "Phase 1 - CLI MVP". Issues name it as their fix version. |

## The workflow, step by step

The commands are for PowerShell in `D:\projects\audyne`. The GitKraken steps do the same
thing with clicks. Use whichever you like; they work on the same repository.

### 1. Start from an up-to-date `main`

```powershell
git switch main
git pull
```

GitKraken: double-click `main` under **LOCAL** in the left panel, then click **Pull** in
the toolbar.

### 2. Create a branch for the work

Name it after the Jira issue: the key, then a few words in lowercase with dashes, for
example `AUD-9-album-download`. The key in the name links the branch to the issue.
(Branches made by Claude start with `claude/` and cannot carry the key, which is why the
PR title must.)

```powershell
git switch -c AUD-9-album-download
```

GitKraken: click **Branch** in the toolbar, type the name, press Enter. GitKraken switches
to the new branch.

### 3. Make changes and commit them

Commit small, working steps. The message's first line starts with the Jira key, then says
what the commit does, in the imperative ("Add album download", not "Added..."), under about
70 characters. Mention requirement IDs where it helps ("AUD-9 Add album download (R-11)").

```powershell
git status                     # what changed
git add .                      # stage everything shown
git commit -m "AUD-9 Add album download (R-11)"
```

GitKraken: the right-hand panel lists changed files. Click **Stage all changes**, type the
summary in the box at the bottom, click **Commit changes**.

Before committing Rust code, run the same checks as CI (see [CI](#ci)).

### 4. Push the branch to GitHub

```powershell
git push -u origin AUD-9-album-download   # the first time; later just: git push
```

GitKraken: click **Push** in the toolbar. The first time, it asks which remote; accept
`origin`.

### 5. Open a pull request

On GitHub, a yellow banner offers **Compare & pull request** for a branch you just pushed.
Click it, check that the base is `main`, start the title with the Jira key
(`AUD-9: Download Qobuz albums`), write what the PR does and why, list the requirement IDs
it implements, and click **Create pull request**. GitHub fills the description with the
repository's template: fill in each heading, including **Docs** (the docs this PR updated,
or "None affected" and why; see [Keep the docs current](#keep-the-docs-current)). In the
description, name Jira issues the way [Naming issues in PR text](#naming-issues-in-pr-text)
shows. Open it as a **draft** if it is not ready for review yet.

GitKraken: in the left panel, hover **PULL REQUESTS** and click **+**.

When the PR is ready for review (opened normally, or a draft you have marked **Ready for
review**), move its Jira issue to **In Review**. While it is a draft, the issue stays in
In Progress.

### 6. Review, and wait for CI and the reviewers

- Read the **Files changed** tab. You do not need to understand every line of Rust; check
  that the change does what the spec says, and ask the AI "why" about anything surprising.
- Wait for the checks at the bottom of the **Conversation** tab to go green. If one fails,
  click **Details** to see why, fix it on the same branch, commit and push again. The PR
  updates by itself. A red `Audit` check is the one exception in rule 3: read why it
  failed, and if the flagged crate is not one this PR changed, merge anyway and fix the
  advisory in its own PR. A reviewer's check that still fails after a retry, such as
  `Analyze (rust)`, follows rule 4.
- Review bots also comment on the PR. Treat their comments as suggestions: fix what is
  right, and say why when you don't.

#### Check that every reviewer finished

Six reviewers look at every PR. Each one reports somewhere different, and a reviewer can
fail or never start without anything turning red, so check each one by name:

| Reviewer | Where its result shows | How to ask it again |
|---|---|---|
| CI | The `Lint (...)`, `Test (...)` and `Audit (...)` checks (an unrelated `Audit` failure is allowed, per rule 3) | Push a fix, or open the check's **Details** and click **Re-run jobs** |
| CodeQL | The `CodeQL` and `Analyze (...)` checks | Open the `Analyze` check's **Details** and click **Re-run jobs** |
| Claude's review | A **Claude code review** comment from `claude[bot]` that names the commit it reviewed, and the `claude-review` check on that commit, which turns green only once that comment is posted. Or its reply when asked with `@claude`, which also names the commit | Re-run the newest commit's red `claude-review` check (**Details**, then **Re-run jobs**), except on a PR that changes the review workflow (see below), or comment `@claude Please review this PR at its newest commit` |
| Greptile | The section it writes at the end of the PR description: a confidence score, a summary and the last commit it reviewed. Read it, not just the `Greptile Review` check, which stays green when Greptile declines | Comment `@greptileai` |
| Codex | A **Codex Review Summary** comment, or a **Codex Review** with suggestions, naming the commit it reviewed | Comment `@codex review` |
| CodeRabbit | The `CodeRabbit` check and its summary comment | Comment `@coderabbitai review` |

A green check on a later push is not proof of a review. Greptile reviews a PR once on
its own, when it is opened for review or marked **Ready for review**, and does not run on
later pushes. Claude's review is the one whose check you can trust: the `claude-review`
check reviews the newest commit on every push to a PR that isn't a draft, its **Claude
code review** comment names that commit, and the check is red when no review of it was
posted. It is also red on a PR that changes `.github/workflows/claude-code-review.yml`,
because the action only runs a review workflow that matches the copy on `main`: ask with
`@claude` instead. If commits after a reviewer's last review change the PR, ask it again
as the table shows.

Codex also starts when a PR is opened for review or marked ready, not while it is a
draft, and does not review later pushes on its own: after a push, check that its newest
summary names the new commit, and if not, comment `@codex review`. CodeRabbit never starts
on its own here (the repository has fewer than 10 stars): its check says "Review skipped"
until someone asks it. It also allows about one review an hour across all PRs, and a request sent
before that is silently ignored, so check that its summary says it is processing.

Give each reviewer one of four statuses, with the commit it covered:

- **Completed:** it reviewed the PR at its newest commit. Note that commit. Once a later
  commit changes the PR, the reviewer has not finished until it reviews the new commit
  too. If it doesn't start on its own, ask it again as the table shows.
- **Failed:** it started but stopped with an error, such as a red check or Codex's
  "unknown error".
- **Declined:** it ran but chose not to review, such as CodeRabbit's "Review skipped", or
  Greptile's "Confidence Score: 0/5" and "Merge safety was not assessed" in the PR
  description, even though its check is green.
- **Never started:** no check, comment or review from it on this PR.

No comments does not mean reviewed. A reviewer with nothing to say still leaves a sign
that it ran, such as Greptile's "0 comments added" or Codex's summary. If there is no
sign at all, it never started.

If a reviewer failed, declined or never started, tell David, find out why (its check's
**Details** or its comment usually say), and ask it again as the table shows. Asking
again may not help a reviewer that declines on purpose, such as Greptile refusing some
code. If any reviewer failed, declined or never started and still can't finish, the PR
waits until David decides to merge without it. That go-ahead can't skip the `Lint` and
`Test` checks, which must pass (rule 3), and the unrelated `Audit` failure in rule 3
needs none. Claude lists all six, with their status and commit, before it calls one of
its PRs clear to merge.

### 7. Merge

When the Lint and Test checks are green (and Audit too, or its failure is unrelated, per
rule 3), every reviewer has finished or David has decided to go ahead without it (rule 4),
and you are happy, click **Merge pull request** ("Create a merge commit", the only merge
option the repository allows). GitHub opens a **Confirm merge** box with two fields; fill
them in as described in [The merge commit's text](#the-merge-commits-text), then click
**Confirm merge**. Then click **Delete branch** on the PR page, unless GitHub
already deleted it, and move the Jira issue to **Done** if Jira has not done it for you.

#### The merge commit's text

A merge keeps every commit from the PR's branch and adds one extra commit, the *merge
commit*, that joins the branch into `main`. Its text is the one-line summary of the PR in
`main`'s history, and it is hard to change afterwards, so it follows a fixed form:

- **Commit message** (the first box): the PR title, then the PR number in brackets. GitHub
  fills this in from the title (see
  [Repository settings](#repository-settings)),
  so check it rather than type it:

  ```text
  AUD-38: Add the download runner and HTTP client (#16)
  ```

- **Extended description** (the second box): two or three lines on what the PR does in
  its final form, including what changed during review. Not the PR description: that one
  is long and also holds text added by review bots.

  ```text
  Runs a download plan and falls back to the next route if one fails.
  Limits response sizes and never sends the Qobuz token to another site
  on a redirect.
  ```

Two habits keep this easy:

- **Whoever writes the PR keeps its title current**, key first, as the PR changes. If
  review turns "Add the download runner" into "Add the download runner and HTTP client",
  the title changes too, so the commit message GitHub fills in is already right.
- **When the PR is ready to merge, its author gives the extended description to paste**,
  in a code block, in the PR's thread or chat (Claude does this for its PRs). Paste it
  into the second box, replacing what GitHub put there.

### 8. Clean up locally

```powershell
git switch main
git pull                     # brings in the merge
git branch -d AUD-9-album-download   # deletes your local copy of the branch
git fetch --prune            # forgets branches deleted on GitHub
```

GitKraken: double-click `main`, click **Pull**, then right-click the old branch under
**LOCAL** and choose **Delete**.

### Working on two things at once

Each piece of work has its own branch, so you can switch between them with
`git switch <branch>` (commit or stash your changes first). If two open PRs change the
same file, merge one, then bring `main` into the other:

```powershell
git switch other-branch
git pull origin main    # merges the latest main into this branch
git push
```

If git reports a **conflict**, it marks the clashing lines in the file. GitKraken shows a
conflict editor where you pick which side to keep. When unsure, ask Claude to resolve it.

## Tracking work in Jira

Work is planned and tracked on the
[AUD board in Jira](https://davidjuarez.atlassian.net/jira/software/projects/AUD/boards/1);
the charter and the requirements live in the project's Confluence space
([ADR 0007](docs/adr/0007-pm-docs-in-confluence-work-in-jira.md)).

- **Hierarchy.** Releases are the roadmap's phases. Epics are feature areas, such as
  "Qobuz plugin". Stories sit under an epic, one per requirement, with the R-ID at the start
  of the summary ("R-11 Download a Qobuz album"). Tasks are work that is not a requirement
  (tooling, docs, reviews); Bugs are defects.
- **Sprints.** Two weeks. At the start, pull issues from the top of the backlog into the
  sprint and set a goal. At the end, follow [Closing a sprint](#closing-a-sprint), then plan
  the next one.
- **Statuses.** To Do, In Progress, In Review, Done. Move an issue to In Progress when you
  start it, to In Review when its PR is ready for review (not while it is still a draft),
  and to Done when the PR merges. If review sends the work back for big changes, move it
  back to In Progress until the PR is ready again.
- **The key links everything.** Put the issue key at the start of the PR title and of commit
  messages, and in branch names you choose. Jira then shows the branch, commits and PR on
  the issue, through the GitHub for Atlassian app (set up in
  [Repository settings](#repository-settings)).
  Every PR has an issue, even a one-line fix: a small Task or Bug takes seconds to create.
- **New work found along the way** becomes a new issue in the backlog, not an addition to
  the current PR (see rule 2).

### Closing a sprint

Pull requests keep the repository's docs current, but nothing in a PR touches Confluence.
So the sprint's last steps include a check of the Confluence pages, in this order:

1. **Write the status report and the retrospective** in Confluence, in the formats on the
   [Status reports](https://davidjuarez.atlassian.net/wiki/spaces/AUD/pages/3407873) and
   [Retrospectives](https://davidjuarez.atlassian.net/wiki/spaces/AUD/pages/3407892) pages.
2. **Check the standing pages against Jira and the repository**, and fix what is out of
   date:
   - The [project charter](https://davidjuarez.atlassian.net/wiki/spaces/AUD/pages/3375105):
     each phase's status, the sizing, and the risks (a risk the status report names that
     will last goes in the charter's table).
   - The [Requirements](https://davidjuarez.atlassian.net/wiki/spaces/AUD/pages/3342337)
     page: the status notes of requirements that no Jira story tracks, and any requirement
     added, changed or dropped during the sprint.
   - The [space home](https://davidjuarez.atlassian.net/wiki/spaces/AUD/overview): the
     links and the description of how work flows.
   - The README's **Status** section, which says where the project is. A fix there is a
     small PR of its own.

   On a page with an **As of** date, update it even when nothing else changed, so the date
   says when the page was last checked. The status report's **Docs check** line lists
   the pages and what changed.
3. **Complete the sprint in Jira.** Jira asks where unfinished issues go (the backlog or the
   next sprint). If the retrospective page already exists, untick **Create a retrospective
   page**, so Jira doesn't make a second one.

### Naming issues in PR text

A bare key such as `AUD-39` does not say whether it is an epic, a story, a task or a bug.
So in text people read on GitHub (PR descriptions, PR comments and review replies), the
first mention of an issue gives its **type, key and short name**, with the key linked to
the issue:

> Story [AUD-31](https://davidjuarez.atlassian.net/browse/AUD-31) (Qobuz sign-in) is next,
> on top of Story [AUD-14](https://davidjuarez.atlassian.net/browse/AUD-14) (Qobuz response
> parsers). Task [AUD-39](https://davidjuarez.atlassian.net/browse/AUD-39) (live Qobuz
> checks) stays blocked.

In Markdown that is `Story [AUD-31](https://davidjuarez.atlassian.net/browse/AUD-31) (Qobuz
sign-in)`. Later mentions of the same issue in the same text can use the key alone.

PR titles, branch names and commit messages keep the plain key-first format
(`AUD-31: Sign in to Qobuz`, `AUD-31 Add password fallback`): the GitHub for Atlassian app
links them by the key, and they stay short. Text written by review bots follows its own
format.

## Spec first for features

Before building a feature, write a short spec in `docs/design/<feature>.md` and review it:

- **Requirements:** which R-IDs from the [Requirements page](https://davidjuarez.atlassian.net/wiki/spaces/AUD/pages/3342337/Requirements) it covers.
- **Interface:** the types, functions or commands it adds, in plain words or signatures.
- **Acceptance criteria:** what must be true for it to count as done, ideally as tests.

The spec is what you approve; the code is then checked against it. The plugin contract
([`docs/design/plugin-contract.md`](docs/design/plugin-contract.md)) is the first example.

Write the tests first where that is cheap and valuable: parsing, request signing,
decryption, the plugin contract. Use the redacted fixtures recorded by the probe as test
inputs. Exploratory probes and UI code do not need tests first.

## Decision records

If a change makes or reverses a decision that is hard to undo, add an ADR in the same PR.
How: [docs/adr/README.md](docs/adr/README.md).

## Keep the docs current

A doc that says something the code no longer does is worse than no doc: people and AI
tools both trust it. So docs change in the same PR as the code they describe (rule 7), and
the PR description's **Docs** heading says which docs it updated, or "None affected" and
why. Claude's automatic review checks this on every push and reports it on the **Docs**
line of its summary.

Which doc to check when a PR changes something:

| When the PR changes... | Check |
|---|---|
| A command, its flags or output, how to build or run Audyne | README (**Building**, **Using the command line**) and AGENTS.md (**Build, test, lint**) |
| Where the project stands (a phase starts or ends, a gate is passed) | README's **Status** section and the charter in Confluence |
| A crate's interface or behaviour that a spec describes | Its spec in [docs/design](docs/design/), including the spec's **Status** line once the code merges |
| A decision that is hard to undo | A new ADR (see [Decision records](#decision-records)); an accepted ADR is never rewritten |
| The workflow, CI, the reviewers or a repository setting | This file, AGENTS.md (it repeats the rules in short) and the [CI](#ci) table |
| Test fixtures or the probe | The [fixtures README](crates/qobuz/tests/fixtures/README.md), the [probe README](probes/qobuz-probe/README.md) |
| The repository's layout (a new crate or folder) | README's **Repository layout** and AGENTS.md's **Where things are** |
| What Audyne does, as a user sees it | [CHANGELOG.md](CHANGELOG.md) (see [Changelog](#changelog)) |
| A requirement's meaning or status, the scope or a risk | The Confluence page (Requirements or charter). A PR can't change it, so name the page under **Docs** and update the page once the PR merges, or at the latest when the sprint closes ([Closing a sprint](#closing-a-sprint)) |

## Changelog

If a PR changes what Audyne does, add a line to [CHANGELOG.md](CHANGELOG.md) under
**Unreleased**.

## CI

The [CI workflow](.github/workflows/ci.yml) runs on every PR and every push to `main`,
once for the root Cargo workspace and once for the probe:

| Check | What it catches | Run it yourself first |
|---|---|---|
| Lint: `cargo fmt` | Code not formatted the standard way | `cargo fmt --all` (fixes it) |
| Lint: `cargo clippy` | Common mistakes and non-idiomatic code; any warning fails | `cargo clippy --workspace --all-targets --locked -- -D warnings` |
| Test (Linux, Windows) | Build errors and failing tests | `cargo test --workspace --locked` |
| Audit: `cargo audit` | Dependencies with known security advisories | `cargo install cargo-audit` once, then `cargo audit` |

Run these inside the project folder (the repository root, or `probes\qobuz-probe` for the
probe). `--locked` makes Cargo stop with an error instead of quietly changing
`Cargo.lock`, the file that pins every dependency's version, as CI does. The audit also
runs every Monday, because an advisory can be published for a dependency that has not
changed. If it fails, update the affected crate (`cargo update -p <crate>`) in a small PR.

## Repository settings

These are settings on GitHub, so they are changed by hand, not by a PR. Most are in place;
one step is still to do.

**Protect `main`.** In place: the ruleset **Main Branch Pull Request Protection** on the
default branch requires a pull request, with 0 approvals (GitHub does not let you approve
your own PR), and blocks deleting `main` and force-pushing to it. Repository admins can
bypass it. **Still to do:** make GitHub refuse merges that skip CI:

1. On GitHub, open the repository, then **Settings** > **Rules** > **Rulesets**, and click
   **Main Branch Pull Request Protection**.
2. Tick **Require status checks to pass**, click **Add checks**, and add the `Lint (...)`
   and `Test (...)` checks. Leave `Audit (...)` optional, so a newly published advisory
   does not block unrelated work; fix it in its own PR instead (as R-80 allows).
3. Click **Save changes**.

**Delete merged branches automatically:** on. (**Settings** > **General**, under **Pull
Requests**, **Automatically delete head branches**.)

**Merge commits only:** squash merging and rebase merging are turned off, so every merge
keeps the PR's commits and adds a merge commit (see [Merge](#7-merge)).

**Fill in the merge commit message from the PR title:** on since 2026-12-24. **Settings** >
**General**, under **Pull Requests** > **Allow merge commits**, **Default commit message**
is **Pull request title**. GitHub then fills the first box of **Confirm merge** with the
title and the PR number, instead of "Merge pull request #N from" plus the branch name (see
[The merge commit's text](#the-merge-commits-text)).

**Connect Jira to GitHub** so issues show their branches, commits and PRs: done. The
steps, in case it ever needs setting up again:

1. In Jira, click **Apps**, then **Explore more apps**. Search for **GitHub for Atlassian**
   (by Atlassian, free), open it, and click **Get app**, then **Get it now**.
2. When it is installed, click **Get started**, then **Continue**, choose **GitHub Cloud**,
   and click **Next**. Sign in to GitHub when asked.
3. `davidjuarezdev` is a personal account, so it is not listed yet: click **Select an
   organization in GitHub**, pick **davidjuarezdev**, choose **Only select repositories** >
   **Audyne**, and click **Install**. Back in Jira, click **Connect** next to it.
4. Choose whether Rovo (Atlassian's AI) may search the GitHub data, then click **Next**.
   Jira backfills the history in a few minutes. Check under **Apps** > **Manage your apps**
   > **GitHub for Atlassian** that the account is listed.
