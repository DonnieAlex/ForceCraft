#!/usr/bin/env python3
"""Create or repair the ForceCraft agent work board.

Idempotent by issue title: existing issues are reused, missing labels and the
milestone are created, and the metadata epic/workstreams, current listing
hotfix and external epics are linked.

Usage:
    python3 scripts/board-bootstrap.py [--claim-hotfix]
"""

from __future__ import annotations

import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import issueboard as ib  # noqa: E402

PLAN = (
    "https://github.com/{repo}/blob/master/docs/plans/metadata-scale-plan.md"
)
METHOD = (
    "https://github.com/{repo}/blob/master/docs/plans/parallel-work-methodology.md"
)
AGENTS = "https://github.com/{repo}/blob/master/AGENTS.md"


def task_body(
    repo: str,
    goal: str,
    non_goals: str,
    owns: str,
    off_limits: str,
    acceptance: str,
    depends: str,
    blocks: str = "—",
    evidence: str = "—",
) -> str:
    return f"""## Goal

{goal}

## Non-goals

{non_goals}

## Owns

{owns}

## Off-limits

{off_limits}

## Dependencies

- Depends on: {depends}
- Blocks: {blocks}

## Acceptance

{acceptance}

## Checks allowed

Targeted `cargo test`/`cargo check` for the owned files; no parity/load/GUI while
other workstreams are active.

## Evidence

{evidence}

## Protocol

Read [AGENTS.md]({AGENTS.format(repo=repo)}) and the
[methodology]({METHOD.format(repo=repo)}). Post `CLAIM` through
`scripts/issueboard.py` before editing; post `STATUS`, `BLOCKED` and `READY` at
the milestones. Do not merge; the orchestrator gates and merges.

Plan: {PLAN.format(repo=repo)}
"""


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--claim-hotfix",
        action="store_true",
        help="claim the current listing hotfix issue for the orchestrator",
    )
    args = parser.parse_args()

    repo = ib.repo()
    ib.setup(repo)
    existing = {
        issue["title"]: issue
        for issue in ib.request("GET", f"/repos/{repo}/issues?state=all&per_page=100")
    }

    def ensure(title: str, body: str, labels: list[str], milestone: str | None = None):
        if title in existing:
            return existing[title]
        payload = {"title": title, "body": body, "labels": labels}
        number = ib.milestone_number(repo, milestone) if milestone else None
        if number:
            payload["milestone"] = number
        issue = ib.request("POST", f"/repos/{repo}/issues", payload)
        existing[title] = issue
        print(f"created #{issue['number']:>3}  {title}")
        return issue

    def patch(number: int, body: str) -> None:
        ib.request("PATCH", f"/repos/{repo}/issues/{number}", {"body": body})

    # 1. Epic
    epic = ensure(
        "[EPIC] Metadata scale architecture (M0-M8)",
        task_body(
            repo,
            "Replace the whole-map metadata load and unconstrained listings with an "
            "indexed store and bounded caches; target <300 MiB startup at 1M rows and "
            "<1 GiB at 10M without parity regressions.",
            "Distributed metadata, multi-master, search service or wire-protocol "
            "changes; those are separate epics.",
            "`docs/plans/metadata-scale-plan.md`, the epic checklist and integration "
            "of child PRs.",
            "Child issue owned files; the orchestrator is the only merger.",
            "All M0-M8 acceptance criteria are met and evidence is linked here.",
            "—",
            "M0-M8",
            "docs/gui-parity/evidence/EV-010/",
        ),
        ["kind:epic", "area:metadata", "status:todo", "priority:P0", "needs:gate"],
        "Metadata scale",
    )

    # 2. Coordination issue
    coord = ensure(
        "[COORD] Agent work board protocol",
        f"""This issue is the board's front door for disconnected agents.

- Read [AGENTS.md]({AGENTS.format(repo=repo)}) first.
- Use `scripts/issueboard.py list/show` before editing; claim the issue before
  touching files.
- One issue = one branch = one worktree = one owner. Hotspots are serialized.
- Post `CLAIM`, `STATUS`, `BLOCKED`, `HANDOFF`, `READY`; the orchestrator gates
  and merges.
- Do not duplicate a claimed issue; ask on the issue or open a
  `needs:decision` comment.

Epic: #{epic["number"]}.
Methodology: {METHOD.format(repo=repo)}.
""",
        ["kind:task", "area:docs", "status:todo", "priority:P0"],
    )

    # 3. M0-M8
    m0 = ensure(
        "[M0] Metadata instrumentation, flags and shadow-compare harness",
        task_body(
            repo,
            "Add memory/save/listing metrics, feature flags for lazy revisions and "
            "the store, and a shadow-compare harness that checks legacy maps against "
            "store queries on a sample.",
            "No schema or behavior change in this issue.",
            "`Server/src/metadata.rs`, `Server/src/main.rs` (metrics/flags only), "
            "scripts/docs for the harness.",
            "Handlers and other owners' modules.",
            "Baseline and flags documented; harness runs on a seeded root; no parity "
            "change.",
            f"#{epic['number']}",
            "M1, M2",
            "docs/gui-parity/evidence/EV-010/116-m0-metrics",
        ),
        [
            "area:metadata", "kind:task", "status:todo", "priority:P0",
            "hotspot:metadata", "hotspot:main", "needs:gate",
        ],
        "Metadata scale",
    )

    m1 = ensure(
        "[M1] Lazy clean revisions and compact metadata strings",
        task_body(
            repo,
            "Drop clean single-revision histories from memory where the head is "
            "reconstructible, hydrate on demand for history commands, and reduce "
            "repeated action/type strings. Measure RSS and prove all read/write "
            "paths still work.",
            "No store/schema migration in this issue.",
            "`Server/src/metadata.rs`, `Server/src/main.rs` (file/revision access "
            "helpers and the listed command families).",
            "Store interface, listings, other owners' handlers.",
            "1M RSS reduction measured; filelog/print -a/diff/annotate/merge/"
            "integrate/resolve/submit tests pass; parity unchanged.",
            f"#{m0['number']}",
            "M6, M7",
            "docs/gui-parity/evidence/EV-010/117-m1-lazy-revisions",
        ),
        [
            "area:metadata", "kind:task", "status:todo", "priority:P1",
            "hotspot:metadata", "hotspot:main", "needs:gate",
        ],
        "Metadata scale",
    )

    m2 = ensure(
        "[M2] Metadata store, schema indexes and migration",
        task_body(
            repo,
            "Introduce the MetadataStore boundary, schema v2 indexes, prefix/"
            "wildcard/basename queries, write-through mutations, a bounded cache and "
            "the migration/backfill path.",
            "No read-command migration yet; no behavior change.",
            "`Server/src/metadata.rs` and the store interface; schema/migration "
            "tests.",
            "Handlers that consume the store (M3-M6) and the cache wiring (M7).",
            "Store API documented; migration verified against a seeded DB; legacy "
            "reads still work behind the flag; no parity change.",
            f"#{m0['number']}",
            "M3, M4, M5, M6",
            "docs/gui-parity/evidence/EV-010/118-m2-store",
        ),
        [
            "area:store", "area:metadata", "kind:task", "status:todo",
            "priority:P0", "hotspot:metadata", "needs:gate",
        ],
        "Metadata scale",
    )

    m3 = ensure(
        "[M3] Migrate files/fstat/filelog/print to the store",
        task_body(
            repo,
            "Serve the first read family from the store with bounded copies and "
            "correct ordering/access checks.",
            "Do not change the store interface; open a needs:decision if a query is "
            "missing.",
            "`Server/src/main.rs` regions for files, fstat, filelog and print.",
            "`Server/src/metadata.rs`, listings, other read families.",
            "Targeted commands at 1M O(matches); output parity; no whole-map clone.",
            f"#{m2['number']}",
            "M7, M8",
            "docs/gui-parity/evidence/EV-010/119-m3-reads",
        ),
        [
            "area:read", "kind:task", "status:todo", "priority:P1",
            "hotspot:main", "needs:gate",
        ],
        "Metadata scale",
    )

    m4 = ensure(
        "[M4] Migrate describe/annotate/diff/grep/sizes/dirs/where to the store",
        task_body(
            repo,
            "Serve the remaining read family from the store; keep text materialization "
            "and access checks unchanged.",
            "Do not change the store interface.",
            "`Server/src/main.rs` regions for the listed commands.",
            "store interface, listings, other read families.",
            "Output parity and targeted 1M latency; no whole-map clone.",
            f"#{m2['number']}",
            "M5, M7, M8",
            "docs/gui-parity/evidence/EV-010/120-m4-reads",
        ),
        [
            "area:read", "kind:task", "status:todo", "priority:P1",
            "hotspot:main", "needs:gate",
        ],
        "Metadata scale",
    )

    hotfix = ensure(
        "[Scale] Compact file-listing rows and 1M full-listing verification",
        task_body(
            repo,
            "`send_files` collected full `FileRecord`s (with revision histories) under "
            "the lock. At 1M rows and 300 concurrent full `files //depot/...` listings "
            "this reached a 186 GiB peak. Collect only the listing fields, verify "
            "single/10-concurrent full-listing memory, and record the result.",
            "No streaming/pagination protocol change; M5 owns the full streaming "
            "design.",
            "`Server/src/main.rs` `send_files` only, `Server/README.md`, evidence.",
            "`metadata.rs`, store interface, other handlers.",
            "Compact rows in place; 1M full-listing memory measured and reduced; "
            "parity + full gate green.",
            "—",
            "M5",
            "docs/gui-parity/evidence/EV-010/115-...",
        ),
        [
            "area:listings", "kind:task", "status:todo", "priority:P0",
            "hotspot:main", "needs:gate",
        ],
    )

    m5 = ensure(
        "[M5] Stream file listings and early -m",
        task_body(
            repo,
            "Stream compact listing rows, apply -m during query iteration and bound "
            "per-request memory for unconstrained listings.",
            "No wire-protocol pagination; no silent truncation without a message.",
            "`Server/src/main.rs` listing functions; listing tests.",
            "Store interface, other read families.",
            "Single/10/100 concurrent full listings have bounded memory; -m stops "
            "early; sorting/filters/access preserved; parity green.",
            f"#{m2['number']}, #{m4['number']}, #{hotfix['number']}",
            "M7, M8",
            "docs/gui-parity/evidence/EV-010/121-m5-listings",
        ),
        [
            "area:listings", "kind:task", "status:todo", "priority:P1",
            "hotspot:main", "needs:gate",
        ],
        "Metadata scale",
    )

    m6 = ensure(
        "[M6] Write paths with lazy revision history",
        task_body(
            repo,
            "Make submit/shelve/resolve/integrate/revert/undo/archive work with lazy "
            "histories and store-backed rows without regressing durability.",
            "No schema change; no group-commit rewrite.",
            "`Server/src/main.rs` write-path regions and their tests.",
            "`metadata.rs` store interface, read families.",
            "All write paths pass with lazy histories; group commit save counts/tests "
            "unchanged; parity green.",
            f"#{m2['number']}, #{m1['number']}",
            "M7, M8",
            "docs/gui-parity/evidence/EV-010/122-m6-writes",
        ),
        [
            "area:write", "kind:task", "status:todo", "priority:P1",
            "hotspot:main", "needs:gate",
        ],
        "Metadata scale",
    )

    m7 = ensure(
        "[M7] Remove whole-map load; cache/eviction and memory targets",
        task_body(
            repo,
            "Stop loading files/revisions into State at startup; keep specs/scalars "
            "and a bounded cache; implement eviction and memory metrics.",
            "No read/write handler changes beyond cache wiring.",
            "`Server/src/main.rs` State/cache wiring, `Server/src/metadata.rs` load.",
            "Handler logic owned by M3-M6.",
            "1M startup <300 MiB; 10M <1 GiB; restart/backup/parity green.",
            f"#{m3['number']}, #{m4['number']}, #{m5['number']}, #{m6['number']}",
            "M8",
            "docs/gui-parity/evidence/EV-010/123-m7-cache",
        ),
        [
            "area:store", "kind:task", "status:todo", "priority:P0",
            "hotspot:metadata", "hotspot:main", "needs:gate",
        ],
        "Metadata scale",
    )

    m8 = ensure(
        "[M8] 1M/10M acceptance, backup/restore, parity and load",
        task_body(
            repo,
            "Run the full acceptance matrix at 1M and 10M: startup, targeted reads, "
            "mixed load, restart, backup/restore, quotas, resolve and both parity "
            "matrices.",
            "No feature work; only acceptance and evidence.",
            "Harness scripts, load docs and evidence.",
            "Production code unless a gate failure is returned to the owning issue.",
            "All plan acceptance metrics met; evidence linked.",
            f"#{m3['number']}, #{m4['number']}, #{m5['number']}, #{m6['number']}, #{m7['number']}",
            "—",
            "docs/gui-parity/evidence/EV-010/124-m8-acceptance",
        ),
        [
            "area:metadata", "kind:task", "status:todo", "priority:P0",
            "needs:gate",
        ],
        "Metadata scale",
    )

    # 4. External epics
    e2 = ensure(
        "[E2] fcc-only download resume",
        task_body(
            repo,
            "Add an fcc/GUI-only resume capability so interrupted downloads restart "
            "from an offset without changing official p4 behavior.",
            "No official-client range advertisement; no server-side buffering of "
            "whole assets.",
            "Client session/net, server resume handler, protocol capability, tests.",
            "Metadata store and listings.",
            "Interrupted 1 GiB/100 GiB transfer resumes; digest/size verify; stale/"
            "wrong offset rejected; official p4 still restarts.",
            "—",
            "—",
            "docs/gui-parity/evidence/EV-010/131-download-resume",
        ),
        ["area:protocol", "kind:task", "status:todo", "priority:P2", "needs:gate"],
    )

    e3 = ensure(
        "[E3] Certificate revocation (CRL/OCSP)",
        task_body(
            repo,
            "Fail closed on revoked client certificates using a cached CRL or OCSP "
            "with explicit refresh and offline override.",
            "No change to the TOFU pinning model for servers.",
            "TLS verification module, cert-map load/reload, tests with a local CA.",
            "Metadata store and resolve work.",
            "Revoked leaf rejected; stale/absent CRL policy documented; local CA test; "
            "no secrets in logs.",
            "—",
            "—",
            "docs/gui-parity/evidence/EV-010/126-crl",
        ),
        ["area:security", "kind:task", "status:todo", "priority:P2", "needs:gate"],
    )

    # Update the epic with links
    patch(
        epic["number"],
        task_body(
            repo,
            "Replace the whole-map metadata load and unconstrained listings with an "
            "indexed store and bounded caches; target <300 MiB startup at 1M rows and "
            "<1 GiB at 10M without parity regressions.",
            "Distributed metadata, multi-master, search service or wire-protocol "
            "changes; those are separate epics.",
            "Plan, acceptance and integration of the child PRs.",
            "Child issue owned files; the orchestrator is the only merger.",
            "All M0-M8 acceptance criteria are met and evidence is linked here.",
            "—",
            "—",
            "docs/gui-parity/evidence/EV-010/",
        )
        + f"""
## Workstreams

- [#{m0['number']}] M0 instrumentation/flags/shadow harness
- [#{m1['number']}] M1 lazy clean revisions/compact strings
- [#{m2['number']}] M2 store/schema/indexes/migration
- [#{m3['number']}] M3 files/fstat/filelog/print
- [#{m4['number']}] M4 describe/annotate/diff/grep/sizes/dirs/where
- [#{m5['number']}] M5 listing streaming/early -m
- [#{m6['number']}] M6 write paths/lazy history
- [#{m7['number']}] M7 remove whole-map load/cache
- [#{m8['number']}] M8 1M/10M acceptance

Coordination: #{coord['number']}. Current listing hotfix: #{hotfix['number']}.
External: #{e2['number']} download resume, #{e3['number']} CRL/OCSP.
""",
    )

    # 5. Claim the hotfix if requested
    if args.claim_hotfix:
        comments = ib.request(
            "GET", f"/repos/{repo}/issues/{hotfix['number']}/comments?per_page=100"
        )
        if not any("CLAIM" in (c.get("body") or "") for c in comments):
            text = (
                "CLAIM\n"
                "owner: Orchestrator (DonnieAlex)\n"
                f"branch: issue/{hotfix['number']}-compact-listings (to be created)\n"
                "worktree: main (orchestrator integration)\n"
                "plan: compact send_files rows; measure 1M single/10 concurrent full "
                "listings; record evidence; gate and merge.\n"
                "eta: 2026-11-29\n"
                "gate: targeted now; full gate on PR"
            )
            ib.comment(repo, hotfix["number"], text)
            ib.remove_label(repo, hotfix["number"], "status:todo")
            ib.add_labels(repo, hotfix["number"], ["status:in-progress"])
            me = ib.request("GET", "/user")["login"]
            ib.request(
                "POST",
                f"/repos/{repo}/issues/{hotfix['number']}/assignees",
                {"assignees": [me]},
            )
            print(f"claimed #{hotfix['number']} (compact listings)")

    print("\nBoard ready:")
    for issue in ib.request("GET", f"/repos/{repo}/issues?state=open&per_page=100"):
        print(f"  #{issue['number']:>3}  {issue['title']}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
