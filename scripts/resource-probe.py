#!/usr/bin/env python3
"""Per-command latency probe for a running ForceCraft server (issue #638).

Runs a fixed set of read commands one at a time against an existing server and
reports p50/p95/max per command. Used to attribute the latency rise seen in
`scripts/resource-soak.py` to specific commands at a given stored-state size.
Stdlib only; the ForceCraft client is the only external binary.

Usage:
  scripts/resource-probe.py --fcc-bin target/release/fcc --port 19831 \
      --work DIR --user load_w0 --client w0 --reps 20 --out probe.json

DIR is the workspace directory of the client (its root holds the seed files
under seed/). The probe never writes to the server: every command is a read.
"""

import argparse
import json
import os
import statistics
import subprocess
import sys
import time

CLEAN_PATH = "/usr/local/bin:/usr/bin:/bin"

PROBES = [
    ("fstat_seed", ["fstat", "//depot/seed/f0007.bin"]),
    ("print_seed", ["print", "-q", "//depot/seed/f0007.bin"]),
    ("opened", ["opened"]),
    ("changes_m50_submitted", ["changes", "-m", "50", "-s", "submitted"]),
    ("changes_m1_submitted", ["changes", "-m", "1", "-s", "submitted"]),
    ("changes_all_submitted", ["changes", "-s", "submitted"]),
    ("sync_noop", ["sync"]),
]


def run(fcc, env, cwd, args):
    started = time.perf_counter()
    proc = subprocess.run([fcc, *args], cwd=cwd, env=env, capture_output=True, timeout=300)
    return proc.returncode, (time.perf_counter() - started) * 1000.0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--fcc-bin", required=True)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--work", required=True, help="client workspace root")
    parser.add_argument("--user", required=True)
    parser.add_argument("--client", required=True)
    parser.add_argument("--home", required=True, help="scratch HOME for the client")
    parser.add_argument("--reps", type=int, default=20)
    parser.add_argument("--out", default="-")
    args = parser.parse_args(argv)
    env = {
        "PATH": CLEAN_PATH,
        "HOME": args.home,
        "TMPDIR": args.home,
        "LC_ALL": "C",
        "LANG": "C",
        "P4PORT": f"127.0.0.1:{args.port}",
        "P4USER": args.user,
        "P4CLIENT": args.client,
        "P4TICKETS": os.path.join(args.home, "tickets"),
        "P4ENVIRO": os.path.join(args.home, "enviro"),
        "P4CONFIG": os.path.join(args.home, "no-config"),
    }
    os.makedirs(args.home, exist_ok=True)
    result = {}
    for name, command in PROBES:
        samples = []
        failures = 0
        for _ in range(args.reps):
            rc, ms = run(args.fcc_bin, env, args.work, command)
            if rc != 0:
                failures += 1
            samples.append(ms)
        ordered = sorted(samples)
        result[name] = {
            "reps": args.reps,
            "failures": failures,
            "p50_ms": round(statistics.median(ordered), 1),
            "p95_ms": round(ordered[min(len(ordered) - 1, int(0.95 * (len(ordered) - 1)))], 1),
            "max_ms": round(ordered[-1], 1),
        }
    text = json.dumps(result, indent=2)
    if args.out == "-":
        print(text)
    else:
        with open(args.out, "w") as handle:
            handle.write(text + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
