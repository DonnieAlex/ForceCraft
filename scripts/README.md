# Scripts

## Server installers

- `install-server-linux.sh` installs the server, service account, directories,
  environment file, and systemd unit. Run `--help` for options and `--dry-run`
  to preview without changing the host. `--uninstall` now removes the unit,
  firewall rule, binary, config/env and data by default; `--keep-state` opts
  into retaining state and the service account (`--purge` stays accepted as a
  compatibility no-op).
- `install-server-windows.ps1` performs the equivalent Windows installation and
  creates a native `ForceCraft` service. Run it from an elevated PowerShell;
  use `-WhatIf` to preview. `install-server-windows.cmd` is a double-click /
  elevated-prompt wrapper. `-Uninstall` removes the service, firewall rule,
  installed binary, environment file, data and configuration directories by
  default; add `-KeepState` to retain data/config, while `-Purge` stays accepted
  as a compatibility no-op. Both files ship in the flat 17-entry
  `forcecraft-windows-x86_64.zip` release archive beside all five Windows
  x86_64 PE executables (`forcecraft.exe`, `forcecraft-proxy.exe`,
  `forcecraft-broker.exe`, `fcc.exe`, `forcecraft-gui.exe`), the per-user
  `install-user-windows.ps1` installer, the installation guide, the service
  checklist, the SBOM and the notice set; `-Source` defaults to
  `forcecraft.exe` beside the script. All five binaries are release-built,
  PE-checked and string-scanned; the `forcecraft.exe`/`fcc.exe` service path is
  live-smoke tested from the unpacked files on `windows-latest`. The checksum
  is checksum-only, Windows desktop association and the single-instance
  listener remain unsupported, and the runtime behaviour of the proxy, broker
  and GUI binaries on Windows is not live-smoke tested. The live smoke script is
  `scripts/tests/test-windows-service-smoke.ps1` (it accepts `-ServerExe`,
  `-ClientExe` and `-InstallerPath`) and the checklist is
  [`docs/windows-service-smoke.md`](../docs/windows-service-smoke.md).

- `install-user-windows.ps1` installs `fcc.exe` and `forcecraft-gui.exe` for a
  final Windows user without administrator rights. It looks beside the script
  first, then in `-SourceDir`, copies both into `%LOCALAPPDATA%\ForceCraft\bin`,
  adds that directory once to the user `Path` in `HKCU:\Environment` while
  preserving `REG_EXPAND_SZ` and broadcasting `WM_SETTINGCHANGE`, writes an
  embedded original ForceCraft icon derived from `assets/logo/forcecraft-mark-256.png`
  (provenance in [`../ASSETS.md`](../ASSETS.md)), and creates
  `%APPDATA%\Microsoft\Windows\Start Menu\Programs\ForceCraft.lnk`. `-NoGui` /
  `--no-gui` and `-NoCli` / `--no-cli` scope either operation;
  `-Uninstall` / `--uninstall` removes the managed files, shortcut, icon, exact
  Path entry and empty directories, and refuses paths outside those user
  locations. `-WhatIf` is side-effect free. The live check is
  `scripts/tests/test-user-installer-windows.ps1`.

Only one server process should own a given state directory.

## Desktop client registration

`install-gui-desktop-linux.sh` writes a per-user `.desktop` entry for
`forcecraft-gui` with `MimeType=text/plain;` and `%f`, so a file chosen in the
desktop is passed to the client as a launch path. It is separate from the
server installer and never needs root. `--default` also sets the handler,
`--dry-run` prints every action, and `--uninstall` removes only this entry.

```sh
scripts/install-gui-desktop-linux.sh --dry-run
scripts/install-gui-desktop-linux.sh --bin /usr/local/bin/forcecraft-gui
scripts/install-gui-desktop-linux.sh --uninstall
scripts/tests/test-install-gui-desktop.sh
```

The Linux release tarball ships the script as an opt-in post-install step and
does not run a package association hook. It writes `Icon=forcecraft` and
installs the shipped original `forcecraft.svg` into the user icon directory;
`--uninstall` removes the entry and the installed icon. See
[`docs/os-integration.md`](../docs/os-integration.md).

## Linux end-user installer

`scripts/install-client-linux.sh` installs `fcc` and `forcecraft-gui` for a
normal user (no root) into `$HOME/.local/bin`, adds a bounded idempotent PATH
block to shell profiles, writes a XDG `.desktop` entry with an original embedded
ForceCraft SVG icon, and supports `--no-gui`, `--no-cli`, `--dry-run` and full
`--uninstall` cleanup. See [`docs/linux-user-installer.md`](../docs/linux-user-installer.md)
and `scripts/tests/test-install-client-linux.sh`.

# Load harness

`load-server.py` starts a fresh server, creates real client workspaces, seeds
files, and runs concurrent read, submit and sync phases. It reports latency
percentiles, throughput, error counts, peak RSS, CPU time and metadata rows.

```sh
cargo build --release -p forcecraft -p forcecraft-client
scripts/load-server.py --profile quick
scripts/load-server.py --profile full --out /tmp/load-p4
scripts/load-server.py --profile full --client fcc --out /tmp/load-fcc
```

Published results and methodology are in
[`docs/load-benchmarks.md`](../docs/load-benchmarks.md). Override phase sizes
with `--clients`, `--reads`, `--read-concurrency`, `--submits`,
`--submit-concurrency`, `--syncs`, `--sync-concurrency`, `--seed-files` and
`--file-size`. The harness needs the official `p4` binary for workspace setup.

# Session storm

`session-storm.sh` opens many simultaneous protocol connections from one
process (via `fccload`) and reports command latency, errors, server peak RSS
and peak thread count. It seeds one file so read commands are meaningful.

```sh
cargo build --release -p forcecraft -p forcecraft-client
scripts/session-storm.sh --sessions 1000
scripts/session-storm.sh --sessions 500 --iterations 10
scripts/session-storm.sh --sessions 1000 --command user-fstat --arg //depot/seed.txt
scripts/session-storm.sh --sessions 1000 --mixed   # half reads, half user-add
```

Results are published in [`docs/load-benchmarks.md`](../docs/load-benchmarks.md).

# Metadata migration tooling

`metadata-sqlite.py` is an offline schema/migration/benchmark tool for the
SQLite metadata transition. It exports a `state.json` into normalized tables
(files/revisions/changes/opened/have/entities/meta), imports it back, verifies
canonical equality, and benchmarks JSON versus SQLite. It does not touch a
running server.

# GUI evidence index

`check-evidence-index.sh` is a read-only round/release gate for the numbered
files under `docs/gui-parity/evidence/EV-010/`. It fails on a duplicate number,
a gap in the `1..N` sequence, or a file that the evidence index/README does not
name. It never moves or renames anything; failures list every problem so a
human can assign the next free number and update the index.

```sh
scripts/check-evidence-index.sh
scripts/check-evidence-index.sh --quiet
scripts/check-evidence-index.sh --dir docs/gui-parity/evidence/EV-010
```

# GUI screenshot evidence

`gui-screenshot.sh` drives the GUI's existing acceptance capture hooks. It
starts a disposable ForceCraft server on a free loopback port, creates a small
real workspace with two submitted revisions and one pending edit, launches the
GUI on the current X11/Xwayland display or a private Xvfb display, waits for the
initial load and any selection hook to settle, and writes the rendered frame.

The helper never builds and never contacts a hosted service. It stops only the
processes it starts, and it refuses a Wayland-only session without XWayland or
Xvfb with an explicit reason.

```sh
# One view to one file.
scripts/gui-screenshot.sh --view files --out /tmp/opencode/files.ppm

# A numbered set for EV-010 (PNG needs ImageMagick).
scripts/gui-screenshot.sh --out-dir docs/gui-parity/evidence/EV-010 \
  --start-number 750 --format png \
  --view files --view pending --view submitted --view history \
  --view workspaces --view dashboard --view branches --view labels --view jobs

# Primary view set in one command.
scripts/gui-screenshot.sh --view all --out-dir /tmp/opencode/gui-frames

# Selection-driven views use //depot/src/hello.txt by default.
scripts/gui-screenshot.sh --view history --out /tmp/opencode/history.ppm
scripts/gui-screenshot.sh --view diff --select //depot/src/hello.txt \
  --out /tmp/opencode/diff.ppm
scripts/gui-screenshot.sh --view find --find '*.txt' \
  --out /tmp/opencode/find.ppm

# Pass a real argv launch path; @WS@ names the seeded workspace.
scripts/gui-screenshot.sh --view files --launch '@WS@/src/hello.txt' \
  --out /tmp/opencode/launch.ppm

# Prerequisites only; starts no server and no GUI.
scripts/gui-screenshot.sh --check

# Real smoke capture into the sandbox, then remove it.
scripts/gui-screenshot.sh --smoke

# Focused plumbing tests with fake server/client/GUI binaries.
scripts/tests/test-gui-screenshot.sh
```

Views: `files`, `pending`, `submitted`, `history`, `workspaces`, `streams`,
`branches`, `labels`, `jobs`, `groups`, `streamgraph`, `dashboard`, the
selection-driven `history`, `revgraph`, `tlv`, `diff`, `preview`, and `find`.
`all` expands to the primary set. `--out` is for a single view; `--out-dir`
numbers files as `NNN-<view>.<format>`, so a caller chooses the evidence block
and updates the index.

Binaries default to `target/debug/forcecraft-gui` (then release),
`target/release/forcecraft` and `target/release/fcc`. Override them with
`GUI_BIN`, `SERVER_BIN` and `FCC`, or `--gui`, `--server` and `--fcc`. The
sandbox is under `FORCECRAFT_GUI_SHOT_TMPDIR` (default `TMPDIR`, then
`/tmp/opencode` when writable); `--keep` leaves the server log and raw PPMs for
inspection.

The GUI side is the existing PPM hook:
`FORCECRAFT_GUI_SCREENSHOT=<path>` writes a binary PPM,
`FORCECRAFT_GUI_SCREENSHOT_EXIT=1` closes afterwards,
`FORCECRAFT_GUI_SCREENSHOT_READY=1` waits for a settled view, and
`FORCECRAFT_GUI_READY_FILE=<path>` writes the `ready` marker once the load and
any `_SELECT`/`_OPEN` work has drained. `_DELAY` remains the fallback for older
binaries that do not know the readiness flag. All hooks are inert unless set.

Limitations:

- The capture needs X11 or Xvfb because egui's screenshot event is delivered by
  the X11 windowing path. Wayland-only sessions are refused rather than
  producing a blank or missing frame; start Xwayland or install Xvfb.
- PNG output needs ImageMagick (`magick` or `convert`). PPM output needs only
  the GUI and a display.
- The seed covers files, two submitted changes and one pending edit. Label,
  branch, job and group specs are best effort; a view whose optional spec the
  server rejects can still be captured but may be empty. Streams and other
  spec-only data are not seeded.
- The frame is deterministic for a fixed window size and seed, but window
  geometry is best effort on some compositors and live server timestamps still
  advance. Compare content, not bytes, across runs.
- The helper is a capture driver, not a parity gate. It does not run the full
  GUI suite, does not validate behaviour, and must not be used to replace the
  per-task acceptance steps.

# Replication signing

`repl-sign.py` (standard library only) produces or verifies the `ts`/`mac`
fields of internal replication frames. The MAC is HMAC-SHA256 under
`FORCECRAFT_REPL_SECRET` over `ASCII(ts) + ":" + payload`; payload bytes are used
verbatim unless `--strip-trailing-newline` is passed. State frames sign the JSON
`data`; `fc-dumpstate` requests sign the fixed literal `fc-dumpstate`. Signed
frames do not contain the secret.

```sh
FORCECRAFT_REPL_SECRET=... scripts/repl-sign.py sign --payload-file state.json
FORCECRAFT_REPL_SECRET=... scripts/repl-sign.py verify --payload-file state.json \
    --ts 1795949815 --mac 390422826fb0a621fde5c637b8285770829d48264cb3b9dc16330093328766d6
FORCECRAFT_REPL_SECRET=... scripts/repl-sign.py sign --payload fc-dumpstate
```

# Backup and restore

- `backup-server.sh` copies a checkpoint (or the current state) plus exactly the
  referenced content-addressed blobs into a root-shaped destination and verifies
  every blob by size and SHA-256. Use `--checkpoint checkpoint.N`, `--force`
  for a non-empty destination, and `--no-verify` only for trusted local copies.
- The primary metadata store is `metadata.db` (SQLite, WAL). The script copies
  it with `sqlite3 ... ".backup"` when available (otherwise as a database plus
  `-wal`/`-shm`); legacy `state.json` roots are still accepted as a fallback.
- Create a checkpoint first (`fcc admin checkpoint`) so the bundle is a stable
  point in time. Checkpoints are SQLite snapshots (`checkpoint.N.db`) plus a
  `checkpoint.N.blobs` manifest.
- Keep 7 daily, 4 weekly and 6 monthly bundles, with at least three verified
  bundles and one copy off-host. Retention, the proof required before deletion
  and the safe pruning order are in
  [`docs/backup-retention.md`](../docs/backup-retention.md). Never prune the
  only verified bundle, and verify a bundle with `verify-backup.sh` at deletion
  time rather than trusting an older report.
- `verify-backup.sh` re-checks a bundle before a restore. It is read-only: it
  opens `metadata.db` through `sqlite3` (or the Python fallback), checks every
  database-referenced blob against its recorded size and digest, confirms the
  manifest covers the references, and requires private files to be owner-only.
  Missing or corrupt entries are listed and the script exits nonzero. Use
  `--quiet` for exit status only. Chunked bodies are checked through their
  `c1.` manifest: every named chunk must be present with the recorded length,
  the chunk lengths must add up to the body size, and the body size and MD5
  must match the database row.
- `upgrade-drill.sh` proves the upgrade/rollback procedure on a disposable
  install layout: seed a server, checkpoint and verify a bundle, save the
  pre-upgrade binary/environment/root, replace the staged binary and
  environment, serve old and new data, then restore the saved pair and confirm
  the pre-upgrade state is back. It runs the Linux installer only with
  `--dry-run` and never touches systemd or system paths. Without `--new-binary`
  the replacement is the same build, so it proves the procedure rather than a
  schema upgrade. See
  [`docs/upgrade-rollback.md`](../docs/upgrade-rollback.md) and
  [`docs/gui-parity/evidence/EV-010/137-upgrade-drill.txt`](../docs/gui-parity/evidence/EV-010/137-upgrade-drill.txt).
- `restore-drill-gate.sh` is the opt-in round-gate wrapper for
  `restore-drill.sh`. It applies a total wall-clock bound, passes a bounded
  per-command timeout and never builds. When the release binaries, required
  commands or a writable sandbox are missing it prints a `SKIP` line naming
  every reason and exits 0, so an unavailable checkout does not fail a round;
  `--require` makes a skip fatal. `--dry-run` checks readiness, `--keep`
  forwards the drill sandbox, and the wrapper is not part of the scheduled
  build or every PR.

  ```sh
  SERVER_BIN=... FCC=... scripts/restore-drill-gate.sh --timeout 240
  scripts/restore-drill-gate.sh --dry-run
  scripts/tests/test-restore-drill-gate.sh
  ```

- `prune-checkpoints.sh` is the dry-run-first retention helper. It scans
  `--dir` for checkpoint pairs and bundle directories, verifies bundles with
  `verify-backup.sh` at removal time, and keeps at least three verified bundles
  plus the newest three checkpoints. It never removes the checkpoint recorded
  by the newest verified bundle. `--store` points at the verified bundle store
  used as proof for checkpoint removal; bundles found only there are never
  deleted. `--keep N` raises the newest-N target. Without `--apply` it only
  prints the plan.

  ```sh
  scripts/prune-checkpoints.sh --dir /var/lib/forcecraft \
    --store /var/backups/forcecraft            # dry run
  scripts/prune-checkpoints.sh --dir /var/lib/forcecraft \
    --store /var/backups/forcecraft --apply    # after the policy checks
  scripts/tests/test-prune-checkpoints.sh      # temp fixtures, no server root
  ```

  It enforces the documented minimums, not the full 7/4/6 promotion: review the
  dry run and set `--keep` so the tiers the site needs are protected. The helper
  also cannot prove an off-host copy, a recent restore drill or live
  `verifyblobs` health; see
  [`docs/backup-retention.md`](../docs/backup-retention.md) section 3.
- Restore by stopping the server, replacing `metadata.db` (or legacy
  `state.json`/`state.json.prev`) and `blobs/` with the bundle contents, then
  running `fcc admin verifyblobs`. A restored legacy JSON is migrated to
  `metadata.db` on the next server start.

# Parity harness

`scripts/parity.sh` checks that the ForceCraft server behaves the same for the
official `p4` client and for `fcc`. It starts one disposable server, registers
one user/client/workspace, runs the same commands through both clients, and
fails on any difference in stdout, stderr, or exit status.

This is a verification tool: it does not build fixtures into the server and it
does not change Rust sources.

## Quick start

```sh
scripts/parity.sh                 # compare p4 and fcc
scripts/parity.sh --fcc-only      # smoke-test server + fcc without p4
scripts/parity.sh --keep          # keep the sandbox and logs for inspection
scripts/parity.sh --timeout 30    # per-command timeout in seconds
```

The defaults assume the release binaries are in `target/release`. If either is
missing, the script runs `cargo build --release` from the repository root. It
also adds `$HOME/.cargo/bin` to `PATH`. Existing binaries are used as-is, so
rebuild (`cargo build --release`) after changing Rust sources before trusting a
local parity run.

The official client is resolved from `P4BIN`, or from `p4` on `PATH`:

```sh
P4BIN=/path/to/p4 scripts/parity.sh
```

## Options and environment

| Option / variable | Meaning |
|---|---|
| `--fcc-only` | Smoke test: run every case through `fcc`, check exit status and key output, and never invoke `p4`. |
| `--keep` | Leave the temporary sandbox (server log, captures) on disk. |
| `--timeout SECONDS` | Per-command timeout; default `20` (also `PARITY_TIMEOUT`). |
| `P4BIN` | Path to the official `p4` client. |
| `FCC` | Path to the `fcc` binary. |
| `SERVER_BIN` | Path to the `forcecraft` server binary. |
| `PARITY_TMPDIR` | Parent directory for the sandbox; default `/tmp`. |

If `p4` is missing and `--fcc-only` was not passed, the script explains how to
fix it and exits with status 2 rather than silently skipping the comparison.

## What it runs

After registering a user spec and a client spec rooted at the sandbox
workspace, the script creates two files and submits them with `fcc`, then runs
each of these through both clients and compares the results:

- `info`, `depots`, `clients`, `users`, `groups`, `dirs`, `files`, `fstat`
- `changes`, `opened`, `have`, `where`, `sizes`, `counters`
- `labels`, `branches`, `streams`, `servers`, `repos`
- `protects`, `typemap -o`, `configure show`
- spec prints: `client`, `label`, `branch`, `stream`, `job`, `depot`, `user`,
  `group`
- negative cases: a missing changelist, a missing stream, and a missing file
- `print`, `filelog`, `describe`, `annotate`, `sync`
- an edit, `opened`, a modified-file `diff`, `diff -u`, and `revert`

`revert` is stateful, so the harness gives each client the same starting
condition: it captures `p4 revert`, re-opens the file, then captures
`fcc revert`.

## Authorization parity harness

`scripts/parity-authz.sh` is a companion suite for protection and ownership
behavior. It starts its own fresh server and sandbox (and can run while
`parity.sh` is running), creates a super user and an unprivileged user, and
installs a protection table that covers:

- list versus read (`files`, `fstat`, `dirs` versus `print`/`sizes`)
- open versus write (`edit` versus `lock`/`submit`)
- `=read`, `=open`, `=write`, and `=branch` right denials
- path exclusions, host rules (`127.0.0.1`, `127.0.0.0/8`, and a non-matching
  `10.0.0.0/8`), and group membership versus group ownership
- label, branch, client-spec, changelist, and shelf ownership
- counter and key access
- admin-only `verify`, `dbstat`, `configure`, `protects`, and `monitor`
  argument restrictions

It has the same options and environment as `parity.sh`:

```sh
scripts/parity-authz.sh                 # compare p4 and fcc
scripts/parity-authz.sh --fcc-only      # CI smoke without the official client
scripts/parity-authz.sh --keep          # keep the sandbox and captures
```

Read and denial cases are compared with the same normalization policy and the
same stdout/stderr/exit-status rules as `parity.sh`. Action cases (edit, lock,
submit, integrate, spec deletion, monitor, and so on) assert that p4 and fcc
agree on allow versus deny and, for denials, that a permission denial is
actually reported. Only one additional normalization is applied: the two
harness-created client names per side are rewritten to `<CLIENT>` (and the
duplicate clients to `<DUPCLIENT>`), because mutating actions need independent
client workspaces and therefore cannot share one client name.

The unprivileged user's two workspaces keep stateful actions independent: p4
always runs in `ws-p4` with the `...-p4` client, fcc in `ws-fcc` with the
`...-fcc` client. Errors that merely differ because of that (client names in
messages) are the only text normalized for this reason.

## Safety and isolation

- A fresh server is started on a dynamically chosen free loopback port. Ports
  1666, 1667, 1910, 1950, and 1961 are avoided, and startup is retried if a
  race loses the port.
- The server root, workspace, home, ticket file, and logs live in a unique
  `mktemp` sandbox under `/tmp`.
- A `trap` always stops the server the script started. It never uses
  `pkill`/`killall` and never touches processes it did not start, so it is safe
  to run beside other test daemons.
- The server and both clients run in an empty environment (`env -i`) with
  explicit `P4PORT`, `P4USER`, `P4CLIENT`, `P4TICKETS`, `P4ENVIRO`, and
  `P4CONFIG`, so inherited user or daemon configuration cannot change the
  result.
- Every client invocation has a timeout; a hung command is a failure, not a
  silent wait.

## Normalization rules

Only genuinely environment-dependent text is rewritten. Each capture is
normalized before comparison:

| Pattern | Replacement |
|---|---|
| Word `p4` or `fcc` in messages | `CLIENT` |
| Hostname (short, FQDN, `uname -n`) | `<HOST>` |
| Sandbox, workspace, server root, home, temp, ticket, enviro paths | `<SANDBOX>`, `<WORKSPACE>`, `<SERVERROOT>`, `<HOME>`, `<TMPDIR>`, `<TICKETS>`, `<ENVIRO>` |
| `Peer address`, `Client address`, `Server address` values | `<ADDRESS>` |
| Server/client port in addresses and `P4PORT=` | `<PORT>` |
| `YYYY/MM/DD` and `YYYY-MM-DD` | `<DATE>` |
| Clock times, including fractional seconds and server uptime | `<TIME>` |
| Time-zone suffix on the server date | `<TZ>` |

Nothing else is normalized. In particular, the harness keeps and compares:

- stdout and stderr **separately** (stream placement is behavior)
- exit status
- wording, punctuation, and capitalization
- counts and numeric fields
- spacing and trailing blank lines
- fields such as `sizes` units or `filelog`/`describe` prefixes

## Known-divergence policy

There is no allowlist. A divergence fails the run even if it is understood.

- Fix divergences in the client or server sources; do not relax the harness.
- Add a normalization rule only when the text is genuinely environment
  dependent (like a port or a timestamp), keep it as narrow as possible, and
  document it in the table above.
- Never normalize a whole message, drop a field, merge stdout and stderr, or
  discard an exit status to make a case pass.
- If a known divergence is temporarily acceptable, keep it visible: track it in
  an issue and either leave the parity run red or restrict CI to `--fcc-only`,
  which runs the server and `fcc` without comparing against `p4`. Do not hide
  it inside normalization.

## CI

`.github/workflows/build.yaml` has a `parity` job on `ubuntu-24.04` with an
explicit timeout. It runs `cargo test --workspace`, then
`scripts/parity.sh --fcc-only`, because the packaging images do not include the
official `p4` client. The existing packaging and release jobs are unchanged.

## Daemon smoke test

`scripts/daemons.sh` starts a disposable server and checks that `fcc` can talk
through the proxy and through a no-rule broker, including the greeting
handshake and broker audit line. It needs the release binaries
(`SERVER_BIN`, `PROXY_BIN`, `BROKER_BIN`, `FCC` override the defaults) and runs
without the official client, so CI uses it after the parity smoke tests.

## Topology smoke test

`scripts/topology.sh` chains client -> broker -> proxy -> server: it registers a
workspace through the whole chain, submits a file, cold-syncs it (populating the
proxy cache), verifies the warm sync reports a cache hit, and checks that the
broker audited the commands. It also runs the official `p4` client through the
chain when `P4BIN` exists. `SERVER_BIN`, `PROXY_BIN`, `BROKER_BIN`, and `FCC`
override the release binary defaults.

## Observability examples

[`examples/observability/`](../examples/observability/README.md) has sample
server environment files for the local audit file and UDP/TCP shipping,
metadata/admission/proxy settings, a stdlib collector with rotation, a systemd
unit and a local text/HTML summary. Run
`examples/observability/check-examples.sh` to validate the configs and exercise
both collector transports on loopback. No hosted service or credentials are
required; see [`docs/observability.md`](../docs/observability.md) for the
signal definitions.

## Issue board (`issueboard.py`, `board-bootstrap.py`)

`scripts/issueboard.py` is the agent-facing GitHub issue-board CLI. It uses the
repository's `github.com` git credential (or `GH_TOKEN`/`GITHUB_TOKEN`) and the
REST API, so it works without `gh`. It never prints the token.

```sh
python3 scripts/issueboard.py setup
python3 scripts/issueboard.py list
python3 scripts/issueboard.py show 12
python3 scripts/issueboard.py claim 12 --owner agent --branch issue/12-slug \
  --worktree ../fc-wt-12 --plan "..." --eta 2026-12-05 --assign
python3 scripts/issueboard.py status 12 --body "done: ..."
python3 scripts/issueboard.py blocked 12 --reason "needs #9" --needs "#9"
python3 scripts/issueboard.py ready 12 --pr 34 --evidence docs/...
python3 scripts/issueboard.py close 12
python3 scripts/issueboard.py pr merge 34 --method auto --delete-branch  # round PR
python3 scripts/issueboard.py round --date 2026-11-29 --included 16,18 --defer 19:needs #9
python3 scripts/issueboard.py build run --ref round/2026-11-29 --wait 3600
python3 scripts/issueboard.py build status --run 123456789
python3 scripts/issueboard.py build budget --days 30
python3 scripts/issueboard.py build report --run 123456789
python3 scripts/issueboard.py protect
python3 scripts/issueboard.py fixed 12 --pr 34 --delete-branch issue/12-slug \
  --local-branch issue/12-slug --worktree ../fc-wt-12
```

`pr checks` is for orchestrator troubleshooting only; agents do not run checks
on their own PRs. The orchestrator groups open PRs into a build round, merges
them into a round branch and uses `build run` to dispatch the scheduled
workflow on that branch.

# Software bill of materials

`generate-sbom.sh` renders a CycloneDX 1.5 JSON SBOM from the locked Cargo
graph. Every resolved crate and workspace package appears with its version and
declared licence, together with the dependency edges. Components, references
and keys are sorted and no timestamp is embedded, so reruns over an unchanged
lockfile are byte-identical.

```sh
scripts/generate-sbom.sh
scripts/generate-sbom.sh --output forcecraft-sbom.cdx.json
scripts/generate-sbom.sh --check
```

The script reads the local Cargo cache with `cargo metadata --locked --offline`
and needs cargo and python3 (or python). On a cold checkout run
`cargo fetch --locked` first. The packaging jobs write
`forcecraft-sbom.cdx.json`, add it to the Linux tarball and Windows archive,
and publish it beside the Linux tarball. See
[`docs/third-party.md`](../docs/third-party.md) and
[`docs/release-clean-room.md`](../docs/release-clean-room.md).

# Release tarball inspection

`check-release-tarball.sh` reads a packaged archive and verifies the entries the
release checklist promises: the five binaries, the installer and installation
instructions, the SBOM, and the notice set (`NOTICE`, `LICENSE`, `ASSETS.md`,
`THIRD-PARTY.md` and `THIRD-PARTY-NOTICES.md`). It also checks that the notice
files contain their expected markers and rejects cache, VCS, backup and
`target/` paths. It never unpacks into the tree and needs only `tar`.

```sh
scripts/check-release-tarball.sh
scripts/check-release-tarball.sh forcecraft-linux-x86_64.tar.gz
```

The packaging job runs it before uploading the archive. The expected layout and
the surrounding release gate are in
[`docs/release-clean-room.md`](../docs/release-clean-room.md).

# Windows release archive packaging and inspection

`package-release-windows.ps1` stages the flat 17-entry Windows archive layout
(the five Windows x86_64 PE executables `forcecraft.exe`,
`forcecraft-proxy.exe`, `forcecraft-broker.exe`, `fcc.exe` and
`forcecraft-gui.exe`, matching the Linux release binary set, plus the three
Windows installer scripts, installation guide, service checklist, SBOM and
notice set) under
`target/windows-release` and writes deterministic
`forcecraft-windows-x86_64.zip` plus a standard `sha256sum` checksum file. It
validates the x86_64 PE headers of all five binaries and refuses a non-PE
input. It does not build Rust or generate the SBOM/licence texts; run
`cargo build --release -p forcecraft -p forcecraft-client -p forcecraft-gui`,
`generate-sbom.sh` and `generate-third-party-notices.py` first.

```powershell
pwsh -NoLogo -NoProfile -File scripts/package-release-windows.ps1
pwsh -NoLogo -NoProfile -File scripts/check-release-windows-zip.ps1 `
    -Archive .\forcecraft-windows-x86_64.zip
pwsh -NoLogo -NoProfile -File scripts/tests/test-release-windows-zip.ps1
```

`check-release-windows-zip.ps1` verifies the flat 17-entry layout, required
entries and content markers, the PowerShell parser result and service/user
installer options (including CLI, Start Menu, icon and user Path markers), the
cmd wrapper, SBOM structure, PE x86_64 headers for all five
binaries, checksum format/digest and the absence of forbidden entries (nested
paths, build output, caches, editor files, images, icons, registry fragments,
keys and environment files). The throwaway-archive test covers good, missing
and non-PE cases for every executable, forbidden, unexpected, bad checksum,
broken-installer and deterministic-packaging cases. The
workflow `.github/workflows/windows.yaml` runs the packaging, gate, scan, live
service smoke and live user-installer smoke from the unpacked archive;
`.github/workflows/build.yaml`
publishes the archive and checksum in the `windows-package` job without
Actions artifacts. The Windows checksum is checksum-only; optional signing
covers the Linux and source checksum files.

# Notice generation

`generate-third-party-notices.py` writes the deterministic combined licence
texts for a release. It reads the locked graph, prefers the licence files inside
each crate package, and falls back to the canonical SPDX texts in
`third-party/licence-texts/` when a package ships none. Generation fails when a
declared licence has neither a shipped text nor a documented fallback. See
[`docs/third-party.md`](../docs/third-party.md) and
[`docs/decisions/0006-licence-text-fallback.md`](../docs/decisions/0006-licence-text-fallback.md).

```sh
python3 scripts/generate-third-party-notices.py --output THIRD-PARTY-LICENSES.txt
python3 scripts/generate-third-party-notices.py --check \
    --output THIRD-PARTY-LICENSES.txt
scripts/tests/test-generate-third-party-notices.py
```

# Licence audit

`audit-third-party.sh` reads the locked dependency graph with `cargo metadata`
and prints the direct dependencies of each workspace member, followed by
transitive crates whose licence needs review. It exits nonzero on a licence that
cannot be satisfied by an AGPL-3.0-only distribution. See
[`docs/third-party.md`](../docs/third-party.md).

```sh
scripts/audit-third-party.sh
CARGO_NET_OFFLINE=true scripts/audit-third-party.sh
```

`scripts/board-bootstrap.py` creates or repairs the coordination issue, the
metadata scale epic and its M0–M8 workstreams, the current listing hotfix and
the external epics. It is idempotent by title. See
`docs/plans/parallel-work-methodology.md` for the claim/status protocol and
`AGENTS.md` for the contributor entry point.
