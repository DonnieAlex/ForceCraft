#!/usr/bin/env python3
"""GitHub issue-board helper for disconnected agents.

Uses the repository's git credential for github.com (or GH_TOKEN/GITHUB_TOKEN)
and the GitHub REST API. It never prints the token.

Typical flow:
    python3 scripts/issueboard.py list
    python3 scripts/issueboard.py show 12
    python3 scripts/issueboard.py claim 12 --branch issue/12-foo --worktree ../fc-wt-12 \
        --plan "..." --eta "2026-12-05" --assign
    python3 scripts/issueboard.py status 12 --body "done: ..." 
    python3 scripts/issueboard.py blocked 12 --reason "needs #9" --needs "#9"
    python3 scripts/issueboard.py ready 12 --pr 34 --evidence docs/...
    python3 scripts/issueboard.py close 12
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from functools import lru_cache
import urllib.error
import urllib.parse
import urllib.request

API = "https://api.github.com"


@lru_cache(maxsize=1)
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
    raise SystemExit("issueboard: no GitHub token; set GH_TOKEN or configure git credentials")


def repo() -> str:
    explicit = os.environ.get("GH_REPO")
    if explicit:
        return explicit
    proc = subprocess.run(
        ["git", "remote", "get-url", "origin"], text=True, capture_output=True
    )
    url = proc.stdout.strip()
    match = re.search(r"github\.com[:/]([^/]+)/([^/\s]+?)(?:\.git)?$", url)
    if not match:
        raise SystemExit(f"issueboard: cannot parse GitHub repo from {url!r}")
    return f"{match.group(1)}/{match.group(2)}"


def request(method: str, path: str, data: dict | None = None, allow_missing: bool = False):
    body = json.dumps(data).encode() if data is not None else None
    req = urllib.request.Request(
        API + path,
        data=body,
        method=method,
        headers={
            "Authorization": f"token {token()}",
            "Accept": "application/vnd.github+json",
            "Content-Type": "application/json",
            "User-Agent": "forcecraft-issueboard",
        },
    )
    try:
        with urllib.request.urlopen(req) as response:
            payload = response.read()
            return json.loads(payload) if payload else None
    except urllib.error.HTTPError as error:
        if allow_missing and error.code == 404:
            return None
        detail = error.read().decode(errors="replace")
        print(f"issueboard: {method} {path}: HTTP {error.code}: {detail[:600]}", file=sys.stderr)
        raise SystemExit(1)


def label_names(issue: dict) -> list[str]:
    return [label["name"] for label in issue.get("labels", [])]


def print_issue(issue: dict) -> None:
    labels = ",".join(label_names(issue)) or "-"
    print(f"#{issue['number']:>4} [{issue['state']}] {labels}  {issue['title']}")


def body_from(args) -> str:
    if getattr(args, "body_file", None):
        with open(args.body_file, encoding="utf-8") as handle:
            return handle.read()
    return getattr(args, "body", None) or ""


def add_labels(repo_name: str, number: int, labels: list[str]) -> None:
    if labels:
        request("POST", f"/repos/{repo_name}/issues/{number}/labels", {"labels": labels})


def remove_label(repo_name: str, number: int, label: str) -> None:
    request(
        "DELETE",
        f"/repos/{repo_name}/issues/{number}/labels/{urllib.parse.quote(label)}",
        allow_missing=True,
    )


def comment(repo_name: str, number: int, text: str) -> None:
    request("POST", f"/repos/{repo_name}/issues/{number}/comments", {"body": text})


def milestone_number(repo_name: str, title: str | None) -> int | None:
    if not title:
        return None
    for milestone in request("GET", f"/repos/{repo_name}/milestones?state=all"):
        if milestone["title"] == title:
            return milestone["number"]
    raise SystemExit(f"issueboard: milestone {title!r} not found; run setup")


def setup(repo_name: str) -> None:
    labels = {
        "area:metadata": "1D76DB", "area:store": "1D76DB", "area:read": "1D76DB",
        "area:write": "1D76DB", "area:listings": "1D76DB", "area:proxy": "5319E7",
        "area:replication": "5319E7", "area:gui": "5319E7", "area:docs": "5319E7",
        "area:security": "D93F0B", "area:protocol": "5319E7",
        "kind:epic": "6F42C1", "kind:task": "0E8A16", "kind:spike": "FBCA04",
        "kind:bug": "D73A4A",
        "status:todo": "EDEDED", "status:claimed": "FBCA04",
        "status:in-progress": "1D76DB", "status:blocked": "D93F0B",
        "status:review": "6F42C1", "status:done": "0E8A16", "status:stale": "808080",
        "priority:P0": "B60205", "priority:P1": "D93F0B", "priority:P2": "FBCA04",
        "priority:P3": "C2E0C6",
        "hotspot:main": "D93F0B", "hotspot:metadata": "D93F0B", "hotspot:lib": "D93F0B",
        "needs:gate": "FBCA04", "needs:decision": "FBCA04", "needs:design": "FBCA04",
        "clean-room": "5319E7", "security": "D93F0B", "compat": "5319E7",
    }
    existing = {
        label["name"]
        for label in request("GET", f"/repos/{repo_name}/labels?per_page=100")
    }
    for name, color in labels.items():
        if name in existing:
            continue
        request("POST", f"/repos/{repo_name}/labels", {"name": name, "color": color})
    milestones = {m["title"] for m in request("GET", f"/repos/{repo_name}/milestones?state=all")}
    if "Metadata scale" not in milestones:
        request("POST", f"/repos/{repo_name}/milestones", {"title": "Metadata scale"})
    print("issueboard: labels/milestone ready")


def cmd_list(repo_name: str, args) -> None:
    state = args.state
    issues = request("GET", f"/repos/{repo_name}/issues?state={state}&per_page=100")
    if not issues:
        print("(no issues)")
        return
    for issue in issues:
        print_issue(issue)


def cmd_show(repo_name: str, args) -> None:
    issue = request("GET", f"/repos/{repo_name}/issues/{args.number}")
    print(f"#{issue['number']} {issue['title']}")
    print(f"state: {issue['state']}  labels: {', '.join(label_names(issue)) or '-'}")
    print(f"assignees: {', '.join(a['login'] for a in issue.get('assignees', [])) or '-'}")
    print()
    print(issue.get("body") or "")
    comments = request("GET", f"/repos/{repo_name}/issues/{args.number}/comments?per_page=100")
    for item in comments:
        print(f"\n--- {item['user']['login']} ---\n{item.get('body') or ''}")


def cmd_create(repo_name: str, args) -> None:
    payload = {
        "title": args.title,
        "body": body_from(args),
        "labels": [label for label in (args.label or [])],
    }
    milestone = milestone_number(repo_name, args.milestone)
    if milestone:
        payload["milestone"] = milestone
    issue = request("POST", f"/repos/{repo_name}/issues", payload)
    print_issue(issue)


def cmd_comment(repo_name: str, args) -> None:
    comment(repo_name, args.number, body_from(args))
    print(f"issueboard: commented on #{args.number}")


def cmd_claim(repo_name: str, args) -> None:
    owner = args.owner or os.environ.get("GH_OWNER") or "unassigned"
    text = (
        "CLAIM\n"
        f"owner: {owner}\n"
        f"branch: {args.branch or '-'}\n"
        f"worktree: {args.worktree or '-'}\n"
        f"plan: {args.plan or '-'}\n"
        f"eta: {args.eta or '-'}\n"
        "gate: targeted now; full gate on PR"
    )
    comment(repo_name, args.number, text)
    remove_label(repo_name, args.number, "status:todo")
    add_labels(repo_name, args.number, ["status:claimed"])
    if args.assign:
        me = request("GET", "/user")["login"]
        request("POST", f"/repos/{repo_name}/issues/{args.number}/assignees", {"assignees": [me]})
    print(f"issueboard: claimed #{args.number}")


def cmd_status(repo_name: str, args) -> None:
    comment(repo_name, args.number, "STATUS\n" + body_from(args))
    remove_label(repo_name, args.number, "status:claimed")
    remove_label(repo_name, args.number, "status:blocked")
    add_labels(repo_name, args.number, ["status:in-progress"])


def cmd_blocked(repo_name: str, args) -> None:
    text = f"BLOCKED\nreason: {args.reason}\nneeds: {args.needs or '-'}\n" + body_from(args)
    comment(repo_name, args.number, text)
    add_labels(repo_name, args.number, ["status:blocked"])


def cmd_ready(repo_name: str, args) -> None:
    text = (
        "READY\n"
        f"pr: {args.pr or '-'}\n"
        f"commit: {args.commit or '-'}\n"
        f"evidence: {args.evidence or '-'}\n"
        + body_from(args)
    )
    comment(repo_name, args.number, text)
    remove_label(repo_name, args.number, "status:in-progress")
    add_labels(repo_name, args.number, ["status:review"])


def cmd_label(repo_name: str, args) -> None:
    add_labels(repo_name, args.number, [x for x in (args.add or "").split(",") if x])
    for label in (args.remove or "").split(","):
        if label:
            remove_label(repo_name, args.number, label)


def cmd_close(repo_name: str, args) -> None:
    if args.body or args.body_file:
        comment(repo_name, args.number, body_from(args))
    request("PATCH", f"/repos/{repo_name}/issues/{args.number}", {"state": "closed"})
    print(f"issueboard: closed #{args.number}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--repo", help="owner/repo (default: origin)")
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("setup", help="create the recommended labels/milestone")
    p.set_defaults(func=lambda r, a: setup(r))

    p = sub.add_parser("list", help="list issues")
    p.add_argument("--state", choices=["open", "closed", "all"], default="open")
    p.set_defaults(func=cmd_list)

    p = sub.add_parser("show", help="show an issue and its comments")
    p.add_argument("number", type=int)
    p.set_defaults(func=cmd_show)

    p = sub.add_parser("create", help="create an issue")
    p.add_argument("--title", required=True)
    p.add_argument("--body")
    p.add_argument("--body-file")
    p.add_argument("--label", action="append")
    p.add_argument("--milestone")
    p.set_defaults(func=cmd_create)

    p = sub.add_parser("comment", help="post a comment")
    p.add_argument("number", type=int)
    p.add_argument("--body")
    p.add_argument("--body-file")
    p.set_defaults(func=cmd_comment)

    p = sub.add_parser("claim", help="post CLAIM and mark status:claimed")
    p.add_argument("number", type=int)
    p.add_argument("--owner")
    p.add_argument("--branch")
    p.add_argument("--worktree")
    p.add_argument("--plan")
    p.add_argument("--eta")
    p.add_argument("--assign", action="store_true")
    p.set_defaults(func=cmd_claim)

    p = sub.add_parser("status", help="post STATUS and mark in-progress")
    p.add_argument("number", type=int)
    p.add_argument("--body")
    p.add_argument("--body-file")
    p.set_defaults(func=cmd_status)

    p = sub.add_parser("blocked", help="post BLOCKED and add status:blocked")
    p.add_argument("number", type=int)
    p.add_argument("--reason", required=True)
    p.add_argument("--needs")
    p.add_argument("--body")
    p.add_argument("--body-file")
    p.set_defaults(func=cmd_blocked)

    p = sub.add_parser("ready", help="post READY and mark status:review")
    p.add_argument("number", type=int)
    p.add_argument("--pr")
    p.add_argument("--commit")
    p.add_argument("--evidence")
    p.add_argument("--body")
    p.add_argument("--body-file")
    p.set_defaults(func=cmd_ready)

    p = sub.add_parser("label", help="add/remove labels")
    p.add_argument("number", type=int)
    p.add_argument("--add")
    p.add_argument("--remove")
    p.set_defaults(func=cmd_label)

    p = sub.add_parser("close", help="close an issue, optionally with a comment")
    p.add_argument("number", type=int)
    p.add_argument("--body")
    p.add_argument("--body-file")
    p.set_defaults(func=cmd_close)

    args = parser.parse_args()
    repo_name = args.repo or repo()
    args.func(repo_name, args)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
