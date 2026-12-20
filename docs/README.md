# Audyne docs

Developer documentation: what you need to understand and change the code.

| Document | What it is for |
|---|---|
| [adr/](adr/) | Architecture decision records: one file per decision, with context and options |
| [design/](design/) | Specs for features and contracts, written before the code. [plugin-contract.md](design/plugin-contract.md) (the plugin's half) and [download-runner.md](design/download-runner.md) (the host's half) |

Project-management documents (the charter, and the numbered requirements R-xx that ADRs,
specs and pull requests cite) live in the project's Confluence space, and work is tracked on
its Jira board ([ADR 0007](adr/0007-pm-docs-in-confluence-work-in-jira.md)). Both need a
login to the project's Atlassian site:

- [Confluence space](https://davidjuarez.atlassian.net/wiki/spaces/AUD/overview): charter, requirements, status reports, retrospectives
- [Jira board](https://davidjuarez.atlassian.net/jira/software/projects/AUD/boards/1): epics, stories, sprints, releases

The [architecture plan](https://claude.ai/artifact/3iHkWZ5RVhgoePEcJzjmCF) is a living
candidate plan kept outside the repository. Decisions taken from it are recorded here as ADRs.
