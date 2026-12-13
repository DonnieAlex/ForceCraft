# Backup and checkpoint retention policy

Status: active. This policy covers a ForceCraft server state root, its
checkpoints, restore/upgrade rollback copies and backup bundles. It defines what
to keep, for how long, what must be proven before anything is removed, and how
retention interacts with blob garbage collection.

The operational procedures live in
[`restore-runbook.md`](restore-runbook.md) and
[`upgrade-rollback.md`](upgrade-rollback.md). The bundle formats and checks are
described in [`scripts/README.md`](../scripts/README.md). The acceptance drill
that proves the bundle path is in
[`plans/metadata-m8-acceptance.md`](plans/metadata-m8-acceptance.md).

## 1. Four different things, never one copy

Retention only makes sense when the copies are kept separate. Do not treat one
directory, one bundle or one host as both the live service and the recovery
path.

| Copy | Location | Purpose | Treated as a backup? |
|---|---|---|---|
| Live root | `/var/lib/forcecraft` by default | Running state: `metadata.db`, `blobs/`, manifests and checkpoints | No |
| Rollback copy | `.before-restore` / `.before-upgrade` on the same host | Fast local undo for one restore or upgrade | No; convenience only |
| On-host bundle | `/var/backups/forcecraft` by default | Portable, self-contained snapshot built by `backup-server.sh` | Yes |
| Off-host bundle | Separate host, storage account or removable media | Disaster recovery when the server host or its disk is lost | Yes; required |

Keep at least three copies in total, on at least two kinds of storage, with at
least one copy outside the server host. A bundle or rollback copy on the same
disk as the live root does not survive disk loss, theft or filesystem damage.

The live root is authoritative for serving. A checkpoint inside it is a
snapshot aid, not an off-host backup: deleting the root deletes the checkpoint
with it.

## 2. Default retention schedule

Unless a site records a different decision, use this schedule. Count distinct
bundles, not slots: one bundle may satisfy the daily and the weekly tier on the
day it is taken.

| Copy | Keep | Minimum |
|---|---|---|
| Live-root checkpoints (`checkpoint.N.db` plus `checkpoint.N.blobs`) | Newest 3, and no older than 7 days | The checkpoint that produced the newest verified bundle |
| Rollback copy (`.before-restore`, `.before-upgrade`) | 1 per operation, at least 14 days | Until the change and a post-change verification succeed |
| On-host bundles | 7 daily, 4 weekly, 6 monthly | 3 verified bundles |
| Off-host bundles | Same 7/4/6 promotion scheme | Newest verified bundle plus, once 90 days of history exist, one bundle at least 90 days old |

Promotion is simple: keep one bundle per day for the daily tier; promote the
last bundle of the week into the weekly tier; promote the first bundle of the
month into the monthly tier. The older tiers exist so a problem discovered
weeks later still has a matching recovery point.

A small host may shorten the daily or monthly tiers to fit its disk budget, but
the minimums in the last column still apply. A site with a longer regulatory or
contractual window may extend the monthly tier without changing anything else.

### 2.1 How a candidate becomes eligible

A copy is eligible for pruning only when all of these are true:

1. it is older than the tier it belongs to;
2. a newer bundle exists in the same or a newer tier and also passes
   verification;
3. the candidate passes the proof in section 3 at pruning time;
4. the minimums in section 2 would still be met afterwards.

If a copy is the only verified bundle, the only off-host copy, or the only copy
that predates a suspicious change, it is not eligible regardless of age.

## 3. What proves a bundle before deletion

Age alone never justifies deletion. Re-run the checks now; do not rely on a
previous report or on the `bundle.info` written at creation time.

A bundle may be deleted only after all of the following:

1. `scripts/verify-backup.sh BUNDLE` exits 0 at deletion time. A nonzero exit,
   a warning that matters to the operator, or a tool error means keep it.
2. `bundle.info` is present, records `verified=1`, and its `snapshot`, `created`
   and `source` fields match the bundle being considered.
3. A newer bundle exists and also exits 0 from `verify-backup.sh`.
4. A readable off-host duplicate exists. If the candidate is itself the
   off-host copy, a verified on-host copy must remain. If the duplicate is
   remote, run the verifier there or copy it back and verify the copy.
5. The most recent `scripts/restore-drill.sh` run passed within the last 90
   days, or the operator has a recorded successful restore of a bundle from the
   same backup path. Verification proves the bytes are intact; the drill proves
   the bundle can actually be served. The opt-in gate wrapper
   `scripts/restore-drill-gate.sh` records the same pass or skip; a skip does
   not satisfy this check.
6. The live service is healthy: `fcc admin verifyblobs` reports zero missing
   and zero corrupt blobs, and the last restore or upgrade verification passed.
7. The deletion is recorded with the bundle path, creation time, verification
   result and operator name.

A bundle that fails any check is moved aside for investigation, not deleted.
Keep the failing bundle and its verification output until the cause is known;
it may be the only evidence of storage or media corruption.

## 4. Checkpoints, manifests and blob GC

The server does not automatically delete checkpoints. Each
`fcc admin checkpoint` writes `checkpoint.N.db` (a consistent SQLite snapshot),
`checkpoint.N.blobs` (the named manifest) and refreshes `blobs.manifest`. The
number only grows; retention is an operator decision.

### 4.1 Chunked bodies and manifests

Bodies of 1 MiB or more are written as content-defined chunks plus a small
manifest, so an edit stores only the chunks it changed. Chunks are ordinary
content-addressed files under `<root>/blobs/aa/bb/<sha256>` and are shared by
every body that contains the same bytes. A manifest is stored in the same tree
under an id of the form `c1.<sha256-of-the-manifest-file>`. The `c1.` marker
cannot collide with a plain 64-character body id, and the manifest names the
ordered chunk ids and the whole-body byte length, MD5 and SHA-256. A whole-body
blob written by an older server has no marker and continues to read normally;
nothing rewrites existing history.

`blobs.manifest` lists every object a restore needs: whole legacy bodies, each
chunk, and each manifest. A chunk is listed under its own digest and a manifest
under its `c1.` id. `verify-backup.sh` checks that every chunk named by a
manifest is present with the recorded length, that the chunk lengths add up to
the manifest's body size, and that the manifest's body size and MD5 agree with
the database row. Restoring the bundle into a root and serving it reproduces the
original bytes.

`fcc admin gcblobs` removes files under `<root>/blobs` that no live reference
reaches. It considers, together:

- the current `metadata.db` (files, revisions, shelved bodies and undo blobs);
- `state.json.prev` and any `journal` or `checkpoint.*` snapshot still in the
  live root;
- every chunk named by a manifest that any of those references reach;
- a one-hour grace period measured from each blob file's modification time.

The same check also runs automatically once an hour in the server process. It
uses the same one-hour grace and the same protected set, so a body whose
metadata save has not landed is never touched, and a live manifest never loses a
chunk it still names. `FORCECRAFT_BLOB_GC_SECS` changes the interval; `0`
disables the automatic sweep and leaves only the manual command. A failed submit
can publish chunks or a manifest before the failure is known; if no live
reference names them, the sweep removes them after the grace.

The default chunk store is on for new writes. `FORCECRAFT_CHUNK_STORE=0` keeps
whole-body blobs for new writes without affecting existing bodies; see
[`observability.md`](observability.md).


The grace period protects a just-written upload whose metadata save has not
landed yet. A blob that is already older than an hour becomes eligible on the
next run after its last reference disappears. `gcblobs` has no retention option
of its own and no dry-run mode.

Consequences for pruning:

- Checkpoints protect their blobs. Deleting a checkpoint removes that
  protection, so its exclusive blobs can be collected later.
- Bundles are self-contained. `gcblobs` never scans a bundle; the bundle's
  `blobs/` tree is a private copy, not a live reference. Deleting a live
  checkpoint therefore does not damage an already verified bundle, and
  restoring an old bundle brings its own blobs back.
- Never delete blob files by hand, never delete `metadata.db`, and never run
  `gcblobs` against a bundle. Let the server collect live blobs.
- Do not assume a blob is unused because no file lists it. Shelves and undo
  blobs are lazy references inside metadata; the server includes them when it
  builds the protected set.

The safe order is always: verify the bundle, store it off-host, only then
remove the live checkpoint and run `gcblobs`.

## 5. Safe pruning sequence

`scripts/prune-checkpoints.sh` is the assisted path. It is dry-run by default,
requires an explicit `--apply`, and re-runs `scripts/verify-backup.sh` on a
bundle and on a newer verified replacement at removal time. It retains at least
three verified bundles, keeps the newest three checkpoints by default, and
never removes the checkpoint recorded by the newest verified bundle. A copy
that fails verification is kept for investigation.

```sh
# Dry run: list what would be removed and why.
scripts/prune-checkpoints.sh --dir /var/lib/forcecraft \
  --store /var/backups/forcecraft

# Only after the section 3 proof is complete and the off-host copy is verified:
scripts/prune-checkpoints.sh --dir /var/lib/forcecraft \
  --store /var/backups/forcecraft --apply
```

Point `--dir` at the live root to prune checkpoints, or at the bundle store to
prune bundles. `--store` names the verified bundle store used to prove that a
checkpoint is not the only recovery point; bundles found only there are never
deleted. `--keep N` raises the newest-N target, but the three-verified-bundle
floor still applies.

The helper enforces the minimums in section 2; it does not choose the
daily/weekly/monthly promotion set. Review the dry run and use `--keep` (or keep
older tier copies elsewhere) so the tiers the site needs are protected before
applying. It also cannot prove that an off-host duplicate exists, that a restore
drill passed in the last 90 days, or that `fcc admin verifyblobs` is healthy.
Complete those checks from section 3 by hand before `--apply`, and keep the
verified off-host copy. The manual sequence below remains the reference and the
fallback when the helper refuses a copy. Run it during a quiet period, with the
service healthy and a current bundle already verified off-host.

### 5.1 Prepare and verify the current recovery point

```sh
ROOT=/var/lib/forcecraft
STORE=/var/backups/forcecraft
TODAY=$STORE/$(date +%F)

fcc -u admin -p ssl:p4.example.com:1666 admin checkpoint
# Replace checkpoint.N with the newest checkpoint name just created.
scripts/backup-server.sh --root "$ROOT" --dest "$TODAY" \
  --checkpoint checkpoint.N
scripts/verify-backup.sh "$TODAY"
```

Do not continue if the backup or the verification fails. Fix the backup path
first. Copy `$TODAY` to the off-host location and verify it there before any
pruning.

### 5.2 Inventory without deleting

```sh
# On-host bundle directories, oldest first.
find "$STORE" -mindepth 1 -maxdepth 1 -type d \
  -name '20??-??-??' -printf '%f\n' | sort

# Live checkpoints, numeric order.
find "$ROOT" -mindepth 1 -maxdepth 1 -type f \
  \( -name 'checkpoint.*.db' -o -name 'checkpoint.*.blobs' \) -printf '%f\n' \
  | sort -V
```

These commands only print names. Select candidates from the output and verify
each one explicitly; do not feed `find` output straight into a delete command.

### 5.3 Verify a candidate and its replacement

```sh
CANDIDATE=$STORE/2026-01-01
REPLACEMENT=$STORE/2026-02-01

scripts/verify-backup.sh "$CANDIDATE"
scripts/verify-backup.sh "$REPLACEMENT"
```

Keep the candidate when either command fails or when the off-host duplicate is
missing. Confirm that removing it still leaves the minimum counts and the
newest verified bundle.

### 5.4 Quarantine before removal

Move the candidate out of the live bundle set first. This makes an accidental
selection reversible while the replacement is exercised:

```sh
mkdir -p "$STORE/.quarantine"
chmod 700 "$STORE/.quarantine"
mv -- "$CANDIDATE" "$STORE/.quarantine/"
```

Wait at least 7 days, re-verify the replacement and confirm the service is
still healthy. Only then remove the quarantined copy:

```sh
scripts/verify-backup.sh "$REPLACEMENT"
rm -rf -- "$STORE/.quarantine/2026-01-01"
```

Use an explicit path. Never use a wildcard, glob or `find -delete` for this
step.

### 5.5 Prune live checkpoints, then collect blobs

Only after the newest bundle is verified and stored off-host:

```sh
# Example: remove one old checkpoint pair after the newer bundle exists.
rm -f -- "$ROOT/checkpoint.7.db" "$ROOT/checkpoint.7.blobs"

# Collect blobs that are now unreachable and older than the one-hour grace.
fcc -u admin -p ssl:p4.example.com:1666 admin gcblobs

# The protection set is healthy again.
fcc -u admin -p ssl:p4.example.com:1666 admin verifyblobs
```

Run `gcblobs` again after the one-hour grace window if a just-written blob was
kept. Never remove the checkpoint that produced the newest verified bundle, and
never remove the last checkpoint on a root whose bundle path has not been
proven. The server's own `verifyblobs` checks the live root through the default
manifest, which is generated on demand; it is not a replacement for
`verify-backup.sh` on a bundle.

## 6. Rollback copies and upgrade windows

A `.before-restore` or `.before-upgrade` copy is a local convenience. Keep it
until the new binary or restored data has passed the checks in
[`restore-runbook.md`](restore-runbook.md) section 5 or
[`upgrade-rollback.md`](upgrade-rollback.md) section 5, and for at least 14
days afterwards. Keep the matching verified bundle for longer; the copy proves
the exact previous root, the bundle is the portable artifact.

Do not delete a rollback copy merely because the service started. A failure
that appears after the first client command or after the first submit can still
require it. Delete rollback copies in the same explicit, quarantined way as
bundles.

## 7. Disk pressure and failures

When space runs low, do not start by deleting backups. Use this order:

1. Remove expired quarantine entries and old logs after their own checks.
2. Prune the oldest eligible daily bundle, then weekly, then monthly, while
   the minimums in section 2 still hold. A dry-run of
   `scripts/prune-checkpoints.sh --dir "$STORE"` shows the conservative subset.
3. Prune live checkpoints beyond the newest three, after the off-host bundle is
   verified, then run `gcblobs`. A dry-run of
   `scripts/prune-checkpoints.sh --dir "$ROOT" --store "$STORE"` shows the
   checkpoints it would remove.
4. If the minimum cannot be met, stop and add storage or move the off-host
   copy. Removing the only recovery point is never the answer.

If `verify-backup.sh` fails on a candidate, keep the candidate and the failure
report; restore from the newest bundle that still verifies. If
`fcc admin verifyblobs` reports missing or corrupt entries on the live root,
treat the live root as damaged, keep every checkpoint and bundle, and restore
from a verified bundle instead of collecting blobs.

## 8. Related documents

- [`restore-runbook.md`](restore-runbook.md) — restoring a verified bundle.
- [`upgrade-rollback.md`](upgrade-rollback.md) — pre-upgrade bundle and
  rollback copy.
- [`scripts/README.md`](../scripts/README.md) — bundle contents and verifier
  behavior.
- [`plans/metadata-m8-acceptance.md`](plans/metadata-m8-acceptance.md) —
  `restore-drill.sh`, the acceptance evidence used by section 3.
