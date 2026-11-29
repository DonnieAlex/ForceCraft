# Parallel agent work methodology

Status: `[FIXED]` process document. Last updated 2026-11-29.

This document is the operating method for running several agents on long,
independent workstreams without shared-file collisions. GitHub Issues are the
coordination bus because unconnected agents cannot see each other's context;
the issue thread is the durable, reviewable handoff.

The portable, project-agnostic version of the base rules is on the desktop
copy of the orchestration ruleset. This document adds the multi-worktree and
GitHub Issues layer.

**Entry point:** `AGENTS.md` at the repository root sends every new agent here
and to the plan/rules docs. **Board CLI:** `scripts/issueboard.py` talks to the
GitHub REST API through the repository's git credential (or
`GH_TOKEN`/`GITHUB_TOKEN`); `gh` is optional. `scripts/board-bootstrap.py`
creates/repairs the coordination issue, the metadata epic and its workstream
issues, the current hotfix issue and the external epics.

## 1. Roles and authority

- **User** — owns priorities, scope and process overrides. An override is
  exact; apply it as stated.
- **Orchestrator** — owns the board, issue decomposition, dependency order,
  file-ownership map, integration order, full gate and merges. The orchestrator
  is the only writer of hotspot integration commits and the only one who merges.
- **Issue owner (agent or human)** — owns exactly one issue/branch/worktree at a
  time. It may run targeted checks for its files; it does not merge, does not
  edit another owner's files, and posts structured status comments.
- **Reviewer/gatekeeper** — may be the orchestrator or a second agent with
  review rights. Reviews the diff, runs or verifies the full gate, and records
  the result on the PR.

Default concurrency: two issue owners plus the orchestrator. The user may
override; the latest override wins.

## 2. Unit of work: one issue = one branch = one worktree = one owner

- One GitHub issue per deliverable. Epics contain child issues; a child issue
  is the only executable unit.
- One branch: `issue/<number>-<short-slug>` from `origin/master`.
- One worktree per issue: `git worktree add ../fc-wt-<number> -b issue/...`
  so agents never share a working tree or index.
- One owner at a time. Ownership is recorded by assignment plus a `CLAIM`
  comment; labels are advisory signals, not locks.

### Issue fields (required)

```yaml
goal: one paragraph
non_goals: what this issue must not change
depends_on: #123, #456
blocks: #789
owns: [paths/modules this owner may edit]
off_limits: [hotspot files owned by another issue]
acceptance: observable behavior and failure paths
checks: targeted commands the owner may run
gate: full gate required before merge
evidence: expected evidence path or measurements
branch: issue/<n>-<slug>
```

## 3. Board setup

Recommended labels:

- Area: `area:metadata`, `area:store`, `area:read`, `area:write`,
  `area:listings`, `area:proxy`, `area:replication`, `area:gui`, `area:docs`.
- Kind: `kind:epic`, `kind:task`, `kind:spike`, `kind:bug`.
- Status: `status:todo`, `status:claimed`, `status:in-progress`,
  `status:blocked`, `status:review`, `status:done`, `status:stale`.
- Priority: `priority:P0` … `P3`.
- Coordination: `hotspot:main`, `hotspot:metadata`, `hotspot:lib`,
  `needs:gate`, `needs:decision`, `needs:design`.
- Safety: `clean-room`, `security`, `compat`.

Project board columns:

`Backlog → Ready → Claimed → In progress → Blocked → Review → Done`

Milestones map to plan phases (e.g., `metadata M2 store`, `metadata M3 reads`).

Bootstrap/repair the labels, milestone and work items with:

```sh
python3 scripts/issueboard.py setup
python3 scripts/board-bootstrap.py
```

The equivalent commands when `gh` is available:

```sh
gh label create area:metadata --color 1D76DB
gh label create status:claimed --color FBCA04
gh label create hotspot:main --color D93F0B
gh milestone create "metadata M2 - store" --due-date 2026-12-20
gh issue create --title "[M2] Metadata store and indexes" \
  --body-file .github/ISSUE_TEMPLATE/agent-task.md \
  --label area:metadata,kind:task,status:todo,priority:P0,hotspot:metadata \
  --milestone "metadata M2 - store"
```

If neither tool is available, the same fields apply through the web UI; the
issue template files are the source of truth. A claim that is not on an issue
does not exist for other agents.

Quick reference:

```sh
python3 scripts/issueboard.py list
python3 scripts/issueboard.py show 12
python3 scripts/issueboard.py claim 12 --owner agent --branch issue/12-foo \
  --worktree ../fc-wt-12 --plan "..." --eta 2026-12-05 --assign
python3 scripts/issueboard.py status 12 --body "done: ..."
python3 scripts/issueboard.py ready 12 --pr 34
```

## 4. Claim, status and handoff protocol

All coordination is a comment on the issue, in a fixed block so it is scannable
and machine-readable.

### Claim

```text
CLAIM
owner: <agent/session id or human>
branch: issue/123-metadata-store
worktree: ../fc-wt-123
plan: <2-3 bullets>
eta: <date/rough>
gate: targeted now; full gate on PR
```

The orchestrator acknowledges (`ACK`) after checking file ownership and
dependencies. No edits before ACK.

### Daily / milestone status

```text
STATUS
done: <what changed>
files: <paths touched>
tests: <commands and results>
next: <next step>
blockers: <none or precise>
```

Post at least at start, after the first working slice, when blocked, and when
ready for review. A long silence is not a status.

### Blocked

```text
BLOCKED
reason: <dependency/bug/decision>
needs: <issue #, reviewer, or decision>
tried: <what was attempted>
workaround: <if any>
```

Add `status:blocked`; the orchestrator resolves, reassigns, or sequences the
dependency. Do not silently idle.

### Handoff (owner change)

```text
HANDOFF
from: <owner>
to: <owner>
branch: issue/123-...
head: <commit sha>
files: <changed/untried>
tests: <last known results>
open: <unfinished items>
notes: <traps, design decisions>
```

### Ready for review

```text
READY
pr: #456 (Closes #123)
branch/head: issue/123-... @ <sha>
files: <summary>
targeted: <commands/results>
risks: <known residual behavior>
evidence: <path>
```

Add `status:review`; the reviewer runs the gate and posts `GATE` with
pass/fail and command output summary, then merges and closes.

## 5. File ownership and hotspots

- Every issue lists `owns` and `off_limits`. The orchestrator keeps an
  ownership map on the epic issue.
- One owner per file at a time. If two issues need the same file, sequence them
  or extract a shared interface into a third, earlier issue.
- **Hotspot files** in this repository: `Server/src/main.rs`,
  `Server/src/lib.rs`, `Server/src/metadata.rs`, `Cargo.lock`, shared docs and
  the parity harness. Only one hotspot issue is active at a time; the
  orchestrator labels it `hotspot:*` and queues the rest.
- Cross-cutting changes (schema, State shape, protocol fields) are their own
  issue and must land before consumers start.
- Advisory locks are labels/comments, not filesystem locks. Local file locks do
  not coordinate across worktrees and must not be used as the protocol.
- Generated files (`target/`, caches) belong to nobody and are never committed.

## 6. Worktrees, branches and integration

```sh
git fetch origin
git worktree add ../fc-wt-123 -b issue/123-metadata-store origin/master
cd ../fc-wt-123
# work, commit, push early
git rebase origin/master
git push -u origin issue/123-metadata-store
```

- Commit early and push the branch so the work survives an agent restart.
- Rebase on `origin/master` before opening or updating a PR; resolve conflicts
  in the issue owner's worktree, never in another owner's tree.
- The orchestrator integrates one PR at a time in dependency order, runs the
  full gate on the integration result, then merges. No batch merges without a
  gate per merge.
- Long-lived work uses feature flags so partial work can merge behind an
  off-by-default switch.
- After merge: remove the worktree (`git worktree remove`), delete the branch,
  close the issue, and record evidence.

## 7. Gates and review

- Owner checks: targeted tests/checks for the issue's files.
- PR gate (orchestrator/reviewer): full workspace tests, release bins and GUI,
  client/server parity, and a live check for behavior unit tests cannot cover.
- Performance work adds a before/after measurement and a load run.
- A gate failure returns a concrete failure comment to the owner; do not merge
  or paper over it.
- The reviewer checks the diff against `owns`/`off_limits`; an out-of-scope file
  is a review blocker even if tests pass.

## 8. Communication for disconnected agents

- Agents may not share context, memory or a model session. The issue thread is
  the only reliable bus.
- At start, the owner reads the issue body, all comments, linked issues and the
  epic's ownership map.
- At the end of each work slice, the owner posts `STATUS` or `READY`; the
  orchestrator posts a short `BOARD` summary on the epic at least daily:
  claimed/in-progress/blocked/review/done.
- Cross-issue dependencies are linked (`Depends on #`, `Blocks #`) and mirrored
  in the issue's `depends_on` field. A dependency is not satisfied by a chat
  message.
- Questions that need a decision use `needs:decision`; the user/orchestrator
  answers in the thread so late joiners see the rationale.
- No secrets, credentials, private keys or customer data in issues, comments,
  branches, evidence or logs. Redact before posting.

## 9. Stale work, failure and takeover

- An issue with no status for the agreed interval (default 24 h for active
  work, 72 h for a spike) gets `status:stale`; the orchestrator pings the owner.
- If the owner is gone, the orchestrator posts `TAKEOVER`, preserves the branch
  and worktree, and assigns a new owner with a `HANDOFF`.
- A crashed agent leaves its branch pushed; unpushed work is recovered from the
  worktree if present. Do not delete a stale worktree before the handoff.
- Recurring gate failures on the same issue trigger a design review, not more
  retries.

## 10. Security and clean-room

- Follow the project’s licensing/branding rules: no vendor code or assets; use
  the agreed neutral names; compatibility identifiers only.
- Security-sensitive issues (`security` label) require a second reviewer and a
  threat note in the PR: trust boundary, inputs, failure mode, DoS limits.
- Secrets never go on the board. Use local env or the secret store.

## 11. Metrics

Track per milestone: lead time (claim→merge), gate failures, rebase conflicts,
stale issues, and the number of files changed outside `owns`. A rising
out-of-scope count means the issue decomposition is wrong.

## 12. Worked example — metadata scale epic

Epic: `[EPIC] Metadata scale architecture` (plan: `metadata-scale-plan.md`).

Dependency graph:

```text
M0 instrumentation ──> M2 store/schema ──> M3 read: files/fstat/filelog/print
                                      ├──> M4 read: describe/annotate/diff/grep
                                      ├──> M5 listing streaming
                                      └──> M6 write paths/lazy history
M1 interim lazy revisions ────────────┘
M2–M6 ──> M7 remove whole-map load ──> M8 1M/10M acceptance
```

Hotspot queue:

1. M2 owns `metadata.rs` + the store interface; only it edits those until the
   interface lands.
2. M3/M4/M5/M6 are parallel read/write/listing issues; each owns its handler
   region and may not edit the store interface.
3. M7 owns the final State/cache wiring in `main.rs`.
4. M8 owns the harness/docs/evidence and the final gate.

Suggested issue titles:

- `[M0] Metadata instrumentation, flags and shadow-compare harness`
- `[M1] Lazy clean revisions and compact metadata strings`
- `[M2] Metadata store, schema indexes and migration`
- `[M3] Migrate files/fstat/filelog/print to the store`
- `[M4] Migrate describe/annotate/diff/grep/sizes`
- `[M5] Stream file listings and early -m`
- `[M6] Write paths with lazy revision history`
- `[M7] Remove whole-map load; cache/eviction and memory targets`
- `[M8] 1M/10M acceptance, backup/restore, parity and load`

A worker on M3 must not edit `metadata.rs`; if it needs a query, it opens a
`needs:decision` comment and the M2 owner adds the API in M2's branch (or a
small follow-up issue) before M3 proceeds.

## 13. Templates

Issue template: `.github/ISSUE_TEMPLATE/agent-task.yml`.
PR template: `.github/pull_request_template.md`.

Status comment skeleton:

```text
STATUS
done:
files:
tests:
next:
blockers:
```

PR skeleton:

```text
Closes #<issue>
Goal:
Non-goals:
Files owned:
Depends on:
Targeted checks:
Full gate:
Evidence:
Risks/residuals:
```
