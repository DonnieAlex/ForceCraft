# Long-running work plans

- [`metadata-scale-plan.md`](metadata-scale-plan.md) — `[PENDING]` metadata and
  listing scale architecture (1M/10M rows, store layer, lazy revisions,
  streaming listings).
- [`parallel-work-methodology.md`](parallel-work-methodology.md) — `[FIXED]`
  multi-agent orchestration: one issue/branch/worktree/owner, hotspot queue,
  GitHub Issues as the handoff bus, gates and takeover.
- [`streams-from-start.md`](streams-from-start.md) — `[PENDING]` fresh-server
  stream depot/mainline/child creation, workspace defaults, populate and GUI.

Issue and PR templates: `.github/ISSUE_TEMPLATE/agent-task.yml`,
`.github/pull_request_template.md`.

The base orchestration rules remain in
[`../orchestration-ruleset.md`](../orchestration-ruleset.md). New contributors
and their agents start at [`../../AGENTS.md`](../../AGENTS.md).

Board tools: `scripts/issueboard.py` (list/claim/status/ready) and
`scripts/board-bootstrap.py` (create/repair the coordination and workstream
issues). Board front door:
[#2](https://github.com/DonnieAlex/ForceCraft/issues/2); metadata epic:
[#1](https://github.com/DonnieAlex/ForceCraft/issues/1).
