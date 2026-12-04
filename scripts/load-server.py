#!/usr/bin/env python3
"""Repeatable ForceCraft server load harness.

Starts a fresh server, creates client workspaces, seeds depot content, then
runs concurrent read, submit and sync phases. It reports success/error counts,
latency percentiles (p50/p95/p99/max), server peak RSS, CPU time and SQLite
metadata row counts. No third-party Python packages are used.

Usage:
  scripts/load-server.py --profile quick
  scripts/load-server.py --profile full
  scripts/load-server.py --clients 32 --reads 500 --read-concurrency 64

The harness needs `p4` (official client) for workspace/spec setup. Load
commands use `p4` by default; pass `--client fcc` to drive them with the
clean-room client instead. Build the server and client first:

  cargo build --release -p forcecraft -p forcecraft-client
"""

import argparse
import concurrent.futures
import json
import os
import shlex
import shutil
import socket
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
DEFAULT_SERVER = REPO / "target" / "release" / "forcecraft"
DEFAULT_FCC = REPO / "target" / "release" / "fcc"


class HarnessError(RuntimeError):
    pass


def free_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def wait_for_port(port, deadline=15.0):
    end = time.monotonic() + deadline
    while time.monotonic() < end:
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
            sock.settimeout(0.25)
            try:
                sock.connect(("127.0.0.1", port))
                return
            except OSError:
                time.sleep(0.05)
    raise HarnessError(f"server did not listen on 127.0.0.1:{port}")


def run(cmd, env, timeout=60, stdout=subprocess.DEVNULL, cwd=None):
    return subprocess.run(
        cmd,
        env=env,
        cwd=cwd,
        stdout=stdout,
        stderr=subprocess.PIPE,
        timeout=timeout,
        text=False,
    )


def check(cmd, env, timeout=60, what=None):
    result = run(cmd, env, timeout=timeout, stdout=subprocess.PIPE)
    if result.returncode != 0:
        label = what or " ".join(str(c) for c in cmd)
        raise HarnessError(
            f"{label} failed ({result.returncode}): "
            f"{result.stderr.decode('utf-8', 'replace').strip()[:500]}"
        )
    return result.stdout


def set_spec_field(spec, field, value):
    prefix = f"{field}:"
    lines = spec.splitlines()
    for index, line in enumerate(lines):
        if line.startswith(prefix):
            lines[index] = f"{field}:\t{value}"
            return "\n".join(lines) + "\n"
    lines.append(f"{field}:\t{value}")
    return "\n".join(lines) + "\n"


def set_view(spec, client):
    lines = spec.splitlines()
    out = []
    inserted = False
    for line in lines:
        if line.startswith("View:"):
            out.append("View:")
            out.append(f"\t//depot/... //{client}/...")
            inserted = True
        elif inserted and line.startswith("\t//"):
            continue
        else:
            out.append(line)
    if not inserted:
        out.append("View:")
        out.append(f"\t//depot/... //{client}/...")
    return "\n".join(out) + "\n"


def proc_rss_kib(pid):
    try:
        with open(f"/proc/{pid}/status", "r", encoding="utf-8") as fh:
            for line in fh:
                if line.startswith("VmRSS:"):
                    return int(line.split()[1])
    except (FileNotFoundError, ValueError, ProcessLookupError):
        pass
    return 0


def proc_cpu_seconds(pid):
    try:
        with open(f"/proc/{pid}/stat", "r", encoding="utf-8") as fh:
            fields = fh.read().split()
        ticks = os.sysconf("SC_CLK_TCK")
        return (int(fields[13]) + int(fields[14])) / ticks
    except (FileNotFoundError, IndexError, ValueError, ProcessLookupError):
        return 0.0


def percentile(values, fraction):
    if not values:
        return 0.0
    ordered = sorted(values)
    index = min(len(ordered) - 1, max(0, int(round(fraction * (len(ordered) - 1)))))
    return ordered[index]


def phase_stats(name, latencies, errors, elapsed):
    count = len(latencies) + len(errors)
    return {
        "name": name,
        "count": count,
        "ok": len(latencies),
        "errors": len(errors),
        "error_rate": (len(errors) / count) if count else 0.0,
        "elapsed_s": round(elapsed, 3),
        "throughput_per_s": round(count / elapsed, 2) if elapsed > 0 else 0.0,
        "mean_ms": round(statistics.mean(latencies) * 1000, 2) if latencies else 0.0,
        "p50_ms": round(percentile(latencies, 0.50) * 1000, 2),
        "p95_ms": round(percentile(latencies, 0.95) * 1000, 2),
        "p99_ms": round(percentile(latencies, 0.99) * 1000, 2),
        "max_ms": round(max(latencies, default=0.0) * 1000, 2),
        "sample_errors": errors[:5],
    }


def run_parallel(tasks, concurrency, timeout):
    latencies = []
    errors = []

    def measure(task):
        start = time.perf_counter()
        cmd, env, *rest = task
        cwd = rest[0] if rest else None
        try:
            result = run(cmd, env, timeout=timeout, cwd=cwd)
            elapsed = time.perf_counter() - start
            if result.returncode != 0:
                errors.append(
                    f"{' '.join(str(c) for c in cmd)} rc={result.returncode}: "
                    f"{result.stderr.decode('utf-8', 'replace').strip()[:200]}"
                )
            else:
                latencies.append(elapsed)
        except subprocess.TimeoutExpired:
            errors.append(f"{' '.join(str(c) for c in cmd)} timed out after {timeout}s")
        except OSError as error:
            errors.append(f"{' '.join(str(c) for c in cmd)}: {error}")

    start = time.perf_counter()
    with concurrent.futures.ThreadPoolExecutor(max_workers=concurrency) as pool:
        list(pool.map(measure, tasks))
    return phase_stats("phase", latencies, errors, time.perf_counter() - start)


def make_env(base, port, user, client):
    env = dict(base)
    env["P4PORT"] = f"127.0.0.1:{port}"
    env["P4USER"] = user
    env["P4CLIENT"] = client
    env["P4CONFIG"] = os.path.join(base["HOME"], ".p4config-none")
    env["P4ENVIRO"] = os.path.join(base["HOME"], "enviro")
    env["P4TICKETS"] = os.path.join(base["HOME"], "tickets")
    return env


def metadata_counts(root):
    db = Path(root) / "metadata.db"
    if not db.is_file():
        return {}
    try:
        conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
        counts = {}
        for table in ("files", "revisions", "changes", "opened", "have"):
            counts[table] = conn.execute(f"SELECT count(*) FROM {table}").fetchone()[0]
        conn.close()
        return counts
    except sqlite3.Error as error:
        return {"error": str(error)}


def render_markdown(report):
    lines = []
    meta = report["profile"]
    lines.append("# ForceCraft load report")
    lines.append("")
    lines.append(
        f"- Date: {report['started']}\n"
        f"- Profile: {meta['profile']}\n"
        f"- Clients: {meta['clients']}, users: {meta['users']}\n"
        f"- Server: `{meta['server']}`\n"
        f"- Load client: `{meta['load_client']}`\n"
        f"- Seed files: {meta['seed_files']} x {meta['file_size']} bytes"
    )
    lines.append("")
    lines.append("| Phase | Count | OK | Errors | p50 ms | p95 ms | p99 ms | Max ms | Req/s |")
    lines.append("|---|---:|---:|---:|---:|---:|---:|---:|---:|")
    for phase in report["phases"]:
        lines.append(
            f"| {phase['name']} | {phase['count']} | {phase['ok']} | "
            f"{phase['errors']} | {phase['p50_ms']} | {phase['p95_ms']} | "
            f"{phase['p99_ms']} | {phase['max_ms']} | {phase['throughput_per_s']} |"
        )
    server = report["server"]
    lines.append("")
    lines.append("## Server")
    lines.append("")
    lines.append(f"- Peak RSS: {server['peak_rss_mib']} MiB")
    lines.append(f"- CPU time: {server['cpu_seconds']} s")
    lines.append(f"- Metadata rows: {json.dumps(server['metadata'], sort_keys=True)}")
    if server.get("log_tail"):
        lines.append("")
        lines.append("Server log tail:")
        lines.append("")
        lines.append("```")
        lines.extend(server["log_tail"])
        lines.append("```")
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", default=str(DEFAULT_SERVER))
    parser.add_argument("--client", default="p4", help="p4, fcc, or a path")
    parser.add_argument("--p4", default=shutil.which("p4") or "p4")
    parser.add_argument("--profile", choices=("quick", "full", "custom"), default="quick")
    parser.add_argument("--clients", type=int)
    parser.add_argument("--users", type=int)
    parser.add_argument("--seed-files", type=int)
    parser.add_argument("--file-size", type=int)
    parser.add_argument("--reads", type=int)
    parser.add_argument("--read-concurrency", type=int)
    parser.add_argument("--submits", type=int)
    parser.add_argument("--submit-concurrency", type=int)
    parser.add_argument("--syncs", type=int)
    parser.add_argument("--sync-concurrency", type=int)
    parser.add_argument("--timeout", type=float, default=60.0)
    parser.add_argument("--out", default=None)
    parser.add_argument("--keep", action="store_true")
    args = parser.parse_args()

    profiles = {
        "quick": dict(
            clients=8, users=1, seed_files=8, file_size=4096,
            reads=48, read_concurrency=16,
            submits=8, submit_concurrency=8,
            syncs=8, sync_concurrency=8,
        ),
        "full": dict(
            clients=64, users=8, seed_files=128, file_size=1024 * 1024,
            reads=2000, read_concurrency=128,
            submits=64, submit_concurrency=64,
            syncs=128, sync_concurrency=64,
        ),
    }
    settings = dict(profiles.get(args.profile, {}))
    for name in settings:
        value = getattr(args, name)
        if value is not None:
            settings[name] = value
    if not settings:
        raise HarnessError("--profile custom needs explicit phase sizes")

    server_bin = Path(args.server).resolve()
    if not server_bin.is_file():
        raise HarnessError(f"server binary not found: {server_bin}")
    if args.client in ("p4", "fcc"):
        load_client = str(Path(args.p4).resolve() if args.client == "p4" else DEFAULT_FCC)
    else:
        load_client = str(Path(args.client).resolve())
    if not Path(load_client).is_file():
        raise HarnessError(f"load client not found: {load_client}")
    p4 = str(Path(args.p4).resolve())
    if not Path(p4).is_file():
        raise HarnessError(f"official p4 not found: {p4}")

    stamp = time.strftime("%Y%m%d-%H%M%S")
    sandbox_parent = Path("/tmp/opencode")
    if not sandbox_parent.is_dir() or not os.access(sandbox_parent, os.W_OK):
        sandbox_parent = None
    sandbox = Path(tempfile.mkdtemp(prefix="forcecraft-load-", dir=sandbox_parent))
    out_dir = Path(args.out) if args.out else sandbox / "report"
    out_dir.mkdir(parents=True, exist_ok=True)
    root = sandbox / "root"
    root.mkdir()
    base_env = dict(os.environ)
    base_env["HOME"] = str(sandbox / "home")
    Path(base_env["HOME"]).mkdir()
    base_env.pop("P4CONFIG", None)
    port = free_port()
    server_env = dict(base_env)
    server_env["FORCECRAFT_ROOT"] = str(root)
    server_env["FORCECRAFT_PORT"] = str(port)
    log_path = sandbox / "server.log"
    log = open(log_path, "wb")
    server = subprocess.Popen(
        [str(server_bin)], env=server_env, stdout=log, stderr=subprocess.STDOUT
    )
    peak_rss = 0
    stop_sampler = threading.Event()

    def sample():
        nonlocal peak_rss
        while not stop_sampler.is_set():
            peak_rss = max(peak_rss, proc_rss_kib(server.pid))
            stop_sampler.wait(0.05)

    sampler = threading.Thread(target=sample, daemon=True)
    sampler.start()
    started = time.strftime("%Y-%m-%d %H:%M:%S")
    cpu_before = proc_cpu_seconds(server.pid)
    phases = []
    try:
        wait_for_port(port)
        clients = []
        for index in range(settings["clients"]):
            user = f"load{index % settings['users']}"
            client = f"load{index}"
            ws = sandbox / f"ws{index}"
            ws.mkdir()
            env = make_env(base_env, port, user, client)
            spec = check([p4, "client", "-o", client], env, what=f"client -o {client}").decode()
            spec = set_spec_field(spec, "Client", client)
            spec = set_spec_field(spec, "Owner", user)
            spec = set_spec_field(spec, "Root", str(ws))
            spec = set_view(spec, client)
            result = subprocess.run(
                [p4, "client", "-i"], env=env, input=spec.encode(),
                stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
            )
            if result.returncode != 0:
                raise HarnessError(
                    f"client -i {client} failed: "
                    f"{result.stderr.decode('utf-8', 'replace').strip()[:300]}"
                )
            clients.append((user, client, ws, env))

        # Seed one change from the first client.
        seed_ws = clients[0][2]
        seed_env = clients[0][3]
        (seed_ws / "seed").mkdir()
        seed_paths = []
        payload = b"forcecraft load seed\n" * max(
            1, settings["file_size"] // len(b"forcecraft load seed\n")
        )
        payload = payload[: settings["file_size"]].ljust(settings["file_size"], b"x")
        for index in range(settings["seed_files"]):
            path = seed_ws / "seed" / f"f{index}.bin"
            path.write_bytes(payload)
            seed_paths.append(str(path))
        check([p4, "add", *seed_paths], seed_env, timeout=args.timeout, what="seed add")
        check([p4, "submit", "-d", "load seed"], seed_env, timeout=args.timeout, what="seed submit")
        # Warm every client and its workspace.
        for _, _, _, env in clients:
            check([p4, "sync", "-f", f"//depot/seed/f0.bin"], env, timeout=args.timeout)

        read_commands = [
            [load_client, "files", "//depot/..."],
            [load_client, "fstat", "//depot/seed/f0.bin"],
            [load_client, "print", "-q", "//depot/seed/f0.bin"],
            [load_client, "changes", "-m", "20"],
            [load_client, "filelog", "//depot/seed/f0.bin"],
        ]
        read_tasks = []
        for index in range(settings["reads"]):
            _, _, _, env = clients[index % len(clients)]
            read_tasks.append((read_commands[index % len(read_commands)], env))
        phase = run_parallel(read_tasks, settings["read_concurrency"], args.timeout)
        phase["name"] = "read"
        phases.append(phase)

        submit_tasks = []
        for index in range(settings["submits"]):
            user, client, ws, env = clients[index % len(clients)]
            path = ws / f"load{index}.txt"
            path.write_bytes(f"load submit {index}\n".encode())
            script = (
                f"cd {shlex.quote(str(ws))} && "
                f"{shlex.quote(load_client)} add {shlex.quote(path.name)} && "
                f"{shlex.quote(load_client)} submit -d {shlex.quote(f'load-{index}')}"
            )
            submit_tasks.append((["bash", "-c", script], env))
        phase = run_parallel(submit_tasks, settings["submit_concurrency"], args.timeout)
        phase["name"] = "submit"
        phases.append(phase)

        sync_tasks = []
        for index in range(settings["syncs"]):
            _, _, ws, env = clients[index % len(clients)]
            seed = index % max(1, settings["seed_files"])
            # Run the load client inside its workspace. The reference client
            # resolves downloads from the client spec root; the clean-room
            # client confines writes to the invocation directory.
            sync_tasks.append(
                (
                    [load_client, "sync", "-f", f"//depot/seed/f{seed}.bin"],
                    env,
                    str(ws),
                )
            )
        phase = run_parallel(sync_tasks, settings["sync_concurrency"], args.timeout)
        phase["name"] = "sync"
        phases.append(phase)

        stop_sampler.set()
        sampler.join(timeout=1.0)
        cpu_after = proc_cpu_seconds(server.pid)
        log.flush()
        log_tail = []
        try:
            with open(log_path, "rb") as fh:
                lines = fh.read().decode("utf-8", "replace").splitlines()
            log_tail = [line for line in lines if "error" in line.lower()][-10:]
        except OSError:
            pass

        report = {
            "started": started,
            "profile": {
                "profile": args.profile,
                **settings,
                "server": str(server_bin),
                "load_client": load_client,
            },
            "phases": phases,
            "server": {
                "peak_rss_mib": round(peak_rss / 1024, 2),
                "cpu_seconds": round(cpu_after - cpu_before, 3),
                "metadata": metadata_counts(root),
                "log_tail": log_tail,
            },
        }
        json_path = out_dir / f"load-{stamp}.json"
        md_path = out_dir / f"load-{stamp}.md"
        json_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        md_path.write_text(render_markdown(report), encoding="utf-8")
        print(render_markdown(report))
        print(f"load-server: wrote {md_path} and {json_path}")
        return 0
    finally:
        stop_sampler.set()
        sampler.join(timeout=1.0)
        server.terminate()
        try:
            server.wait(timeout=10)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait(timeout=5)
        log.close()
        if args.keep:
            print(f"load-server: kept sandbox at {sandbox}")
        else:
            shutil.rmtree(sandbox, ignore_errors=True)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except HarnessError as error:
        print(f"load-server: {error}", file=sys.stderr)
        raise SystemExit(2)
