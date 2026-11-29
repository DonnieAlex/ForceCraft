# AGENTS.md

This file is the entry point for AI agents and human contributors working on
ForceCraft. Read it before editing anything. It points to the operational
documents and defines the non-negotiable workflow.

## 1. Read first

- [`docs/orchestration-ruleset.md`](docs/orchestration-ruleset.md) — roles,
  exact overrides, concurrency, lifecycle, gates and the `[FIXED]`/`[PENDING]`
  reporting convention.
- [`docs/plans/parallel-work-methodology.md`](docs/plans/parallel-work-methodology.md)
  — one issue = one branch = one worktree = one owner, hotspot files,
  GitHub Issues as the handoff bus, CLAIM/STATUS/BLOCKED/READY, takeover.
- [`docs/plans/metadata-scale-plan.md`](docs/plans/metadata-scale-plan.md) —
  the current weeks-long metadata/listings architecture plan and issue graph.
- [`docs/server-security.md`](docs/server-security.md) — trust boundaries,
  replication, audit, TLS, workspace I/O.
- [`docs/gui-parity/README.md`](docs/gui-parity/README.md) — UI status and
  acceptance evidence.
- [`docs/plans/README.md`](docs/plans/README.md) — index of long-running plans.

## 2. Non-negotiable workflow

1. **Check the board before any edit.** List open issues and read the ones near
   your task. Do not start work that another owner has claimed.
2. **Claim before editing.** Post a structured `CLAIM` comment through
   `scripts/issueboard.py claim` (or the GitHub UI) with owner, branch,
   worktree, plan and ETA. The claim is the coordination signal.
3. **One issue = one branch = one worktree = one owner.** Work in your own
   worktree; never edit another owner's files or a hotspot owned by another
   issue.
4. **Post status at milestones.** `STATUS` at start/first slice, `BLOCKED`
   immediately when stuck, `HANDOFF` if ownership changes, `READY` when the PR
   is open.
5. **Targeted checks only for agents.** Owners run the tests for their files.
   The orchestrator/reviewer runs the full gate and merges.
6. **Do not merge.** Open a PR that closes the issue; the orchestrator gates
   and merges in dependency order.
7. **No secrets, credentials, private keys, vendor code or copied assets** in
   issues, branches, evidence or logs.
8. **Leave the tree clean.** No background servers, test processes, stray
   artifacts or generated caches in the commit.

If the board is unreachable (no token/credential), stop and ask the
maintainer. Do not edit unclaimed work.

Board front door: https://github.com/DonnieAlex/ForceCraft/issues/2
(metadata epic: https://github.com/DonnieAlex/ForceCraft/issues/1).
Claimed work is visible in the issue labels and CLAIM comments; do not start a
claimed issue or duplicate its files.

## 3. Issue board commands

The repository may not have `gh` installed. `scripts/issueboard.py` uses the
git credential for `github.com` (or `GH_TOKEN`/`GITHUB_TOKEN`) and the REST API;
it never prints the token.

```sh
python3 scripts/issueboard.py list                 # open issues and labels
python3 scripts/issueboard.py show 12              # body + comments
python3 scripts/issueboard.py claim 12 \
  --owner "agent-name" --branch issue/12-slug \
  --worktree ../fc-wt-12 --plan "..." --eta 2026-12-05 --assign
python3 scripts/issueboard.py status 12 --body "done: ...\ntests: ...\nnext: ..."
python3 scripts/issueboard.py blocked 12 --reason "needs #9" --needs "#9"
python3 scripts/issueboard.py ready 12 --pr 34 --evidence docs/...
python3 scripts/issueboard.py pr create --head issue/12-slug --title "..." --body-file ...
python3 scripts/issueboard.py pr checks 34 --wait 1800
python3 scripts/issueboard.py pr merge 34 --method auto --delete-branch
python3 scripts/issueboard.py fixed 12 --pr 34 --delete-branch issue/12-slug \
  --local-branch issue/12-slug --worktree ../fc-wt-12
python3 scripts/issueboard.py setup                # labels/milestone (once)
```

Issue and PR templates:
`.github/ISSUE_TEMPLATE/agent-task.yml`, `.github/pull_request_template.md`.

## 4. Branch, PR and merge

**Every agent works in a dedicated branch. Never edit or commit directly to
the default branch (`master` here, `main` elsewhere). Never rebase and never
force-push. EVER.**

```sh
git fetch origin
git worktree add ../fc-wt-<issue> -b issue/<issue>-<slug> origin/master
cd ../fc-wt-<issue>
# edit only your issue's owned paths
git add <paths>
git commit -m "..."      # imperative subject + evidence
git push -u origin issue/<issue>-<slug>

python3 scripts/issueboard.py pr create --head issue/<issue>-<slug> \
  --base master --title "<issue title>" --body-file .github/pull_request_template.md
python3 scripts/issueboard.py pr checks <pr> --wait 1800
```

- If the branch needs new mainline work, **merge** `origin/master` into it:
  `git merge origin/master`. Never rebase, never force-push.
- Monitor the PR build. **Green:** do nothing further; post `READY` with the PR,
  head commit and evidence, then report to the orchestrator.
- **Red:** fix the failure on the same branch, add commits, push, re-run the
  build. Do not merge, bypass checks or force-push.
- Agents never merge. The orchestrator groups PRs by logical contribution and
  dependency, and merges a group only when every PR is green and reviewed.
- Merge method: **squash and merge** for a PR with multiple commits; **merge**
  for a single-commit PR. `pr merge --method auto` implements the choice.
- After merge: post `FIXED` with the PR and merge SHA, add `status:done`, close
  the issue, delete the remote branch, and remove the local worktree/branch if
  it exists on this machine (`git worktree remove`, `git branch -D`,
  `git worktree prune`). `scripts/issueboard.py fixed` does the board and
  remote parts; pass `--local-branch`/`--worktree` for local cleanup.
- Long-lived work uses feature flags so partial work can merge behind an
  off-by-default switch.

## 5. File ownership and hotspots

Every issue lists `owns` and `off_limits`. One owner per file at a time.

Current hotspots (single writer at a time):

- `Server/src/main.rs`
- `Server/src/lib.rs`
- `Server/src/metadata.rs`
- `Cargo.lock`
- the parity harness and shared docs

If your issue needs a hotspot, coordinate on the issue (`needs:decision`) or
extract the shared interface first. Do not edit a hotspot owned by another
issue, even if the change looks small.

## 6. Build, test and gate

Owner checks (targeted):

```sh
cargo test -p forcecraft <filter>
cargo check -p forcecraft
cargo test -p forcecraft-gui
```

Full gate (orchestrator/reviewer only):

```sh
cargo test --workspace
cargo build --release -p forcecraft --bins
cargo build --release -p forcecraft-gui
./scripts/parity-client.sh
P4D_BIN=/home/alessio/OpenCodeProjects/p4d/helix-core-server_x86_64/p4d \
  ./scripts/parity-server.sh
```

Baseline at 2026-11-29: 10 suites, 265 server tests, 16 GUI tests, client parity
69/69, server parity 81/81. Update the counts when the suites or matrix grow.

Performance or transfer work adds a before/after measurement and a live check.
Every behavioral claim gets numbered evidence under
`docs/gui-parity/evidence/EV-010/`.

## 7. Status language

- `[FIXED]` — implemented, committed, pushed and verified at the current HEAD.
- `[PENDING]` — known gap, in-flight work or anything not yet gated.
- Tag list titles and items; verification/measurement sections carry no tag.
- Never present in-flight work as fixed. Distinguish "implemented" from
  "gated and committed".

## 8. Clean-room and branding

No vendor code, icons, stylesheets, translations or copied assets. In prose call
the vendor implementation **reference software**, **reference client** or
**reference server**. Compatibility-only exceptions: command/protocol strings
such as `p4`, `fcc`, environment identifiers and verbatim command output.

## 9. Definition of done

- Issue acceptance met, including failure paths and compatibility.
- Tests added/updated; targeted checks and the full gate green.
- Evidence recorded; docs and counts updated.
- PR green, reviewed and merged; no out-of-scope files; no stray processes.
- Issue marked FIXED/`status:done` and closed; remote and local branches/
  worktrees removed.

## 10. Overrides

The user's instructions override this document exactly as stated. Do not
reinterpret an override against older rules or machine capacity; the user owns
issuing further overrides.
