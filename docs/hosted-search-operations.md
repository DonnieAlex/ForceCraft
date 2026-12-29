# Hosted search and review operations

Status: active for opt-in local state management; hosted controls remain off by
default until M7 passes.

ForceCraft keeps search and review on the local server unless an operator
explicitly opts in. Setting `FORCECRAFT_SEARCH_INDEX=1` enables the hosted
search index state path, and setting `FORCECRAFT_REVIEW_SERVICE=1` enables the
hosted review store path. Any other value, an empty value or an unset variable
leaves that feature off. There is no default host, no automatic background
indexer and no upload path; hosted actions are user-initiated only.

## State locations

All hosted state lives inside the configured server root:

| Path | Purpose |
|---|---|
| `search-index/index.json` | Hosted search index snapshot (`INDEX_DIR` + `index.json`) |
| `reviews.json` | Hosted review records (`REVIEWS_FILE`) |
| `hosted-backups/<id>/` | Numbered local backup directory (`BACKUP_DIR`) |
| `hosted-backups/<id>/manifest.json` | File names, byte sizes and SHA-256 digests |
| `hosted-state-version` | Optional state version manifest, integer `1` expected |

`enabled_from_env()` reports the explicit opt-in flags, and `status(root)`
reports those flags together with the byte and file counts found on disk, the
number and total size of valid backups, the count of backups currently beyond
default retention limits, and the first bounded scan or manifest error. Reading
status never changes any file.

## Backup, verification and retention

`create_backup(root)` copies only the hosted state files that currently exist
into `hosted-backups/<id>/`, where `<id>` is the highest existing numeric
directory plus one. Both missing state files are skipped without error, and a
backup of an empty state is still valid. Every written file has mode `0600` on
Unix. `manifest.json` records the manifest version, the backup id, the total
byte size of the directory and one entry per copied file with its relative
name, byte size and SHA-256 digest.

`verify_backup(root, id)` recomputes sizes and digests for the files listed in
the manifest and checks that no unexpected entries appear. It returns `true`
for an intact backup, `false` when the backup or manifest is absent or the
bytes disagree with the record, and an error when the manifest is malformed or
cannot be read safely. Verification never modifies the backup.

`prune(root, max_backups, max_backup_bytes)` removes the oldest backup
directories beyond the count limit or the total byte limit and returns how many
were removed. The newest backup is always kept, `max_backups = 0` is rejected
with an explicit error, and live `search-index` and `reviews.json` are never
deleted. `DEFAULT_MAX_BACKUPS` is `3` and `DEFAULT_MAX_BACKUP_BYTES` is
`64 * 1024 * 1024` bytes; a single backup is also refused above that byte
limit. These bounds apply to each backup directory and to the total bytes
considered by pruning. Directory scans are capped by entry and depth limits so
a damaged tree cannot turn an operation into an unbounded walk.

The routine complements, and does not replace, the server-wide backup policy
in [`backup-retention.md`](backup-retention.md): keep verified copies outside
this server root before relying on them for recovery.

## Upgrade check

`check_upgrade(root)` reads `hosted-state-version` if present. A fresh root
with no file, a plain integer `1`, or a JSON object with `"version": 1`
returns `"version 1 ok"`. A higher, lower, unknown or malformed value is
refused with an error that names the file, states that no migration or deletion
was performed and points to the local fallback. No destructive migration is
attempted; see [`upgrade-rollback.md`](upgrade-rollback.md) for server upgrade
planning.

## Failure mode

When the hosted index or review store is unavailable, corrupt or above a bound,
hosted controls stay disabled and show `failure_mode_message(feature, reason)`:
it names the unavailable feature, the exact reason, the fact that no remote
action was performed, and the local alternatives that remain available.
`Find File` (over `user-files`), `fcc grep` and the History filter keep working
without the hosted state. Corrupt state is reported rather than silently reset,
and no partial or failed hosted action is presented as a local success. The
local-only boundary and its conditions are recorded in
[`decisions/0003-search-review-boundary.md`](decisions/0003-search-review-boundary.md).

## Security and privacy

These operations contact no external endpoint and invent no hosted address.
Only the configured server stores and reads the files described above, and
backups remain inside its root with private file permissions on Unix. No
credentials, beacons or remote review requests are added by this module.

M7 (compatibility and security review) must pass before any hosted control is
enabled by default. Until then the local search surfaces stay the default and
hosted features require explicit opt-in.
