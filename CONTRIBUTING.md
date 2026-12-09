# Contributing to Audyne

Audyne has one developer, working mostly through AI coding tools. This guide is the
checklist for every change, whoever (or whatever) writes it. The reasoning behind the
workflow is in [ADR 0005](docs/adr/0005-main-known-good-branch-per-change.md).

## The rules in one minute

1. **`main` is always known-good.** It builds, its tests pass, and CI is green. Nobody
   commits to it directly.
2. **One piece of work = one branch = one pull request (PR).** Branches are short-lived:
   hours or days, not weeks.
3. **CI must pass before you merge.** The one exception is a failing `cargo audit` caused
   by a newly published advisory for a dependency this PR did not touch: that gets its own
   fix PR instead of blocking unrelated work (R-80). If this PR added or updated the
   flagged dependency, fix it here. See [CI](#ci) below.
4. **Never commit secrets:** tokens, passwords, cookies, session IDs, keys, or unredacted
   API responses. If one slips in, change the password or revoke the token first, then
   clean up.
5. **Big decisions get an ADR** ([docs/adr](docs/adr/)); **features get a short spec first**
   (see [Spec first](#spec-first-for-features)).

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

Name it after the work, in lowercase with dashes, for example `qobuz-plugin` or
`fix-album-order`. (Branches made by Claude start with `claude/`.)

```powershell
git switch -c qobuz-plugin
```

GitKraken: click **Branch** in the toolbar, type the name, press Enter. GitKraken switches
to the new branch.

### 3. Make changes and commit them

Commit small, working steps. The message's first line says what the commit does, in the
imperative ("Add album download", not "Added..."), under about 70 characters. Mention
requirement IDs where it helps ("Add album download (R-11)").

```powershell
git status                     # what changed
git add .                      # stage everything shown
git commit -m "Add album download (R-11)"
```

GitKraken: the right-hand panel lists changed files. Click **Stage all changes**, type the
summary in the box at the bottom, click **Commit changes**.

Before committing Rust code, run the same checks as CI (see [CI](#ci)).

### 4. Push the branch to GitHub

```powershell
git push -u origin qobuz-plugin   # the first time; later just: git push
```

GitKraken: click **Push** in the toolbar. The first time, it asks which remote; accept
`origin`.

### 5. Open a pull request

On GitHub, a yellow banner offers **Compare & pull request** for a branch you just pushed.
Click it, check that the base is `main`, write what the PR does and why, list the
requirement IDs it implements, and click **Create pull request**. Open it as a **draft** if
it is not ready for review yet.

GitKraken: in the left panel, hover **PULL REQUESTS** and click **+**.

### 6. Review and wait for CI

- Read the **Files changed** tab. You do not need to understand every line of Rust; check
  that the change does what the spec says, and ask the AI "why" about anything surprising.
- Wait for the checks at the bottom of the **Conversation** tab to go green. If one fails,
  click **Details** to see why, fix it on the same branch, commit and push again. The PR
  updates by itself. A red `Audit` check is the one exception in rule 3: read why it
  failed, and if the flagged crate is not one this PR changed, merge anyway and fix the
  advisory in its own PR.
- The Claude review workflow also comments on the PR. Treat its comments as suggestions.

### 7. Merge

When the Lint and Test checks are green (and Audit too, or its failure is unrelated, per
rule 3) and you are happy, click **Merge pull request** (the "Create a merge
commit" option, as used so far), then **Confirm merge**. Then click **Delete branch** on
the PR page, unless GitHub already deleted it.

### 8. Clean up locally

```powershell
git switch main
git pull                     # brings in the merge
git branch -d qobuz-plugin   # deletes your local copy of the branch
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

## Spec first for features

Before building a feature, write a short spec in `docs/design/<feature>.md` and review it:

- **Requirements:** which R-IDs from [requirements.md](docs/requirements.md) it covers.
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

## Changelog

If a PR changes what Audyne does, add a line to [CHANGELOG.md](CHANGELOG.md) under
**Unreleased**.

## CI

The [CI workflow](.github/workflows/ci.yml) runs on every PR and every push to `main`,
once for the root Cargo workspace and once for the probe:

| Check | What it catches | Run it yourself first |
|---|---|---|
| Lint: `cargo fmt` | Code not formatted the standard way | `cargo fmt --all` (fixes it) |
| Lint: `cargo clippy` | Common mistakes and non-idiomatic code; any warning fails | `cargo clippy --workspace --all-targets -- -D warnings` |
| Test (Linux, Windows) | Build errors and failing tests | `cargo test --workspace` |
| Audit: `cargo audit` | Dependencies with known security advisories | `cargo install cargo-audit` once, then `cargo audit` |

Run these inside the project folder (the repository root, or `probes\qobuz-probe` for the
probe). The audit also runs every Monday, because an advisory can be published for a
dependency that has not changed. If it fails, update the affected crate
(`cargo update -p <crate>`) in a small PR.

## Recommended repository settings (David to turn on)

These are settings on GitHub, so they are changed by hand, not by a PR.

**Protect `main`** so GitHub refuses merges that skip CI:

1. On GitHub, open the repository, then **Settings** > **Rules** > **Rulesets** >
   **New ruleset** > **New branch ruleset**.
2. Name it `Protect main`, and set **Enforcement status** to **Active**.
3. Under **Target branches**, click **Add target** > **Include default branch**.
4. Tick **Restrict deletions** and **Block force pushes**.
5. Tick **Require a pull request before merging**, and set required approvals to **0**
   (GitHub does not let you approve your own PR).
6. Tick **Require status checks to pass**, click **Add checks**, and add the `Lint (...)`
   and `Test (...)` checks. They appear in the list only after CI has run once, so do this
   after CI has run once. Leave `Audit (...)` optional, so a newly published advisory
   does not block unrelated work; fix it in its own PR instead (as R-80 allows).
7. Click **Create**.

**Delete merged branches automatically:** **Settings** > **General**, under **Pull
Requests**, tick **Automatically delete head branches**.
