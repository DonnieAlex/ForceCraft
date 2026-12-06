# Server transfer and storage quotas

Status: implemented · ForceCraft extension · server-side only

Quotas are a **ForceCraft extension**. The reference server has no `MaxFileSize`
group field or equivalent built-in quota spec, so nothing here changes group
specs or reference-compatible command behaviour. Quotas are enforced entirely by
this server and do not alter the client or GUI.

## Limits

Three independent limits can apply to a submit:

| Limit | Scope | Meaning |
|---|---|---|
| Maximum file size | global / user / depot | Reject any proposed file whose new content exceeds the limit. Applies to submits and shelves. |
| User submitted bytes | user | Total head-content bytes attributed to the user after the submit. |
| Depot head bytes | depot root (`//depot`) | Total head-content bytes under the depot root after the submit. |

A zero value means **unlimited**. Stored rows combine with environment defaults
as follows:

- Effective maximum file size is the strictest non-zero value among the global
  env default, the user row, and the depot row(s) touched by the submit.
- Effective user bytes is the strictest non-zero value among
  `FORCECRAFT_USER_QUOTA` and the user row's `max_bytes`.
- Effective depot bytes is the strictest non-zero value among
  `FORCECRAFT_DEPOT_QUOTA` and that depot row's `max_bytes`; each depot root
  touched by a multi-depot submit is checked against its own limit.

### Environment defaults

Read at call time; unset or zero is unlimited:

```sh
FORCECRAFT_MAX_FILE_SIZE=1073741824   # 1 GiB per file
FORCECRAFT_USER_QUOTA=10737418240     # 10 GiB per user
FORCECRAFT_DEPOT_QUOTA=536870912000   # 500 GiB per depot root
```

Values are plain bytes. Invalid or non-numeric values are treated as unset.

## Attribution

Submitted bytes are attributed to the author of a file's **head change**, not to
the workspace owner or the current submitter:

- Committed usage is the sum of head content sizes. Each file is counted once,
  under its head change's user and under its **depot root** (`//depot/a/b` counts
  toward `//depot`).
- On submit, the old head size is removed from the old author's total and the
  new size is added to the submitting user's total. A file moving between
  depots is projected as a removal from the old depot and an addition to the new
  one.
- Deletes and undo-deletes contribute zero bytes.

Deleting a file therefore frees the old author's usage even when someone else
performs the delete.

## Enforcement points

1. **Final submit ACK (`dm-SubmitFile`, all files received).** Before the server
   acknowledges and asks the client to commit, it projects the proposed head
   sizes and rejects the submit with a `Submit failed: ...` message. The
   in-flight submit and its spools are dropped, so no later frame can commit it.
2. **Commit (`dm-CommitSubmit`).** Under the state write lock and immediately
   before any file is mutated, the server re-checks the same projection. This
   closes the race where two submits pass the ACK check and then compete for the
   same remaining quota. The already-published blobs are left for normal
   orphan/blob garbage collection.
3. **Shelve (`dm-SubmitFile` with `handle=shelve`).** Only the maximum file size
   is enforced, using each spool's size before the shelved records are stored.
   Shelf bytes are **not** counted against user or depot byte quotas: a shelf is
   pending work, not depot head content. A rejected shelf is cleared and its
   spools are removed.
4. **Read-only operations are never quota-checked.** `print`, `sync`, `files`,
   `filelog`, and other reads are unaffected. Quotas gate writes, not reads.

Lowering a limit below current usage does not lock the tree. A byte total is
refused only when the submit increases it beyond the limit; deletes and edits
that leave an over-limit total flat or reduce it still proceed, so the overage
can be worked down without an administrator raising the limit again. The user
and depot totals follow the same rule.

Messages are reported as normal server message lines, for example:

```
Submit failed: //depot/a.bin is 2097152 bytes; the maximum file size is 1048576 bytes.
Submit failed: user 'alice' would use 2097152 bytes; the quota is 1048576 bytes.
Submit failed: depot //depot would use 2097152 bytes; the quota is 1048576 bytes.
Shelve failed: //depot/a.bin is 2097152 bytes; the maximum file size is 1048576 bytes.
```

## Admin commands

Quotas are managed by a super-user through the existing `admin` command. The
table lives in `metadata.db` and survives restarts and checkpoints.

```text
admin quota --list
admin quota --user <name> [--max-file-size <bytes>] [--max-bytes <bytes>]
admin quota --depot <path> [--max-file-size <bytes>] [--max-bytes <bytes>]
admin quota --user <name> --delete
admin quota --depot <path> --delete
```

- A set replaces the whole row: omitted limits become `0` (unlimited for that
  row; env defaults still apply).
- `--delete` removes the row instead of setting it.
- `--depot` takes a depot root, for example `--depot //depot`.
- `--list` prints every row and one defaults line. Zero renders as `unlimited`:

```text
Quota depot '//depot': max file size 1073741824, max bytes unlimited.
Quota user 'alice': max file size unlimited, max bytes 1048576.
Defaults: max file size 1073741824, user bytes unlimited, depot bytes unlimited.
```

With neither `--list` nor a `--user`/`--depot` target, the command prints:

```text
Usage: admin quota { --list | --user <name> | --depot <path> } [--max-file-size <bytes>] [--max-bytes <bytes>] [--delete]
```

## Storage

`metadata.db` contains:

```sql
CREATE TABLE IF NOT EXISTS quotas (
    scope TEXT NOT NULL,        -- 'user' | 'depot'
    id TEXT NOT NULL,
    max_file_size INTEGER NOT NULL DEFAULT 0,
    max_bytes INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (scope, id)
);
```

The table is created on open/load for existing databases, so upgrading an older
metadata store needs no manual migration. Database and WAL/SHM files keep their
`0600` permissions.

## Limitations

- Usage is computed from implemented head records on every check; there is no
  incrementally maintained byte counter. This keeps the accounting correct after
  deletes, restores, and concurrent submits without a second source of truth.
- Shelved content is not covered by byte quotas (see above).
- Maximum file size is checked once all content for the submit has arrived (and
  again at commit), not per received chunk. An oversized upload therefore still
  consumes spool space and transfer time before it is rejected.
- Quota rows live only in `metadata.db`; restoring an older JSON-only snapshot
  does not restore them. Metadata checkpoints (`VACUUM INTO`) do include them.
- Quota enforcement is not reproduced by the reference server, so client-visible
  behaviour differs only when a quota is configured.
- Only submit/commit and shelf insertion are gated. Other administrative paths
  that can create or copy revisions (for example populate, unshelve, or branch
  copy) are not quota-checked.
- No per-file-type or per-workspace quota scopes are provided.
