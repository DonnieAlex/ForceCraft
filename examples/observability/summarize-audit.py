#!/usr/bin/env python3
"""Summarize ForceCraft audit JSONL files and render a local HTML dashboard.

The input is one or more newline-delimited JSON files, or `-` for standard
input. The output is a text summary on stdout and, with `--html`, a
self-contained page with inline CSS. There is no hosted service, no external
script or font, and no credential handling.

The summary is diagnostic. It counts what the audit lines say; it does not
prove that an operation was authorized or that the collector received every
line.
"""

from __future__ import annotations

import argparse
import html
import json
import os
import sys
import tempfile
import time
from collections import Counter
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Iterable, TextIO

REQUIRED_FIELDS = ("time", "user", "client", "func", "ip", "args", "result")
FIELD_TYPES = {
    "time": (int, float),
    "user": str,
    "client": str,
    "func": str,
    "ip": str,
    "args": str,
    "result": str,
}


@dataclass
class Summary:
    total: int = 0
    valid: int = 0
    malformed: int = 0
    first: float | None = None
    last: float | None = None
    by_func: Counter[str] = field(default_factory=Counter)
    by_result: Counter[str] = field(default_factory=Counter)
    by_user: Counter[str] = field(default_factory=Counter)
    by_client: Counter[str] = field(default_factory=Counter)
    by_ip: Counter[str] = field(default_factory=Counter)


def parse_line(line: str) -> dict[str, Any] | None:
    line = line.strip()
    if not line:
        return None
    try:
        value = json.loads(line)
    except json.JSONDecodeError:
        return None
    if not isinstance(value, dict):
        return None
    for name in REQUIRED_FIELDS:
        if name not in value or not isinstance(value[name], FIELD_TYPES[name]):
            return None
    return value


def read_lines(path: str) -> Iterable[str]:
    if path == "-":
        yield from sys.stdin
        return
    with open(path, encoding="utf-8", errors="replace") as handle:
        yield from handle


def summarize(paths: list[str], errors: list[str]) -> Summary:
    summary = Summary()
    for path in paths:
        try:
            for line in read_lines(path):
                summary.total += 1
                record = parse_line(line)
                if record is None:
                    summary.malformed += 1
                    continue
                summary.valid += 1
                stamp = float(record["time"])
                if summary.first is None or stamp < summary.first:
                    summary.first = stamp
                if summary.last is None or stamp > summary.last:
                    summary.last = stamp
                summary.by_func[str(record["func"])] += 1
                summary.by_result[str(record["result"])] += 1
                summary.by_user[str(record["user"])] += 1
                summary.by_client[str(record["client"])] += 1
                summary.by_ip[str(record["ip"])] += 1
        except OSError as error:
            errors.append(f"{path}: {error}")
    return summary


def top_items(counter: Counter[str], limit: int) -> list[tuple[str, int]]:
    items = sorted(counter.items(), key=lambda item: (-item[1], item[0]))
    return items if limit <= 0 else items[:limit]


def stamp(value: float | None) -> str:
    if value is None:
        return "n/a"
    try:
        return datetime.fromtimestamp(value, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    except (OverflowError, OSError, ValueError):
        return "n/a"


def print_table(title: str, counter: Counter[str], limit: int) -> None:
    print(f"{title}:")
    items = top_items(counter, limit)
    if not items:
        print("  (none)")
        return
    width = max(len(name) for name, _ in items)
    for name, count in items:
        label = name if name else "(empty)"
        print(f"  {label:<{width}}  {count}")


def print_text(summary: Summary, paths: list[str], errors: list[str], limit: int) -> None:
    print("ForceCraft audit summary")
    print("input: " + ", ".join(paths))
    print(
        f"records: {summary.total} (valid {summary.valid}, malformed {summary.malformed})"
    )
    print(f"window: {stamp(summary.first)} .. {stamp(summary.last)}")
    print(
        "results: "
        f"state-changed={summary.by_result.get('state-changed', 0)} "
        f"no-state-change={summary.by_result.get('no-state-change', 0)}"
    )
    print()
    print_table("functions", summary.by_func, limit)
    print()
    print_table("results", summary.by_result, limit)
    print()
    print_table("users", summary.by_user, limit)
    print()
    print_table("clients", summary.by_client, limit)
    print()
    print_table("peer addresses", summary.by_ip, limit)
    for error in errors:
        print(f"error: {error}", file=sys.stderr)


def _rows(counter: Counter[str], limit: int) -> str:
    items = top_items(counter, limit)
    if not items:
        return '<tr><td colspan="3" class="muted">none</td></tr>'
    peak = max(count for _, count in items) or 1
    rows = []
    for name, count in items:
        label = html.escape(name if name else "(empty)")
        percent = max(1, round(count * 100 / peak))
        rows.append(
            f'<tr><td class="name">{label}</td><td class="count">{count}</td>'
            f'<td><span class="bar" style="width:{percent}%"></span></td></tr>'
        )
    return "\n".join(rows)


def render_html(summary: Summary, paths: list[str], limit: int) -> str:
    changed = summary.by_result.get("state-changed", 0)
    unchanged = summary.by_result.get("no-state-change", 0)
    generated = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    sections = [
        ("Functions", "by_func"),
        ("Results", "by_result"),
        ("Users", "by_user"),
        ("Clients", "by_client"),
        ("Peer addresses", "by_ip"),
    ]
    tables = []
    for title, attribute in sections:
        counter = getattr(summary, attribute)
        tables.append(
            f'<section><h2>{html.escape(title)}</h2>'
            f'<table><thead><tr><th>Value</th><th>Count</th><th></th></tr></thead>'
            f"<tbody>{_rows(counter, limit)}</tbody></table></section>"
        )
    return f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>ForceCraft audit summary</title>
<style>
  :root {{
    color-scheme: light dark;
    --bg: #f6f7f9;
    --panel: #ffffff;
    --ink: #1b1f24;
    --muted: #5b6470;
    --line: #d9dee5;
    --accent: #2f6f4e;
  }}
  @media (prefers-color-scheme: dark) {{
    :root {{ --bg: #14171b; --panel: #1c2127; --ink: #e8ebef;
             --muted: #9aa4b0; --line: #303842; --accent: #6fbf95; }}
  }}
  * {{ box-sizing: border-box; }}
  body {{ margin: 0; padding: 2rem; background: var(--bg); color: var(--ink);
         font: 15px/1.5 system-ui, -apple-system, "Segoe UI", sans-serif; }}
  h1 {{ margin: 0 0 .25rem; font-size: 1.5rem; }}
  h2 {{ margin: 0 0 .75rem; font-size: 1.05rem; }}
  .meta {{ margin: 0 0 1.5rem; color: var(--muted); }}
  .cards {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(9rem, 1fr));
            gap: .75rem; margin-bottom: 1.5rem; }}
  .card {{ background: var(--panel); border: 1px solid var(--line); border-radius: .5rem;
           padding: .9rem 1rem; }}
  .card .value {{ font-size: 1.6rem; font-weight: 650; }}
  .card .label {{ color: var(--muted); font-size: .85rem; }}
  section {{ background: var(--panel); border: 1px solid var(--line);
             border-radius: .5rem; padding: 1rem; margin-bottom: 1rem; }}
  table {{ width: 100%; border-collapse: collapse; }}
  th, td {{ padding: .35rem .4rem; border-bottom: 1px solid var(--line);
            text-align: left; vertical-align: middle; }}
  th {{ color: var(--muted); font-size: .8rem; font-weight: 600;
        text-transform: uppercase; letter-spacing: .03em; }}
  td.count {{ width: 5rem; font-variant-numeric: tabular-nums; }}
  td.name {{ overflow-wrap: anywhere; }}
  .bar {{ display: block; height: .55rem; border-radius: .3rem;
          background: var(--accent); min-width: 2px; }}
  .muted {{ color: var(--muted); }}
  footer {{ color: var(--muted); font-size: .85rem; margin-top: 1.5rem; }}
</style>
</head>
<body>
<h1>ForceCraft audit summary</h1>
<p class="meta">Generated {generated} from {html.escape(", ".join(paths))}.</p>
<div class="cards">
  <div class="card"><div class="value">{summary.total}</div><div class="label">records</div></div>
  <div class="card"><div class="value">{summary.valid}</div><div class="label">valid</div></div>
  <div class="card"><div class="value">{summary.malformed}</div><div class="label">malformed</div></div>
  <div class="card"><div class="value">{changed}</div><div class="label">state-changed</div></div>
  <div class="card"><div class="value">{unchanged}</div><div class="label">no-state-change</div></div>
</div>
<p class="meta">Window: {stamp(summary.first)} .. {stamp(summary.last)}</p>
{''.join(tables)}
<footer>Local diagnostic only. The page contains user, client, function and peer
address text. It proves neither authorization nor complete delivery. Store and
share it as operational data.</footer>
</body>
</html>
"""


def self_test() -> int:
    now = int(time.time())
    samples = [
        {
            "time": now - 20,
            "user": "alice",
            "client": "ws-a",
            "func": "submit",
            "ip": "127.0.0.1",
            "args": "//depot/a.txt",
            "result": "state-changed",
        },
        {
            "time": now - 10,
            "user": "bob",
            "client": "ws-b",
            "func": "files",
            "ip": "127.0.0.1",
            "args": "//depot/...",
            "result": "no-state-change",
        },
        {
            "time": now,
            "user": "alice",
            "client": "ws-a",
            "func": "submit",
            "ip": "127.0.0.2",
            "args": "//depot/b.txt",
            "result": "state-changed",
        },
    ]
    with tempfile.TemporaryDirectory(prefix="fc-audit-summary-") as directory:
        root = Path(directory)
        source = root / "audit.jsonl"
        with source.open("w", encoding="utf-8") as handle:
            for sample in samples:
                handle.write(json.dumps(sample) + "\n")
            handle.write("not-json\n")
        errors: list[str] = []
        summary = summarize([str(source)], errors)
        print_text(summary, [str(source)], errors, 10)
        page = render_html(summary, [str(source)], 10)
        target = root / "summary.html"
        target.write_text(page, encoding="utf-8")
        problems = []
        if summary.valid != 3 or summary.malformed != 1 or summary.total != 4:
            problems.append(f"counts: {summary}")
        if summary.by_func.get("submit") != 2:
            problems.append(f"functions: {summary.by_func!r}")
        if "ForceCraft audit summary" not in page or "<script" in page.lower():
            problems.append("rendered page is missing or contains a script")
        if problems:
            print("summarize-audit self-test: failed", file=sys.stderr)
            for problem in problems:
                print(f"  {problem}", file=sys.stderr)
            return 1
    print("summarize-audit self-test: ok")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", nargs="*", help="JSONL files, or - for stdin")
    parser.add_argument("--top", type=int, default=10, help="rows per table; 0 for all")
    parser.add_argument("--html", type=Path, help="write a self-contained HTML summary")
    parser.add_argument("--strict", action="store_true", help="exit 1 on malformed lines")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args(argv)

    if args.self_test:
        return self_test()
    if args.top < 0:
        parser.error("--top must be zero or positive")

    paths = args.paths or ["-"]
    errors: list[str] = []
    summary = summarize(paths, errors)
    print_text(summary, paths, errors, args.top)
    if args.html:
        args.html.write_text(render_html(summary, paths, args.top), encoding="utf-8")
        os.chmod(args.html, 0o600)
        print(f"wrote {args.html}")
    if errors:
        return 2
    if args.strict and summary.malformed:
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
