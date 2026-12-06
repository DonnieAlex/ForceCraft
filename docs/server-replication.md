# Replicas and lock ownership

Status: read-only replica mode implemented · transparent replication blocked

ForceCraft has a single authoritative server process. That process owns depot
content, changelists, opens and **all lock decisions**. There is no journal
shipping or multi-master replication transport in this codebase, so a replica
must not pretend to own locks or accept writes locally.

## Read-only replica mode

Set either variable when starting a replica:

```sh
FORCECRAFT_REPLICA=1 FORCECRAFT_ROOT=/srv/forcecraft-replica \
FORCECRAFT_PORT=1667 forcecraft
```

`FORCECRAFT_READ_ONLY=1` is accepted as an alias. On startup the server logs:

```text
forcecraft: listening on 0.0.0.0:1667 (root ..., read-only replica)
forcecraft: replica mode: writes and lock decisions are rejected; route them to the commit server (for example through forcecraft-broker)
```

In replica mode:

- Read commands (`files`, `fstat`, `print`, `filelog`, `annotate`, `changes`,
  `describe`, `sync`, `opened`, `have`, `where`, `dirs`, `sizes`, spec reads and
  the other read-only commands) are served normally.
- Authentication handshakes remain available so clients can connect.
- Every command that could change state, content or locks is rejected before it
  reaches a handler:

  ```text
  This server is a read-only replica; user-edit requires the commit server.
  ```

  The client receives an error record and a non-zero exit status. Add, edit,
  delete, move, lock, unlock, submit, shelve, resolve, revert, admin and spec
  writes are all covered.
- No open or lock record is created locally. Rejected `add`/`edit`/`lock`
  attempts leave `opened` empty on the replica.

## Populating a replica

Because there is no replication transport, populate the replica root from a
verified backup, a filesystem snapshot, or shared storage:

```sh
scripts/backup-server.sh --root /srv/forcecraft --dest /srv/bundle
# restore into /srv/forcecraft-replica while the replica is stopped
```

The replica reads `metadata.db` and CAS blobs exactly like the commit server.
It must be refreshed by an external process; it does not poll or tail a journal.

### Content transport

`p4 pull` (`FORCECRAFT_MASTER`) exchanges the signed state snapshot and then
fetches every referenced blob that is missing locally over one authenticated
`fc-fetchblob` connection; each object is SHA-256/size verified before the
atomic publish. A pulled replica can serve `print`/`sync` without a separate
blob copy step.

Blob bodies stream in fixed 64 KiB frames, so sender and receiver memory use
does not grow with the object size. A connection cut mid-body removes the
receiver's private temporary and publishes nothing; the next pull or push
restarts that object from zero. There is no byte-offset resume for replication
blobs.

`p4 push` (`FORCECRAFT_EDGE`) includes the master's advertised address in the
signed snapshot request. The edge fetches missing blobs from that address over
`fc-fetchblob` before applying the state, so a successful push leaves content
available. The address must be reachable from the edge; set
`FORCECRAFT_ADVERTISE_ADDR` on the master when it is behind NAT. A push whose
content cannot be fetched — an absent or unreachable address, or a transfer that
stops part-way — is rejected with an explicit replication error and the receiver
keeps its previous snapshot. It never applies metadata-only state for files it
cannot serve.

### Snapshot ordering and replay

A replicated state is a full replacement, not a merge. Re-applying the same
signed snapshot is idempotent: rows are upserted by key, rows absent from the
snapshot are deleted, counters are copied as-is, and CAS objects already present
are verified but not rewritten. Pull and push both use the same install path, so
a repeated push or pull cannot create duplicate files, changes, opens, have
records or blobs.

The receiver records the newest signed frame timestamp in
`<root>/replication.stamp`. A snapshot whose timestamp is strictly older than
that value is rejected with a replication error and leaves the local state
untouched, even when the signature is still inside the clock window. Equal
timestamps are treated as an idempotent re-send (for two different snapshots in
the same wall-clock second, last write wins). Delete `replication.stamp` only
when intentionally reseeding a root from a different snapshot source. Legacy
unsigned mode (`FORCECRAFT_REPL_ALLOW_LEGACY=1`) carries no ordering or replay
protection and is for rolling upgrades only.

`p4 push` now reports a rejection from the receiving server instead of treating
every release frame as success.

## Routing writes and locks to the commit server

The bundled broker can redirect write commands while leaving reads on the
replica. The broker parses the client command name, so list the write commands
explicitly:

```text
target = replica:1667;
listen = 1666;
directory = /var/lib/forcecraft-broker;
admin-name = "Admins";
admin-phone = 999/911;
admin-email = p4-admins@example.com;
redirection = selective;

altserver: commit
{
    target = commit:1666;
}

command: ^(add|edit|delete|move|lock|unlock|revert|submit|shelve|unshelve|reopen|integrate|merge|resolve|admin|client|user|group|label|branch|job|depot|stream|protect|triggers|typemap|login|logout)$
{
    action = redirect;
    destination = commit;
}
```

Reads stay on `target` (the replica); the listed commands go to the commit
server, which makes the lock/open decision. This is broker-level routing, not
in-server forwarding: the replica never decides a lock locally.

## What is not implemented

- Journal/replication transport from commit to replicas.
- Transparent in-server proxy of a lock/open decision to an upstream commit
  server (the broker can route the whole command, which is the supported path).
- Replica consistency checks or read-your-writes guarantees.
- Multi-commit-server failover or lock transfer.

Those require a replication protocol and conflict model that do not exist in
this codebase. The read-only mode above is deliberately fail-closed: a replica
cannot silently create divergent opens or locks.
