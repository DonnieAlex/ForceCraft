# Long-running work plans

Status as of 2026-12-07: the metadata plan is `[FIXED]` through M8, and the
streams plan is `[FIXED]` through S8.

- [`metadata-scale-plan.md`](metadata-scale-plan.md) — `[FIXED]` metadata and
  listing scale architecture: M0–M8 delivered (SQLite/WAL store, CAS blobs,
  streaming listings, bounded cache, 1M/10M acceptance and the parity rerun in
  default and store+lazy modes, EV-010 760–761).
- [`parallel-work-methodology.md`](parallel-work-methodology.md) — `[FIXED]`
  multi-agent orchestration: one issue/branch/worktree/owner, hotspot queue,
  GitHub Issues as the handoff bus, gates and takeover.
- [`streams-from-start.md`](streams-from-start.md) — `[FIXED]` fresh-server
  stream depot/mainline/child creation, generated workspace views, populate,
  GUI and acceptance (S1–S8; evidence EV-010 641–650; runbook
  [`../streams-runbook.md`](../streams-runbook.md)).

## Roadmap refresh cadence

Roadmap and status documents are refreshed by the main orchestrator in batches,
not as part of a worker task. Count completed jobs (issues closed as fixed), not
pull requests. After every 10 completed jobs since the last refresh — after the
10th job merges and before the next batch is claimed — the orchestrator opens a
separate docs-only PR that updates:

- this index and the active plans, [`metadata-scale-plan.md`](metadata-scale-plan.md)
  and [`streams-from-start.md`](streams-from-start.md),
- [`../gui-parity-roadmap.md`](../gui-parity-roadmap.md),
  [`../server-usability-roadmap.md`](../server-usability-roadmap.md),
  [`../gui-parity/README.md`](../gui-parity/README.md) and
  [`../../PARITY.md`](../../PARITY.md),
- current test and evidence counts where they apply.

Exclude the roadmap PR itself, blocked or not-planned issues and draft site PRs
from the count. If a release is imminent, refresh before the release regardless
of the counter. Workers and subagents do not edit roadmap status documents; a
stale claim found during a task is reported in `STATUS`/`READY` and batched by
the orchestrator. The PR carries no code, workflow or generated artefacts and
runs `scripts/check-original-prose.sh`, `scripts/check-evidence-index.sh`, a
relative-link check on the changed Markdown and `git diff --check`. Preserve
partial and unsupported items, link evidence or issues, and never fabricate
completion.

### Refresh ledger

| Batch | Date | Completed jobs | PR | Commit |
|---|---|---|---|---|
| 0 | 2026-12-07 | 0 (0.2.0 closeout baseline) | #445 | `30ce6c8` |
| 1 | 2026-12-07 | 11 (#448, #450–#459) | #493 | `8019ca2` |
| 2 | 2026-12-08 | 8 (#460–#467) | #501 | `1857537` |
| 3 | 2026-12-08 | 8 (#468–#475) | #553 | `0dc078a` |
| 4 | 2026-12-08 | 7 (#476–#482) | #553 | `0dc078a` |
| 5 | 2026-12-09 | 13 (#506–#518) | #553 | `0dc078a` |
| 6 | 2026-12-09 | 9 (#554–#562) | #573 | `677593a` |
| 7 | 2026-12-10 | 6 (#574–#579) | #586 | `7768226` |
| 8 | 2026-12-10 | 2 (#588–#589) | pending | pending |

The commit column records the refresh branch head; the PR column links its
merge. Batch 1 deliveries are #450–#459 plus the build prerequisite #448;
batch 2 deliveries are #460–#467, batch 3 #468–#475, batch 4 #476–#482, and the
compatibility batch #506–#518, backlog batches #554–#562, #574–#579 and #588–#589. #235 remains blocked (no Windows host).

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
