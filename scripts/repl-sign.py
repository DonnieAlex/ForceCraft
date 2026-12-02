#!/usr/bin/env python3
"""Sign or verify a ForceCraft internal replication frame.

ForceCraft signs replication payloads with HMAC-SHA256 over:

    ASCII(decimal timestamp) || ":" || payload bytes

The result is lowercase hex. State frames sign their JSON `data`; an
`fc-dumpstate` request signs the fixed literal ``fc-dumpstate``. Signed frames
never carry the shared secret. The secret is read from ``--secret`` or, when
omitted, from ``FORCECRAFT_REPL_SECRET``; it is never printed.

Examples
--------
Sign a snapshot payload and print the wire fields::

    FORCECRAFT_REPL_SECRET=... ./scripts/repl-sign.py sign \
        --payload-file /tmp/state.json

Sign or verify the fixed dump-request payload::

    FORCECRAFT_REPL_SECRET=... ./scripts/repl-sign.py sign --payload fc-dumpstate
    FORCECRAFT_REPL_SECRET=... ./scripts/repl-sign.py verify --payload fc-dumpstate \
        --ts 1795949815 --mac <hex>

Verify a captured frame (exit status 0 means valid)::

    FORCECRAFT_REPL_SECRET=... ./scripts/repl-sign.py verify \
        --payload-file /tmp/state.json --ts 1764374400 --mac <hex>

By default payload bytes are used verbatim. Use ``--strip-trailing-newline``
when a file or pipe ends with a newline that is not part of the payload.
"""

from __future__ import annotations

import argparse
import hashlib
import hmac
import os
import sys
import time

DEFAULT_WINDOW_SECONDS = 300


def _secret(args: argparse.Namespace) -> str:
    secret = args.secret if args.secret is not None else os.environ.get(
        "FORCECRAFT_REPL_SECRET", ""
    )
    if not secret:
        raise SystemExit(
            "repl-sign: no secret; pass --secret or set FORCECRAFT_REPL_SECRET"
        )
    return secret


def _payload(args: argparse.Namespace) -> bytes:
    if args.payload_file is not None:
        with open(args.payload_file, "rb") as handle:
            data = handle.read()
    elif args.payload is not None:
        data = args.payload.encode("utf-8")
    else:
        data = sys.stdin.buffer.read()
    if args.strip_trailing_newline and data.endswith(b"\n"):
        data = data[:-1]
        if data.endswith(b"\r"):
            data = data[:-1]
    return data


def _mac(secret: str, timestamp: int, payload: bytes) -> str:
    message = str(timestamp).encode("ascii") + b":" + payload
    return hmac.new(secret.encode("utf-8"), message, hashlib.sha256).hexdigest()


def _add_common(parser: argparse.ArgumentParser) -> None:
    parser.add_argument(
        "--secret",
        help="shared secret (default: $FORCECRAFT_REPL_SECRET)",
    )
    group = parser.add_mutually_exclusive_group()
    group.add_argument(
        "--payload",
        help="payload text (JSON data, or the literal 'fc-dumpstate' for a dump request)",
    )
    group.add_argument("--payload-file", help="read the payload from this file")
    parser.add_argument(
        "--strip-trailing-newline",
        action="store_true",
        help="drop one trailing LF (and CR) from a file or stdin payload",
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Sign or verify ForceCraft replication frames (HMAC-SHA256)."
    )
    subparsers = parser.add_subparsers(dest="command", required=True)

    sign = subparsers.add_parser("sign", help="print ts/mac for a payload")
    _add_common(sign)
    sign.add_argument(
        "--ts",
        type=int,
        default=None,
        help="Unix timestamp to sign (default: now)",
    )

    verify = subparsers.add_parser("verify", help="verify a timestamped MAC")
    _add_common(verify)
    verify.add_argument("--ts", type=int, required=True, help="Unix timestamp")
    verify.add_argument("--mac", required=True, help="hex MAC from the frame")
    verify.add_argument(
        "--window",
        type=int,
        default=None,
        help="accepted clock skew in seconds "
        "(default: $FORCECRAFT_REPL_WINDOW_SECONDS or 300)",
    )

    args = parser.parse_args(argv)
    secret = _secret(args)
    payload = _payload(args)

    if args.command == "sign":
        timestamp = args.ts if args.ts is not None else int(time.time())
        mac = _mac(secret, timestamp, payload)
        print(f"ts={timestamp}")
        print(f"mac={mac}")
        return 0

    expected = _mac(secret, args.ts, payload)
    window = args.window
    if window is None:
        raw = os.environ.get("FORCECRAFT_REPL_WINDOW_SECONDS", "")
        try:
            window = int(raw)
        except ValueError:
            window = DEFAULT_WINDOW_SECONDS
    # Compare the tag before freshness so a bad tag is never reported as a
    # merely stale frame.
    if not hmac.compare_digest(expected, args.mac.strip().lower()):
        print("repl-sign: MAC mismatch", file=sys.stderr)
        return 1
    now = int(time.time())
    if abs(now - args.ts) > window:
        print(
            f"repl-sign: timestamp is outside the {window}s window "
            f"(now={now}, ts={args.ts})",
            file=sys.stderr,
        )
        return 1
    print(f"ok: ts={args.ts} mac={args.mac.strip().lower()}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
