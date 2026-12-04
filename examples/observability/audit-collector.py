#!/usr/bin/env python3
"""Collect ForceCraft audit JSON lines on a local UDP or TCP socket.

This is a small example collector, not a hardened log service. It checks the
documented record shape, appends accepted lines to a rotating JSONL file and
keeps malformed input in a separate file. Bind it to loopback or a trusted
management network; the shipper itself does not provide TLS.

Run `--self-test` to exercise the socket path on loopback without touching the
configured output paths.
"""

from __future__ import annotations

import argparse
import json
import os
import signal
import socket
import socketserver
import sys
import tempfile
import threading
import time
from collections import Counter
from pathlib import Path
from typing import Any

# The documented audit record. Validation is structural only; values are not
# interpreted and future extra fields are accepted.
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
MAX_LINE = 1 << 20
DEFAULT_CONFIG = Path(__file__).with_name("audit-collector.json")
DEFAULTS: dict[str, Any] = {
    "listen": "127.0.0.1:5514",
    "protocol": "udp",
    "output": "audit-collector.jsonl",
    "rejects": "audit-collector.rejects.jsonl",
    "max_bytes": 64 * 1024 * 1024,
    "backups": 7,
    "stats_secs": 60,
}


class RotatingJsonl:
    """Append-only JSONL file with a byte cap and simple rotated backups."""

    def __init__(self, path: Path, max_bytes: int, backups: int) -> None:
        self.path = path
        self.max_bytes = max_bytes
        self.backups = backups
        self._lock = threading.Lock()
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self._size = self.path.stat().st_size if self.path.exists() else 0
        self._file = self._open()

    def _open(self) -> Any:
        fd = os.open(self.path, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
        return os.fdopen(fd, "a", encoding="utf-8", newline="\n")

    def _rotate(self) -> None:
        self._file.close()
        if self.backups == 0:
            try:
                self.path.unlink()
            except FileNotFoundError:
                pass
        else:
            oldest = self.path.with_name(f"{self.path.name}.{self.backups}")
            try:
                oldest.unlink()
            except FileNotFoundError:
                pass
            for index in range(self.backups - 1, 0, -1):
                source = self.path.with_name(f"{self.path.name}.{index}")
                target = self.path.with_name(f"{self.path.name}.{index + 1}")
                if source.exists():
                    os.replace(source, target)
            if self.path.exists():
                os.replace(self.path, self.path.with_name(f"{self.path.name}.1"))
        self._size = 0
        self._file = self._open()

    def write(self, text: str) -> None:
        line = text if text.endswith("\n") else text + "\n"
        raw = line.encode("utf-8")
        with self._lock:
            if self._size + len(raw) > self.max_bytes:
                self._rotate()
            self._file.write(line)
            self._file.flush()
            self._size += len(raw)

    def close(self) -> None:
        with self._lock:
            if not self._file.closed:
                self._file.close()


class Collector:
    """Validate incoming lines and route them to the output or reject file."""

    def __init__(self, output: RotatingJsonl, rejects: RotatingJsonl) -> None:
        self.output = output
        self.rejects = rejects
        self.counts: Counter[str] = Counter()
        self._lock = threading.Lock()

    def _bump(self, key: str) -> None:
        with self._lock:
            self.counts[key] += 1

    def _write(self, sink: RotatingJsonl, line: str, kind: str) -> None:
        try:
            sink.write(line)
        except OSError as error:
            print(f"audit-collector: cannot write {sink.path}: {error}", file=sys.stderr)
            self._bump("errors")
            return
        self._bump(kind)

    def reject(self, text: str, reason: str) -> None:
        body = text.strip()
        record = {
            "time": int(time.time()),
            "reason": reason,
            # Truncated raw input helps debugging. It can contain user, client,
            # path or argument text, so the reject file stays 0600 as well.
            "raw": body[:4096],
        }
        self._write(self.rejects, json.dumps(record, ensure_ascii=False), "rejected")

    def accept(self, raw: bytes, _peer: Any = None) -> None:
        text = raw.decode("utf-8", "replace").strip()
        if not text:
            self._bump("empty")
            return
        if len(text) > MAX_LINE:
            self.reject(text[:MAX_LINE], "line too long")
            return
        try:
            value = json.loads(text)
        except json.JSONDecodeError as error:
            self.reject(text, f"invalid json: {error.msg}")
            return
        if not isinstance(value, dict):
            self.reject(text, "not a JSON object")
            return
        missing = [name for name in REQUIRED_FIELDS if name not in value]
        if missing:
            self.reject(text, "missing field(s): " + ", ".join(missing))
            return
        wrong = [
            name
            for name, expected in FIELD_TYPES.items()
            if not isinstance(value[name], expected)
        ]
        if wrong:
            self.reject(text, "wrong type for field(s): " + ", ".join(wrong))
            return
        # Keep the server's line unchanged; local consumers already parse it.
        self._write(self.output, text, "accepted")

    def snapshot(self) -> dict[str, int]:
        with self._lock:
            return dict(self.counts)

    def close(self) -> None:
        self.output.close()
        self.rejects.close()


class _UdpServer(socketserver.ThreadingUDPServer):
    allow_reuse_address = True
    daemon_threads = True


class _TcpServer(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True


class _UdpHandler(socketserver.BaseRequestHandler):
    def handle(self) -> None:
        data, _socket = self.request
        self.server.collector.accept(data, self.client_address)  # type: ignore[attr-defined]


class _TcpHandler(socketserver.StreamRequestHandler):
    def handle(self) -> None:
        collector = self.server.collector  # type: ignore[attr-defined]
        while True:
            raw = self.rfile.readline(MAX_LINE + 1)
            if not raw:
                break
            if len(raw) > MAX_LINE and not raw.endswith(b"\n"):
                collector.reject(raw, "line too long")
                while raw and not raw.endswith(b"\n"):
                    raw = self.rfile.readline(MAX_LINE + 1)
                continue
            collector.accept(raw, self.client_address)


class ConfigError(ValueError):
    pass


def parse_host_port(value: str) -> tuple[str, int]:
    value = value.strip()
    if value.startswith("["):
        host, rest = value[1:].split("]", 1)
        if not rest.startswith(":"):
            raise ConfigError(f"missing port in {value!r}")
        port_text = rest[1:]
    else:
        host, separator, port_text = value.rpartition(":")
        if not separator:
            raise ConfigError(f"missing host:port in {value!r}")
    if not host:
        raise ConfigError(f"missing host in {value!r}")
    try:
        port = int(port_text)
    except ValueError as error:
        raise ConfigError(f"invalid port in {value!r}") from error
    if not 1 <= port <= 65535:
        raise ConfigError(f"port out of range in {value!r}")
    return host, port


def load_config(path: Path | None, overrides: dict[str, Any]) -> dict[str, Any]:
    config = dict(DEFAULTS)
    config_path = path
    if config_path is None and DEFAULT_CONFIG.exists():
        config_path = DEFAULT_CONFIG
    if config_path is not None:
        try:
            with config_path.open(encoding="utf-8") as handle:
                loaded = json.load(handle)
        except (OSError, json.JSONDecodeError) as error:
            raise ConfigError(f"cannot read {config_path}: {error}") from error
        if not isinstance(loaded, dict):
            raise ConfigError(f"{config_path} must contain a JSON object")
        config.update(loaded)
    for key, value in overrides.items():
        if value is not None:
            config[key] = value
    return config


def validate_config(config: dict[str, Any]) -> None:
    errors: list[str] = []
    if config.get("protocol") not in ("udp", "tcp"):
        errors.append("protocol must be 'udp' or 'tcp'")
    listen = config.get("listen")
    if not isinstance(listen, str):
        errors.append("listen must be a host:port string")
    else:
        try:
            parse_host_port(listen)
        except ConfigError as error:
            errors.append(str(error))
    for key in ("output", "rejects"):
        if not isinstance(config.get(key), str) or not config[key].strip():
            errors.append(f"{key} must be a non-empty path")
    if isinstance(config.get("output"), str) and isinstance(config.get("rejects"), str):
        if config["output"] == config["rejects"]:
            errors.append("output and rejects must be different paths")
    for key in ("max_bytes",):
        value = config.get(key)
        if not isinstance(value, int) or isinstance(value, bool) or value <= 0:
            errors.append(f"{key} must be a positive integer")
    for key in ("backups", "stats_secs"):
        value = config.get(key)
        if not isinstance(value, int) or isinstance(value, bool) or value < 0:
            errors.append(f"{key} must be a non-negative integer")
    if errors:
        raise ConfigError("; ".join(errors))


def server_for(protocol: str, host: str) -> type[socketserver.BaseServer]:
    base: type[socketserver.BaseServer] = _UdpServer if protocol == "udp" else _TcpServer
    if ":" in host:
        return type(f"_V6{base.__name__}", (base,), {"address_family": socket.AF_INET6})
    return base


def make_server(
    protocol: str, host: str, port: int, collector: Collector
) -> socketserver.BaseServer:
    handler = _UdpHandler if protocol == "udp" else _TcpHandler
    server = server_for(protocol, host)((host, port), handler)
    server.collector = collector  # type: ignore[attr-defined]
    return server


def stats_text(collector: Collector) -> str:
    counts = collector.snapshot()
    return (
        f"accepted={counts.get('accepted', 0)} "
        f"rejected={counts.get('rejected', 0)} "
        f"empty={counts.get('empty', 0)} "
        f"errors={counts.get('errors', 0)}"
    )


def run(config: dict[str, Any]) -> int:
    output = RotatingJsonl(
        Path(config["output"]).expanduser(),
        int(config["max_bytes"]),
        int(config["backups"]),
    )
    rejects = RotatingJsonl(
        Path(config["rejects"]).expanduser(),
        int(config["max_bytes"]),
        int(config["backups"]),
    )
    collector = Collector(output, rejects)
    host, port = parse_host_port(config["listen"])
    server = make_server(config["protocol"], host, port, collector)
    thread = threading.Thread(
        target=server.serve_forever, name="forcecraft-audit-collector", daemon=True
    )
    thread.start()
    print(
        f"audit-collector: {config['protocol']} listening on {config['listen']} "
        f"-> {output.path}",
        flush=True,
    )

    stop = threading.Event()

    def request_stop(_signum: int, _frame: Any) -> None:
        stop.set()

    signal.signal(signal.SIGINT, request_stop)
    signal.signal(signal.SIGTERM, request_stop)

    stats_secs = int(config["stats_secs"])
    next_stats = time.monotonic() + stats_secs if stats_secs else None
    try:
        while not stop.wait(1.0):
            if next_stats is not None and time.monotonic() >= next_stats:
                print(f"audit-collector: {stats_text(collector)}", flush=True)
                next_stats = time.monotonic() + stats_secs
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)
        collector.close()
    print(f"audit-collector: stopped ({stats_text(collector)})", flush=True)
    return 0


def free_port(protocol: str) -> int:
    kind = socket.SOCK_DGRAM if protocol == "udp" else socket.SOCK_STREAM
    with socket.socket(socket.AF_INET, kind) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def self_test(protocol: str) -> int:
    valid = {
        "time": int(time.time()),
        "user": "alice",
        "client": "ws-a",
        "func": "submit",
        "ip": "127.0.0.1",
        "args": "//depot/a.txt",
        "result": "state-changed",
    }
    valid_line = json.dumps(valid)
    with tempfile.TemporaryDirectory(prefix="fc-audit-collector-") as directory:
        root = Path(directory)
        port = free_port(protocol)
        output = RotatingJsonl(root / "collector.jsonl", 1 << 20, 2)
        rejects = RotatingJsonl(root / "collector.rejects.jsonl", 1 << 20, 2)
        collector = Collector(output, rejects)
        server = make_server(protocol, "127.0.0.1", port, collector)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            if protocol == "udp":
                with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
                    sock.sendto(valid_line.encode(), ("127.0.0.1", port))
                    sock.sendto(b"not-json", ("127.0.0.1", port))
            else:
                with socket.create_connection(("127.0.0.1", port), timeout=3) as sock:
                    sock.sendall((valid_line + "\nnot-json\n").encode())
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                if (
                    output.path.exists()
                    and output.path.stat().st_size > 0
                    and rejects.path.exists()
                    and rejects.path.stat().st_size > 0
                ):
                    break
                time.sleep(0.02)
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=5)
            collector.close()

        accepted = [
            json.loads(line)
            for line in output.path.read_text(encoding="utf-8").splitlines()
            if line.strip()
        ]
        rejected = [
            json.loads(line)
            for line in rejects.path.read_text(encoding="utf-8").splitlines()
            if line.strip()
        ]
        counts = collector.snapshot()
        problems: list[str] = []
        if len(accepted) != 1 or accepted[0].get("func") != "submit":
            problems.append(f"accepted lines: {accepted!r}")
        if len(rejected) != 1 or "invalid json" not in rejected[0].get("reason", ""):
            problems.append(f"rejected lines: {rejected!r}")
        if counts.get("accepted") != 1 or counts.get("rejected") != 1:
            problems.append(f"counters: {counts!r}")
        if problems:
            print("audit-collector self-test: failed", file=sys.stderr)
            for problem in problems:
                print(f"  {problem}", file=sys.stderr)
            return 1
    print(f"audit-collector self-test: ok (protocol={protocol})")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, help="JSON config file")
    parser.add_argument("--protocol", choices=("udp", "tcp"))
    parser.add_argument("--listen", help="host:port to bind")
    parser.add_argument("--output", help="accepted-line JSONL path")
    parser.add_argument("--rejects", help="malformed-line JSONL path")
    parser.add_argument("--max-bytes", type=int)
    parser.add_argument("--backups", type=int)
    parser.add_argument("--stats-secs", type=int)
    parser.add_argument("--check", action="store_true", help="validate config and exit")
    parser.add_argument("--self-test", action="store_true", help="exercise loopback delivery")
    args = parser.parse_args(argv)

    if args.self_test:
        return self_test(args.protocol or "udp")

    overrides = {
        "protocol": args.protocol,
        "listen": args.listen,
        "output": args.output,
        "rejects": args.rejects,
        "max_bytes": args.max_bytes,
        "backups": args.backups,
        "stats_secs": args.stats_secs,
    }
    try:
        config = load_config(args.config, overrides)
        validate_config(config)
    except ConfigError as error:
        print(f"audit-collector: {error}", file=sys.stderr)
        return 2

    if args.check:
        print(json.dumps(config, indent=2, sort_keys=True))
        print("audit-collector: config ok")
        return 0

    try:
        return run(config)
    except (ConfigError, OSError) as error:
        print(f"audit-collector: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
