#!/usr/bin/env python3
"""Recalculate website/status.json from the GitHub issue board.

The site polls website/status.json. This tool rebuilds that file from live
issue state so a status round is one command instead of hand editing JSON.

Rules (kept deliberately simple and conservative):

- P0, P1 and P2 are the issues whose titles start with ``[GUI P0-``,
  ``[GUI P1-`` and ``[GUI P2-``. The count is issue-based, not line-based.
- An issue is complete when it is closed. By default ``status:claimed``,
  ``status:review`` and ``status:in-progress`` also count as complete, matching
  the "work in flight is counted as done" convention used for the round report.
  Pass ``--closed-only`` for the strict count.
- Metadata M0-M8 are read from the status table in
  ``docs/plans/metadata-scale-plan.md``. A milestone counts only when its
  status starts with ``Done``. ``Partial`` is not counted; the site's detail
  sentence explains what is still outstanding.

Usage:

    python3 website/tools/update-status.py
    python3 website/tools/update-status.py --dry-run
    python3 website/tools/update-status.py --closed-only
    python3 website/tools/update-status.py --self-test

The GitHub token comes from GH_TOKEN, GITHUB_TOKEN or the git credential for
github.com. The repository comes from GH_REPO or the origin remote. The script
never prints the token.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import math
import os
import re
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

API = "https://api.github.com"
ROOT = Path(__file__).resolve().parents[2]
DEFAULT_OUTPUT = ROOT / "website" / "status.json"
PLAN = ROOT / "docs" / "plans" / "metadata-scale-plan.md"

ORDER = ("p0", "p1", "metadata", "p2")

DEFAULT_DETAIL = {
    "p0": (
        "Submit, shelve, resolve, settings, layout, delete routing, filters and "
        "keyboard selection are live-verified."
    ),
    "p1": (
        "All P0 and P1 live-verification rows are complete; the remaining work "
        "is the advanced P2 surface."
    ),
    "metadata": "M0–M7 done. M8 is partial: 10M accepted, parity rerun outstanding.",
    "p2": (
        "All P2 rows are closed: supported surfaces are live-verified, and "
        "unsupported ones are explicit. Clone/fetch/push, hosted search/review "
        "and OS association registration remain intentionally unsupported or partial."
    ),
}


def token() -> str:
    for name in ("GH_TOKEN", "GITHUB_TOKEN"):
        value = os.environ.get(name)
        if value:
            return value
    env = dict(os.environ)
    env["GIT_TERMINAL_PROMPT"] = "0"
    proc = subprocess.run(
        ["git", "credential", "fill"],
        input="protocol=https\nhost=github.com\n\n",
        text=True,
        capture_output=True,
        env=env,
    )
    for line in proc.stdout.splitlines():
        if line.startswith("password="):
            return line.split("=", 1)[1]
    raise SystemExit(
        "update-status: no GitHub token; set GH_TOKEN or configure git credentials"
    )


def repo_slug(explicit: str | None = None) -> str:
    if explicit:
        return explicit
    env = os.environ.get("GH_REPO")
    if env:
        return env
    proc = subprocess.run(
        ["git", "remote", "get-url", "origin"], text=True, capture_output=True
    )
    url = proc.stdout.strip()
    match = re.search(r"github\.com[:/]([^/]+)/([^/\s]+?)(?:\.git)?$", url)
    if not match:
        raise SystemExit(f"update-status: cannot parse repository from {url!r}")
    return f"{match.group(1)}/{match.group(2)}"


def api_json(path: str, token_value: str, params: dict[str, str] | None = None):
    url = f"{API}{path}"
    if params:
        url = f"{url}?{urllib.parse.urlencode(params)}"
    request = urllib.request.Request(
        url,
        headers={
            "Authorization": f"token {token_value}",
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
            "User-Agent": "forcecraft-website-status",
        },
    )
    try:
        with urllib.request.urlopen(request) as response:
            return json.load(response)
    except urllib.error.HTTPError as error:
        detail = error.read().decode("utf-8", "replace")[:300]
        if error.code in (401, 403):
            raise SystemExit(
                "update-status: GitHub rejected the request (token, permission or "
                f"rate limit): {error.code} {detail}"
            ) from error
        raise SystemExit(f"update-status: GitHub API error {error.code}: {detail}") from error


def fetch_issues(repo: str, token_value: str) -> list[dict]:
    issues: list[dict] = []
    page = 1
    while True:
        batch = api_json(
            f"/repos/{repo}/issues",
            token_value,
            {"state": "all", "per_page": "100", "page": str(page)},
        )
        if not batch:
            break
        issues.extend(item for item in batch if "pull_request" not in item)
        if len(batch) < 100:
            break
        page += 1
    return issues


def labels_of(issue: dict) -> set[str]:
    return {label.get("name", "") for label in issue.get("labels", [])}


def gui_group(issue: dict) -> str | None:
    match = re.match(r"^\[GUI (P[012])-", issue.get("title", ""))
    return match.group(1).lower() if match else None


def percent(done: float, total: float) -> int:
    if total <= 0:
        raise ValueError("cannot compute a percentage with an empty group")
    return int(math.floor(100.0 * done / total + 0.5))


def classify(issues: list[dict], closed_only: bool = False) -> dict[str, dict]:
    groups: dict[str, list[dict]] = {"p0": [], "p1": [], "p2": []}
    for issue in issues:
        group = gui_group(issue)
        if group:
            groups[group].append(issue)

    result: dict[str, dict] = {}
    for key, items in groups.items():
        total = len(items)
        if total == 0:
            raise SystemExit(f"update-status: no {key.upper()} issues found")
        in_flight = 0
        done = 0
        for issue in items:
            if issue.get("state") == "closed":
                done += 1
                continue
            labels = labels_of(issue)
            if not closed_only and (
                {"status:claimed", "status:review", "status:in-progress"} & labels
            ):
                in_flight += 1
                done += 1
        result[key] = {
            "done": done,
            "total": total,
            "in_flight": in_flight,
            "percent": percent(done, total),
        }
    return result


def metadata_points(plan_text: str) -> tuple[int, int]:
    scores: dict[int, int] = {}
    for line in plan_text.splitlines():
        match = re.match(r"^\|\s*M([0-8])\s*\|\s*([^|]+?)\s*\|", line)
        if not match:
            continue
        status = match.group(2).strip().lower()
        scores[int(match.group(1))] = 1 if status.startswith("done") else 0
    if set(scores) != set(range(9)):
        raise SystemExit(
            "update-status: could not read all M0-M8 rows from "
            "docs/plans/metadata-scale-plan.md"
        )
    return sum(scores.values()), 9


def load_existing(path: Path) -> dict:
    try:
        return json.loads(path.read_text())
    except (FileNotFoundError, json.JSONDecodeError):
        return {}


def build_status(
    issues: list[dict],
    plan_text: str,
    existing: dict,
    closed_only: bool = False,
) -> dict:
    parity = classify(issues, closed_only=closed_only)
    points, milestone_total = metadata_points(plan_text)

    areas: dict[str, dict] = {}
    for key in ORDER:
        old = existing.get("areas", {}).get(key, {})
        detail = old.get("detail") if isinstance(old.get("detail"), str) else None
        if not detail:
            detail = DEFAULT_DETAIL[key]

        if key == "metadata":
            areas[key] = {
                "percent": percent(points, milestone_total),
                "detail": detail,
                "done": points,
                "total": milestone_total,
            }
        else:
            areas[key] = {
                "percent": parity[key]["percent"],
                "detail": detail,
                "done": parity[key]["done"],
                "total": parity[key]["total"],
                "in_flight": parity[key]["in_flight"],
            }

    return {
        "schema": 1,
        "updated": dt.datetime.now(dt.timezone.utc)
        .replace(microsecond=0)
        .isoformat()
        .replace("+00:00", "Z"),
        "areas": areas,
    }


def render(status: dict) -> str:
    return json.dumps(status, indent=2, ensure_ascii=False) + "\n"


def summary(status: dict, closed_only: bool) -> str:
    modes = "closed + claimed/review" if not closed_only else "closed only"
    lines = [f"mode: {modes}"]
    for key in ORDER:
        area = status["areas"][key]
        extra = ""
        if key == "metadata":
            extra = " (partial M8 not counted)"
        elif area.get("in_flight"):
            extra = f", {area['in_flight']} in flight"
        lines.append(
            f"{key:8} {area['done']}/{area['total']}  {area['percent']:3}%{extra}"
        )
    return "\n".join(lines)


def self_test() -> None:
    issues = [
        {"number": 1, "title": "[GUI P0-1] one", "state": "closed", "labels": []},
        {
            "number": 2,
            "title": "[GUI P0-2] two",
            "state": "open",
            "labels": [{"name": "status:claimed"}],
        },
        {"number": 3, "title": "[GUI P1-1] one", "state": "closed", "labels": []},
        {
            "number": 4,
            "title": "[GUI P1-2] two",
            "state": "open",
            "labels": [{"name": "status:review"}],
        },
        {
            "number": 5,
            "title": "[GUI P1-3] three",
            "state": "open",
            "labels": [{"name": "status:todo"}],
        },
        {"number": 6, "title": "[GUI P2-1] one", "state": "open", "labels": []},
    ]
    in_flight = classify(issues)
    assert in_flight["p0"]["percent"] == 100, in_flight
    assert in_flight["p1"] == {
        "done": 2,
        "total": 3,
        "in_flight": 1,
        "percent": 67,
    }, in_flight
    assert in_flight["p2"]["percent"] == 0, in_flight

    strict = classify(issues, closed_only=True)
    assert strict["p1"]["done"] == 1 and strict["p1"]["percent"] == 33, strict

    plan = "\n".join(
        f"| M{i} | {'Partial (x)' if i == 8 else 'Done'} | x |" for i in range(9)
    )
    points, total = metadata_points(plan)
    assert (points, total) == (8, 9), (points, total)
    assert percent(points, total) == 89

    print("self-test: ok")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", help="owner/name (default: GH_REPO or origin)")
    parser.add_argument(
        "--output",
        type=Path,
        default=DEFAULT_OUTPUT,
        help=f"output path (default: {DEFAULT_OUTPUT})",
    )
    parser.add_argument(
        "--closed-only",
        action="store_true",
        help="do not count claimed/review issues as complete",
    )
    parser.add_argument("--dry-run", action="store_true", help="print, do not write")
    parser.add_argument("--self-test", action="store_true", help="run internal checks")
    parser.add_argument("--quiet", action="store_true", help="suppress the summary")
    args = parser.parse_args(argv)

    if args.self_test:
        self_test()
        return 0

    repo = repo_slug(args.repo)
    issues = fetch_issues(repo, token())
    plan_text = PLAN.read_text()
    existing = load_existing(args.output)
    status = build_status(
        issues,
        plan_text,
        existing,
        closed_only=args.closed_only,
    )
    text = render(status)

    if args.dry_run:
        sys.stdout.write(text)
        return 0

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(text)
    if not args.quiet:
        print(summary(status, args.closed_only))
        print(f"wrote {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
