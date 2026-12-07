# Long-running work plans

Status as of 2026-12-07: the metadata plan is `[FIXED]` through M7 with M8
partial, and the streams plan is `[FIXED]` through S8.

- [`metadata-scale-plan.md`](metadata-scale-plan.md) — `[FIXED]` metadata and
  listing scale architecture: M0–M7 delivered (SQLite/WAL store, CAS blobs,
  streaming listings, bounded cache); M8 partial (1M/10M acceptance recorded,
  parity rerun outstanding).
- [`parallel-work-methodology.md`](parallel-work-methodology.md) — `[FIXED]`
  multi-agent orchestration: one issue/branch/worktree/owner, hotspot queue,
  GitHub Issues as the handoff bus, gates and takeover.
- [`streams-from-start.md`](streams-from-start.md) — `[FIXED]` fresh-server
  stream depot/mainline/child creation, generated workspace views, populate,
  GUI and acceptance (S1–S8; evidence EV-010 641–650; runbook
  [`../streams-runbook.md`](../streams-runbook.md)).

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
