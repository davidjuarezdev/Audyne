# 0007. Track work in Jira and keep project-management docs in Confluence

- Status: Accepted
- Date: 2026-12-09
- Requirements: none
- Related: [CONTRIBUTING.md](../../CONTRIBUTING.md), Jira issue AUD-34

## Context

Until now every document lived in `docs/`: the charter and requirements next to the ADRs and
design specs, with no tracking board. Two things changed:

- The project needs a board to plan and track work (backlog, sprints, releases).
- The repository is public and should be usable by anyone. A charter and a requirements list
  are about running David's project, not about using or changing the code.

David also wants hands-on practice with the tools technical project management roles ask
for, which most often means Jira and Confluence.

## Options considered

1. **Keep everything in the repository, track work in GitHub Issues and Projects.** The
   least friction, since pull requests already live there. Little practice with
   industry-standard tools, and the PM docs stay in the public repository.
2. **Move all docs to Confluence, track work in Jira.** One home for every document, but
   ADRs and design specs would drift from the code they describe, and contributors (human
   or AI) would need a Confluence login to understand the code.
3. **Split by audience.** Jira for work tracking. Confluence for project-management docs
   (charter, requirements, status reports, retrospectives). The repository keeps the
   developer docs: README, CONTRIBUTING, CHANGELOG, ADRs and design specs.

## Decision

We will track all work in the Jira project **AUD** and keep project-management documents in
the Confluence space **AUD** on `davidjuarez.atlassian.net`. The repository keeps the
documents a developer needs to understand and change the code. `docs/charter.md` and
`docs/requirements.md` move to Confluence.

Every piece of work has a Jira issue. Its key (for example `AUD-12`) goes at the start of
the pull request title and of commit messages, and in branch names where we choose the
name. The GitHub for Atlassian app uses the key to show branches, commits and pull requests on
the issue.

## Consequences

- ADRs and design specs still change in the same pull request as the code, so they cannot
  drift from it.
- Requirement IDs (R-xx) stay stable and are still cited in ADRs, specs and pull requests.
  Their definitions now live on the Confluence Requirements page. Each planned requirement
  has a Jira story whose summary starts with its ID.
- Confluence Free has no anonymous access, so visitors to the public repository cannot open
  the charter or requirements. This is acceptable: those documents are for the owner.
- AI sessions need the Atlassian connector to read or update Jira and Confluence.
- Revisit if keeping Jira up to date costs more than it gives, for example if issues stop
  matching what is actually being worked on. Moving back to GitHub Issues would be a new
  ADR.
