# M8 large-metadata acceptance harness

Issue: #12. Status: `[PENDING]`; the harness is implemented and smoke-tested,
and the 1M and 10M manual acceptance runs are recorded in sections 4a and 4b.
Parent plan:
[`metadata-scale-plan.md`](metadata-scale-plan.md).

## 1. Purpose

M8 checks that the metadata work is usable at production row counts, not only
in unit tests. The harness in [`../../scripts/acceptance-1m.sh`](../../scripts/acceptance-1m.sh)
builds a disposable server root, seeds one real file through the clean-room
client, replaces the metadata store with synthetic rows cloned from that real
revision, and then exercises the read and recovery paths the scale plan calls
out.

It measures, it does not certify. A run exits non-zero when a command fails or
a row count is wrong; memory and latency numbers are printed for a human to
compare against the plan targets. The harness never builds, never runs the
parity suites or the GUI, never calls CI, and never contacts the network.

## 2. How to run

Build the release binaries first; the harness refuses to build:

```sh
cargo build --release -p forcecraft --bins
cargo build --release -p forcecraft-client
```

Smoke test (seconds, a few MiB):

```sh
scripts/acceptance-1m.sh --files 1000 --timeout 120
```

Full 1M acceptance run:

```sh
scripts/acceptance-1m.sh --files 1000000 --timeout 600 --keep
```

Opt-in 10M run:

```sh
scripts/acceptance-1m.sh --files 10000000 --timeout 1800 --keep
```

`SERVER_BIN` and `FCC` override the binaries. They default to
`<repo>/target/release/forcecraft` and `<repo>/target/release/fcc`; a missing or
non-executable binary is a clear error before any work starts.

| Option | Default | Meaning |
|---|---|---|
| `--files N` | `1000000` | synthetic file/revision rows to add on top of the real seed file |
| `--port PORT` | free loopback port | port for the main server |
| `--timeout SECS` | `600` | hard limit for one external command |
| `--root DIR` | mktemp sandbox | explicit server root; it must be absent or empty |
| `--keep` | off | keep the sandbox, logs and summary after the run |
| `--help` | | print usage and exit |

Without `--root`, every artifact is written under a fresh `mktemp` directory
(preferring `/tmp/opencode`). With `--root`, a non-empty directory is rejected
rather than reused. No system service is touched and nothing listens beyond the
loopback ports the harness picks.

## 3. What is measured

The run performs these steps in order and records each result:

1. **Seed through the client.** Start the server with
   `FORCECRAFT_SUPERUSER=admin`, register a client spec, add one text file and
   submit it. This produces a real `FileRecord` body and a real `Revision` body
   in `metadata.db`. Stop the server.
2. **Synthetic metadata.** Read the real template rows and insert `N` cloned
   files and revisions with Python's `sqlite3`. Every clone keeps the real
   content id, size and digest, so the seed blob stays valid; only the depot
   path changes (`//depot/dirN/fileN.bin`). The seed file remains, so the store
   holds `N + 1` file rows and `N + 1` revision rows.
3. **Seeded startup.** Restart and record the time until the first successful
   client command, plus `VmRSS` and `VmHWM` from `/proc/<pid>/status`.
4. **Full listing.** Time one `files //depot/...`, count the returned lines and
   record the server `VmHWM` after the listing.
5. **Bounded listing.** Time `files -m 1000` and check that it stops at 1,000
   rows.
6. **Targeted reads.** Run `fstat` on 20 evenly spread synthetic paths and
   report the success count, total and average time.
7. **Restart.** Stop and start the same root again; record startup time, RSS
   and HWM.
8. **Backup and restore.** Stop the server, copy the whole root (database,
   blobs and all), start a second server from the copy on a free port and check
   that `files -m 1 //depot/...` returns exactly one row. This root copy is not
   a `backup-server.sh` bundle. Bundle semantics are covered separately by the
   restore drill in section 8: it runs `scripts/backup-server.sh`, checks the
   bundle with `scripts/verify-backup.sh`, restores it to a fresh root and
   serves the seed file from there.
9. **Summary.** Print a TSV block and an equivalent JSON object, append the
   same text to `acceptance-summary.log` under the sandbox, and remove the
   sandbox unless `--keep` was given.

Each external command runs under `timeout`, so a stuck server or client fails
the run instead of hanging it. Every failure increments a counter and the
process exits non-zero after the summary is written.

## 4. Expected baseline at 1M

The plan's 2026-11-29 baseline is the reference point for a 1M run:

| Measurement | Baseline |
|---|---:|
| 1M realistic rows, startup RSS | 1,313 MiB |
| Single full listing | 2.85-3.01 s |
| Single full listing, peak `VmHWM` | 1,536 MiB |
| Targeted `fstat` storm | 179/s at 300 sessions |

The G1 target is under 300 MiB at 1M and under 1 GiB at 10M. The harness records
the current values; it does not enforce those targets because M8 is the
acceptance measurement and the operator compares the result with the milestone
that is actually being tested.

A 1,000-row smoke run is expected to be small: single-digit MiB RSS, a few
milliseconds for a listing, and tens of milliseconds for 20 `fstat` calls. The
checked-in smoke evidence is
[`../gui-parity/evidence/EV-010/128-m8-acceptance.txt`](../gui-parity/evidence/EV-010/128-m8-acceptance.txt).

## 4a. Measured M7 store+lazy run (2026-12-03)

The merged M7 work was measured on 1,000,000 synthetic rows with the store and
lazy-history flags enabled:

```sh
FORCECRAFT_METADATA_STORE=1 FORCECRAFT_METADATA_LAZY_REVISIONS=1 \
  scripts/acceptance-1m.sh --files 1000000 --timeout 900 --keep
```

| Measurement | Result |
|---|---:|
| Startup RSS / HWM | 7.4 MiB / 7.5 MiB |
| Full listing | 1,000,001 rows, 4,108 ms, HWM 8.9 MiB |
| Restart | 384 ms, 7.5 MiB RSS |
| Targeted fstat | 20/20, 2 ms average |
| Backup/restore | passed |

This is a synthetic-row run, not a production dataset; the 10M run is in
section 4b. The checked-in summary is
[`../gui-parity/evidence/EV-010/124-m7-1m.txt`](../gui-parity/evidence/EV-010/124-m7-1m.txt).
The M7 details are in
[`../gui-parity/evidence/EV-010/123-m7-cache.txt`](../gui-parity/evidence/EV-010/123-m7-cache.txt).

## 4b. Measured 10M store+lazy run (2026-12-04)

The opt-in 10M run was executed on the same harness with both metadata flags
enabled:

```sh
FORCECRAFT_METADATA_STORE=1 FORCECRAFT_METADATA_LAZY_REVISIONS=1 \
  scripts/acceptance-1m.sh --files 10000000 --timeout 1800 --keep
```

| Measurement | Result |
|---|---:|
| Synthetic metadata | 10,000,001 files, 10,000,001 revisions in 118,080 ms |
| Startup RSS / HWM | 7.7 MiB / 7.7 MiB (3,919 ms) |
| Full listing | 10,000,001 rows, 38,054 ms, HWM 9.1 MiB |
| Bounded listing | `files -m 1000`, 1,000 rows, 12 ms |
| Targeted fstat | 20/20, 40 ms total, 2.0 ms average |
| Restart | 3,890 ms, 7.7 MiB RSS / HWM |
| Backup/restore | passed; root copy 1,679 ms; `files -m 1` returned 1 row |
| Failures | 0 |

The store held a 9.0 GiB `metadata.db` (2,362,895 pages of 4,096 bytes); the
kept sandbox, including the backup root copy, was about 18.5 GiB. Startup RSS
stayed essentially level from the 1M run (7.4 MiB) to 10M (7.7 MiB), well under
the plan's 1 GiB target at 10M. The server logged
`metadata loaded rows=0 revisions=0 deferred=true`, confirming that the rows
were not materialised into the whole-map representation.

The checked-in summary is
[`../gui-parity/evidence/EV-010/134-m8-10m.txt`](../gui-parity/evidence/EV-010/134-m8-10m.txt).
It is a synthetic-row run: all clones share one real blob and revision body, so
it measures row count, listing, startup and targeted reads, not multi-revision
histories or content variety. The mixed 300-session profile is recorded in
[`../gui-parity/evidence/EV-010/133-mixed-300-load.txt`](../gui-parity/evidence/EV-010/133-mixed-300-load.txt).

## 5. Why 10M is opt-in

The default stays at 1M because 10M multiplies the cost of every phase:

- the synthetic database and its WAL grow to several GiB before checkpointing;
- the server loads 10M rows on every start, restart and restore start, which
  needs a large host and takes much longer than the 1M load;
- the full listing writes millions of lines and can stress client and disk even
  though the harness redirects it;
- the run is a manual acceptance exercise, not a per-commit check.

The harness accepts `--files 10000000`, but an operator should choose a timeout
and host that fit the machine rather than treating it as a routine command.

## 6. Limitations

- **Synthetic metadata.** Clones share one real blob and one revision body.
  They exercise row count, listing and targeted reads, not multi-revision
  histories, lazy bodies, large files or real content variety.
- **No long soak.** The run is a short functional sequence. It does not hold
  hundreds of sessions, repeat submits for hours, or measure memory drift.
- **No concurrency or load profile.** The separate load harness owns the
  hundred-session and group-commit profiles; M8 does not replace it.
- **No TLS.** Everything is plain loopback TCP.
- **No quota, resolve, replication or parity checks.** Those stay with their
  own issues.
- **Wall-clock timings.** Startup is measured until the first successful client
  command, which includes executable start, metadata load and listener startup.
  Numbers are useful for comparison on the same host, not as a portable
  benchmark.
- **Restore is a root copy in this harness.** The M8 backup phase copies the
  whole root. The separate `scripts/restore-drill.sh` drill owns the
  `scripts/backup-server.sh` bundle path, including damaged-bundle checks; see
  section 8.
- **Memory includes SQLite and the runtime.** `VmRSS`/`VmHWM` are whole-process
  figures, not a breakdown of the metadata maps or the listing buffer.

## 7. Safety rules

- Refuse a missing server or client binary instead of building one.
- Refuse a non-empty explicit root; otherwise create a fresh `mktemp` sandbox.
- Run only on loopback ports chosen by the harness or supplied with `--port`.
- No system services, no package installation and no outbound network.
- Stop every server process on exit, including on failure, and remove the
  sandbox unless `--keep` is set.
- The harness never invokes the parity scripts, the GUI or GitHub Actions.

## 8. Restore drill from a verified backup

Issue #78 adds [`../../scripts/restore-drill.sh`](../../scripts/restore-drill.sh),
which proves that a bundle produced by the repository backup path can actually
be restored and served. It is separate from the M8 root-copy restore above: the
drill exercises `scripts/backup-server.sh` and `scripts/verify-backup.sh`, then
starts a server from the restored bundle.

The drill never builds. Point it at existing release binaries when they are not
in the checkout's `target/release`:

```sh
SERVER_BIN=target/release/forcecraft FCC=target/release/fcc \
  scripts/restore-drill.sh --timeout 120
```

| Option | Default | Meaning |
|---|---|---|
| `--timeout SECS` | `120` | hard limit for one external command |
| `--port PORT` | free loopback port | port for the seed server; the restored server picks a fresh free port |
| `--keep` | off | keep the sandbox, bundles, logs and restored root |
| `--help` | | print usage and exit |

The run performs these steps and fails on the first unmet check:

1. **Seed.** Start a disposable server root, register a client, submit one text
   file and confirm it is listed. Everything is loopback and temporary.
2. **Checkpoint and bundle.** Run `fcc admin checkpoint`, then
   `scripts/backup-server.sh --root ROOT --dest BUNDLE --checkpoint
   checkpoint.N`. The bundle contains `metadata.db`, `blobs.manifest`,
   `bundle.info` and the referenced CAS blob.
3. **Verify.** Run `scripts/verify-backup.sh BUNDLE` and require exit 0.
4. **Restore and serve.** Copy the bundle into a fresh root, start a second
   server there, and require exactly one row from `files -m 1 //depot/...`,
   a `fstat` that reports the seed path and `headRev 1`, and a `print -q` whose
   bytes match the submitted file. `admin verifyblobs` must report zero missing
   and zero corrupt.
5. **Reject damage.** Copy the good bundle and remove a blob, truncate a blob,
   remove `blobs.manifest`, and replace `metadata.db` with garbage. Each
   verification must exit non-zero with a `FAILED` report. The garbage database
   is also restored to a fresh root and the server must refuse to start.

Each external command runs under `timeout`, so a stuck server or client fails
the drill. The sandbox is removed unless `--keep` is given; no system service,
package installation or outbound network is involved. The checked-in smoke
record is
[`../gui-parity/evidence/EV-010/127-restore-drill.txt`](../gui-parity/evidence/EV-010/127-restore-drill.txt).

A passing drill is also the restore evidence required before production bundles
may be pruned; see section 9.

### 8a. Opt-in round gate

The drill is available as a round-gate step through
[`../../scripts/restore-drill-gate.sh`](../../scripts/restore-drill-gate.sh):

```sh
SERVER_BIN=... FCC=... scripts/restore-drill-gate.sh --timeout 240
scripts/restore-drill-gate.sh --dry-run
```

The helper wraps the drill with a total wall-clock bound and forwards a bounded
per-command timeout. It never builds. Missing release binaries, required
commands or a writable sandbox produce a `SKIP` line naming every reason and
exit 0; `--require` makes a skip fatal and `--keep` forwards the drill sandbox.
The step is opt-in by design: it is not part of every PR, the M8 harness or the
twice-weekly scheduled build. Record a pass or skip on the round issue; a skip
is not restore evidence.

## 9. Retention of acceptance and production backups

M8 sandboxes, bundles and restored roots are disposable. Delete them with the
sandbox unless `--keep` was passed, and never point retention at a live root.

Production bundle retention is separate: keep 7 daily, 4 weekly and 6 monthly
bundles, with at least three verified bundles and one copy off-host. A bundle
may be deleted only after `scripts/verify-backup.sh` passes at deletion time, a
newer verified bundle exists, and the most recent restore drill from this
section passed within 90 days. The live root, the rollback copy and the
off-host backup are different copies; never prune the only verified one.

The schedule, the full deletion checklist and the checkpoint/blob-GC order are
in [`../backup-retention.md`](../backup-retention.md). In particular, remove a
live `checkpoint.N.db` only after the bundle it produced is verified and stored
off-host, then let `fcc admin gcblobs` collect the newly unreachable blobs.
