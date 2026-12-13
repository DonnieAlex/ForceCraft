#!/usr/bin/env python3
"""Bounded sustained-run harness for the ForceCraft server (issue #638).

Starts one disposable server on a loopback port, seeds a small depot, then runs
a steady mixed workload from a few concurrent clean-room client processes. The
run is split into phases (load, idle, churn) so the harness can show whether
memory, descriptors, files and latency return to baseline. Every interval it
samples the server process and the data root and appends one CSV row.

Stdlib only. Nothing is written outside --work. The harness never touches a
reference binary; it drives the ForceCraft client and server only.

Usage (run it pinned; children inherit the CPU mask):
  taskset -c 6,14,22,30 scripts/resource-soak.py \
      --server-bin target/release/forcecraft --fcc-bin target/release/fcc \
      --work /home/alessio/OpenCodeProjects/p4d/resource-analysis-work/soak-server \
      --plan load:2400,idle:1260,churn:420,load:1500 --sample-secs 60 --store

Plan items are NAME:SECONDS. NAME is load, idle or churn. Load runs the mixed
workload on every worker; idle stops all client activity; churn creates and
deletes clients, labels and changelists in a loop and then removes them.

Exit status: 0 when the plan finished, 1 on a setup or harness failure.
"""

import argparse
import csv
import json
import os
import random
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

CLEAN_PATH = "/usr/local/bin:/usr/bin:/bin"
OP_WEIGHTS = [
    ("add_submit", 8),
    ("edit_submit", 20),
    ("sync", 12),
    ("print", 12),
    ("fstat", 12),
    ("changes", 10),
    ("opened", 6),
    ("shelve", 4),
    ("revert", 4),
    ("label", 2),
    ("clientspec", 2),
]
CLIENT_OPTS = "noallwrite noclobber nocompress unlocked nomodtime normdir"


class Harness:
    def __init__(self, args):
        self.args = args
        self.work = Path(args.work).resolve()
        self.root = self.work / "root"
        self.home = self.work / "home"
        self.tmp = self.work / "tmp"
        self.tickets = self.work / "tickets"
        self.enviro = self.work / "enviro"
        self.ws = self.work / "ws"
        self.report = self.work / "report"
        self.port = args.port
        self.server = None
        self.phase = "setup"
        self.stop = threading.Event()
        self.lock = threading.Lock()
        self.ops = []
        self.error_kinds = {}
        self.seed_files = []
        self.worker_names = [f"w{i}" for i in range(args.workers)]
        self.run_started = time.time()

    # ----- paths and environment -------------------------------------------

    def prepare_dirs(self):
        if self.work.exists():
            shutil.rmtree(self.work)
        for path in (self.root, self.home, self.tmp, self.tickets, self.enviro, self.ws, self.report):
            path.mkdir(parents=True)

    def client_env(self, user, client):
        return {
            "PATH": CLEAN_PATH,
            "HOME": str(self.home),
            "TMPDIR": str(self.tmp),
            "LC_ALL": "C",
            "LANG": "C",
            "P4PORT": f"127.0.0.1:{self.port}",
            "P4USER": user,
            "P4CLIENT": client,
            "P4TICKETS": str(self.tickets),
            "P4ENVIRO": str(self.enviro),
            "P4CONFIG": str(self.work / "no-config"),
        }

    def fcc(self, user, client, cwd, args, stdin=None, timeout=150):
        started = time.perf_counter()
        try:
            proc = subprocess.run(
                [self.args.fcc_bin, *args],
                cwd=str(cwd),
                env=self.client_env(user, client),
                input=stdin,
                capture_output=True,
                timeout=timeout,
            )
            rc = proc.returncode
            out = proc.stdout.decode("utf-8", "replace") + proc.stderr.decode("utf-8", "replace")
        except subprocess.TimeoutExpired:
            rc, out = -9, "harness timeout"
        return rc, out, (time.perf_counter() - started) * 1000.0

    def record(self, op, ms, rc):
        with self.lock:
            self.ops.append((time.time(), op, ms, rc))

    def timed(self, op, user, client, cwd, args, stdin=None, timeout=150):
        rc, out, ms = self.fcc(user, client, cwd, args, stdin=stdin, timeout=timeout)
        self.record(op, ms, rc)
        if rc != 0:
            first = (out.strip().splitlines() or [""])[0][:90]
            key = f"{op}: {first}"
            with self.lock:
                self.error_kinds[key] = self.error_kinds.get(key, 0) + 1
        return rc, out

    # ----- server lifecycle ------------------------------------------------

    def start_server(self):
        env = {
            "PATH": CLEAN_PATH,
            "HOME": str(self.home),
            "TMPDIR": str(self.tmp),
            "FORCECRAFT_ROOT": str(self.root),
            "FORCECRAFT_PORT": str(self.port),
            "FORCECRAFT_BIND": "127.0.0.1",
            "FORCECRAFT_SUPERUSER": "admin",
        }
        if self.args.store:
            env["FORCECRAFT_METADATA_STORE"] = "1"
        if self.args.lazy:
            env["FORCECRAFT_METADATA_LAZY_REVISIONS"] = "1"
        for item in self.args.server_env:
            key, _, value = item.partition("=")
            env[key] = value
        self.server_env = env
        log = open(self.report / "server.log", "wb")
        self.server = subprocess.Popen(
            [self.args.server_bin],
            env=env,
            stdout=log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
            stdin=subprocess.DEVNULL,
        )
        deadline = time.time() + 30
        while time.time() < deadline:
            try:
                with socket.create_connection(("127.0.0.1", self.port), timeout=0.5):
                    return
            except OSError:
                if self.server.poll() is not None:
                    raise RuntimeError("server exited during start; see report/server.log")
                time.sleep(0.1)
        raise RuntimeError("server did not listen within 30 s")

    def stop_server(self):
        if not self.server or self.server.poll() is not None:
            return
        self.server.send_signal(signal.SIGTERM)
        try:
            self.server.wait(timeout=20)
        except subprocess.TimeoutExpired:
            self.server.kill()
            self.server.wait()

    # ----- setup -----------------------------------------------------------

    def setup(self):
        self.user_spec("admin", "Admin")
        for name in self.worker_names:
            self.user_spec(f"load_{name}", f"Load {name}")
        for name in self.worker_names:
            self.client_for(name)
        seed_ws = self.ws / self.worker_names[0]
        for index in range(self.args.seed_files):
            rel = f"seed/f{index:04d}.bin"
            path = seed_ws / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(os.urandom(self.args.file_bytes))
            self.seed_files.append(rel)
        user = f"load_{self.worker_names[0]}"
        client = self.worker_names[0]
        for start in range(0, len(self.seed_files), 50):
            batch = [str(seed_ws / rel) for rel in self.seed_files[start:start + 50]]
            rc, out = self.timed("seed_add", user, client, seed_ws, ["add", *batch])
            if rc != 0:
                raise RuntimeError(f"seed add failed: {out[:300]}")
        rc, out = self.timed("seed_submit", user, client, seed_ws, ["submit", "-d", "seed"], timeout=600)
        if rc != 0:
            raise RuntimeError(f"seed submit failed: {out[:300]}")
        for name in self.worker_names[1:]:
            ws = self.ws / name
            rc, out = self.timed("seed_sync", f"load_{name}", name, ws, ["sync"], timeout=600)
            if rc != 0:
                raise RuntimeError(f"seed sync failed for {name}: {out[:300]}")

    def user_spec(self, name, full):
        spec = f"User:\t{name}\n\nEmail:\t{name}@example.invalid\n\nFullName:\t{full}\n"
        rc, out, _ = self.fcc("admin", "w0", self.work, ["user", "-i"], stdin=spec.encode())
        if rc != 0:
            raise RuntimeError(f"user {name} failed: {out[:200]}")

    def client_for(self, name):
        ws = self.ws / name
        ws.mkdir(parents=True, exist_ok=True)
        spec = (
            f"Client:\t{name}\n\nOwner:\tload_{name}\n\nRoot:\t{ws}\n\n"
            f"Options:\t{CLIENT_OPTS}\n\nSubmitOptions:\tsubmitunchanged\n\n"
            f"LineEnd:\tlocal\n\nView:\n\t//depot/... //{name}/...\n"
        )
        rc, out, _ = self.fcc(f"load_{name}", name, ws, ["client", "-i"], stdin=spec.encode())
        if rc != 0:
            raise RuntimeError(f"client {name} failed: {out[:200]}")

    # ----- workload --------------------------------------------------------

    def pick_op(self, rng):
        total = sum(weight for _, weight in OP_WEIGHTS)
        pick = rng.uniform(0, total)
        for name, weight in OP_WEIGHTS:
            pick -= weight
            if pick <= 0:
                return name
        return OP_WEIGHTS[-1][0]

    def worker_loop(self, name, index):
        rng = random.Random(1000 + index)
        ws = self.ws / name
        user = f"load_{name}"
        counter = 0
        while not self.stop.is_set():
            if self.phase != "load":
                time.sleep(0.2)
                continue
            op = self.pick_op(rng)
            counter += 1
            try:
                self.run_op(op, rng, name, user, ws, counter)
            except Exception as error:
                self.record(f"{op}_harness_error", 0.0, -1)
                with self.lock:
                    print(f"harness: {name} {op}: {error}", file=sys.stderr)

    def run_op(self, op, rng, name, user, ws, counter):
        seed = rng.choice(self.seed_files)
        if op == "add_submit":
            rel = f"{name}/new{int(time.time() * 1000) % 10**9}_{counter}.txt"
            path = ws / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(f"new {name} {counter}\n" * rng.randint(1, 40))
            self.timed(op, user, name, ws, ["add", rel])
            self.timed(op, user, name, ws, ["submit", "-d", f"add {rel}"], timeout=300)
        elif op == "edit_submit":
            path = ws / seed
            if not path.exists():
                return
            os.chmod(path, 0o644)
            with path.open("ab") as handle:
                handle.write(os.urandom(64))
            self.timed(op, user, name, ws, ["edit", seed])
            self.timed(op, user, name, ws, ["submit", "-d", f"edit {seed}"], timeout=300)
        elif op == "sync":
            self.timed(op, user, name, ws, ["sync"], timeout=300)
        elif op == "print":
            self.timed(op, user, name, ws, ["print", "-q", f"//depot/{seed}"])
        elif op == "fstat":
            self.timed(op, user, name, ws, ["fstat", f"//depot/{seed}"])
        elif op == "changes":
            self.timed(op, user, name, ws, ["changes", "-m", "50", "-s", "submitted"])
        elif op == "opened":
            self.timed(op, user, name, ws, ["opened"])
        elif op == "label":
            label = f"lbl_{name}_{counter % 20}"
            rc, spec = self.timed(op, user, name, ws, ["label", "-o", label])
            self.timed(op, user, name, ws, ["label", "-i"], stdin=spec.encode())
        elif op == "clientspec":
            rc, spec = self.timed(op, user, name, ws, ["client", "-o"])
            if rc == 0:
                self.timed(op, user, name, ws, ["client", "-i"], stdin=spec.encode())
        elif op == "shelve":
            self.shelve_cycle(name, user, ws, seed)
        elif op == "revert":
            self.timed(op, user, name, ws, ["revert", "-k", seed])

    def shelve_cycle(self, name, user, ws, seed):
        path = ws / seed
        if not path.exists():
            return
        rc, _ = self.timed("shelve_open", user, name, ws, ["edit", seed])
        if rc != 0:
            return
        rc, spec = self.timed("shelve_change", user, name, ws, ["change", "-o"])
        spec = "".join(
            "Change:\tnew\n" if line.startswith("Change:") else line + "\n"
            for line in spec.splitlines()
        )
        rc, out = self.timed("shelve_change", user, name, ws, ["change", "-i"], stdin=spec.encode())
        number = None
        for token in out.split():
            if token.isdigit():
                number = token
                break
        if number is None:
            return
        self.timed("shelve_reopen", user, name, ws, ["reopen", "-c", number, seed])
        self.timed("shelve", user, name, ws, ["shelve", "-c", number], timeout=300)
        self.timed("shelve_revert", user, name, ws, ["revert", "-c", number, seed])
        self.timed("shelve_delete", user, name, ws, ["shelve", "-d", "-c", number])
        self.timed("shelve_change_delete", user, name, ws, ["change", "-d", number])

    def churn(self):
        """Create and remove clients, labels and changelists in a loop."""
        name = "w0"
        ws = self.ws / name
        user = f"load_{name}"
        created = []
        for round_no in range(self.args.churn_rounds):
            for i in range(self.args.churn_items):
                client = f"churn{round_no}_{i}"
                cws = self.ws / "churn" / client
                cws.mkdir(parents=True, exist_ok=True)
                spec = (
                    f"Client:\t{client}\n\nOwner:\t{user}\n\nRoot:\t{cws}\n\n"
                    f"Options:\t{CLIENT_OPTS}\n\nSubmitOptions:\tsubmitunchanged\n\n"
                    f"LineEnd:\tlocal\n\nView:\n\t//depot/... //{client}/...\n"
                )
                self.timed("churn_client_create", user, client, cws, ["client", "-i"], stdin=spec.encode())
                label = f"churnlbl{round_no}_{i}"
                rc, label_spec = self.timed("churn_label_form", user, name, ws, ["label", "-o", label])
                self.timed("churn_label_create", user, name, ws, ["label", "-i"], stdin=label_spec.encode())
                rc, spec_out = self.timed("churn_change_form", user, name, ws, ["change", "-o"])
                spec_change = "".join(
                    "Change:\tnew\n" if line.startswith("Change:") else line + "\n"
                    for line in spec_out.splitlines()
                )
                rc, out = self.timed("churn_change_create", user, name, ws, ["change", "-i"], stdin=spec_change.encode())
                number = next((tok for tok in out.split() if tok.isdigit()), None)
                if number:
                    created.append(("change", number))
                created.append(("client", client))
                created.append(("label", f"churnlbl{round_no}_{i}"))
            for kind, value in created:
                if kind == "client":
                    self.timed("churn_client_delete", user, value, self.ws / "churn" / value, ["client", "-d", value])
                elif kind == "label":
                    self.timed("churn_label_delete", user, name, ws, ["label", "-d", value])
                elif kind == "change":
                    self.timed("churn_change_delete", user, name, ws, ["change", "-d", value])
            created = []
            if self.stop.is_set():
                break

    # ----- sampling --------------------------------------------------------

    def proc_status(self, pid):
        values = {}
        try:
            for line in Path(f"/proc/{pid}/status").read_text().splitlines():
                key, _, rest = line.partition(":")
                if key in ("VmRSS", "VmSize", "Threads"):
                    values[key] = int(rest.split()[0])
            values["fds"] = len(os.listdir(f"/proc/{pid}/fd"))
            stat = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
            values["cpu_ticks"] = int(stat[11]) + int(stat[12])
        except (FileNotFoundError, ProcessLookupError, IndexError, ValueError):
            pass
        return values

    def root_sizes(self):
        sizes = {}
        for name in ("metadata.db", "metadata.db-wal", "metadata.db-shm", "state.json"):
            path = self.root / name
            sizes[name] = path.stat().st_size if path.exists() else 0
        blob_bytes = 0
        blob_files = 0
        blobs = self.root / "blobs"
        if blobs.exists():
            for dirpath, _, files in os.walk(blobs):
                for file_name in files:
                    try:
                        blob_bytes += os.path.getsize(os.path.join(dirpath, file_name))
                        blob_files += 1
                    except OSError:
                        pass
        sizes["blob_bytes"] = blob_bytes
        sizes["blob_files"] = blob_files
        tmp = self.root / "tmp"
        sizes["tmp_entries"] = len(os.listdir(tmp)) if tmp.exists() else 0
        total = 0
        for dirpath, _, files in os.walk(self.root):
            for file_name in files:
                try:
                    total += os.path.getsize(os.path.join(dirpath, file_name))
                except OSError:
                    pass
        sizes["root_bytes"] = total
        return sizes

    def window_latency(self, start, end):
        with self.lock:
            window = [op for op in self.ops if start <= op[0] < end]
            self.ops = [op for op in self.ops if op[0] >= end]
        by_ms = sorted(ms for _, op, ms, rc in window if not op.endswith("_harness_error") and rc == 0)
        errors = sum(1 for _, _, _, rc in window if rc != 0)

        def pct(fraction):
            if not by_ms:
                return 0.0
            return round(by_ms[min(len(by_ms) - 1, int(fraction * (len(by_ms) - 1)))], 1)

        return {
            "ops": len(window),
            "errors": errors,
            "p50_ms": pct(0.50),
            "p95_ms": pct(0.95),
            "p99_ms": pct(0.99),
            "max_ms": pct(1.0),
        }

    def sample_row(self, index, window_start, now, clock_ticks):
        status = self.proc_status(self.server.pid) if self.server else {}
        sizes = self.root_sizes()
        latency = self.window_latency(window_start, now)
        cpu = status.get("cpu_ticks", 0)
        row = {
            "t_min": round((now - self.run_started) / 60.0, 2),
            "phase": self.phase,
            "rss_kb": status.get("VmRSS", 0),
            "vsize_kb": status.get("VmSize", 0),
            "threads": status.get("Threads", 0),
            "fds": status.get("fds", 0),
            "cpu_s_total": round(cpu / clock_ticks, 2),
            **sizes,
            **latency,
        }
        return row

    # ----- main ------------------------------------------------------------

    def run(self):
        self.prepare_dirs()
        self.start_server()
        self.setup()
        self.phase = "load"
        workers = [threading.Thread(target=self.worker_loop, args=(name, i), daemon=True)
                   for i, name in enumerate(self.worker_names)]
        for thread in workers:
            thread.start()
        plan = []
        for item in self.args.plan.split(","):
            name, _, seconds = item.partition(":")
            plan.append((name.strip(), int(seconds)))
        clock_ticks = os.sysconf("SC_CLK_TCK")
        csv_path = self.report / "samples.csv"
        fields = None
        writer = None
        handle = open(csv_path, "w", newline="")
        index = 0
        window_start = time.time()
        next_sample = time.time() + self.args.sample_secs
        self.run_started = time.time() - 0.0
        phase_log = []
        try:
            for name, seconds in plan:
                phase_log.append({"phase": name, "seconds": seconds, "start_min": round((time.time() - self.run_started) / 60.0, 2)})
                self.phase = name
                churn_thread = None
                if name == "churn":
                    churn_thread = threading.Thread(target=self.churn, daemon=True)
                    churn_thread.start()
                phase_end = time.time() + seconds
                while time.time() < phase_end:
                    time.sleep(min(1.0, max(0.0, phase_end - time.time())))
                    if time.time() >= next_sample:
                        now = time.time()
                        row = self.sample_row(index, window_start, now, clock_ticks)
                        if writer is None:
                            fields = list(row.keys())
                            writer = csv.DictWriter(handle, fieldnames=fields, lineterminator="\n")
                            writer.writeheader()
                        writer.writerow(row)
                        handle.flush()
                        window_start = now
                        index += 1
                        next_sample = now + self.args.sample_secs
                if churn_thread is not None:
                    churn_thread.join(timeout=600)
            self.phase = "end"
            self.stop.set()
            now = time.time()
            row = self.sample_row(index, window_start, now, clock_ticks)
            if writer is not None:
                writer.writerow(row)
            handle.close()
        finally:
            self.stop.set()
            self.stop_server()
        (self.report / "plan.json").write_text(json.dumps({"phases": phase_log, "run_started": self.run_started}, indent=2))
        meta = {
            "workers": self.args.workers,
            "seed_files": self.args.seed_files,
            "file_bytes": self.args.file_bytes,
            "churn_rounds": self.args.churn_rounds,
            "churn_items": self.args.churn_items,
            "sample_secs": self.args.sample_secs,
            "plan": self.args.plan,
            "server_bin": str(self.args.server_bin),
            "fcc_bin": str(self.args.fcc_bin),
            "port": self.port,
            "env": {k: v for k, v in self.server_env.items() if k not in ("PATH",)},
        }
        (self.report / "run.json").write_text(json.dumps(meta, indent=2))
        top = sorted(self.error_kinds.items(), key=lambda item: -item[1])
        (self.report / "error-kinds.txt").write_text(
            "".join(f"{count}\t{key}\n" for key, count in top)
        )
        return 0


def parse_args(argv):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--server-bin", required=True)
    parser.add_argument("--fcc-bin", required=True)
    parser.add_argument("--work", required=True, help="disposable run directory (wiped on start)")
    parser.add_argument("--port", type=int, default=19831)
    parser.add_argument("--workers", type=int, default=3)
    parser.add_argument("--seed-files", type=int, default=200)
    parser.add_argument("--file-bytes", type=int, default=4096)
    parser.add_argument("--plan", default="load:2400,idle:1260,churn:420,load:1500")
    parser.add_argument("--sample-secs", type=int, default=60)
    parser.add_argument("--churn-rounds", type=int, default=3)
    parser.add_argument("--churn-items", type=int, default=12)
    parser.add_argument("--store", action="store_true", help="FORCECRAFT_METADATA_STORE=1")
    parser.add_argument("--lazy", action="store_true", help="FORCECRAFT_METADATA_LAZY_REVISIONS=1")
    parser.add_argument("--server-env", action="append", default=[], metavar="KEY=VALUE")
    return parser.parse_args(argv)


def main(argv=None):
    args = parse_args(sys.argv[1:] if argv is None else argv)
    if args.workers < 1 or args.workers > 4:
        print("workers must be between 1 and 4", file=sys.stderr)
        return 1
    harness = Harness(args)
    try:
        return harness.run()
    except RuntimeError as error:
        print(f"resource-soak: {error}", file=sys.stderr)
        harness.stop.set()
        harness.stop_server()
        return 1


if __name__ == "__main__":
    sys.exit(main())
