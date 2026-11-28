# Server security model

Status: current controls and explicit limitations

ForceCraft assumes **remote clients are untrusted**, **administrators are
trusted**, and the server root is not a shared client filesystem. This document
lists the controls that enforce that model and the places where behaviour
intentionally degrades for remote clients.

## Authentication and authorization

- `security` follows the reference levels. `security=0` is explicitly
  unauthenticated and logs a startup warning; any client can claim a user name.
  Set `security>=2` or place the server behind a trusted network.
- A fresh server seeds the reference default protection table on the first
  registration: `write user * * //...` and `super user <first-user> * //...`.
  Set `FORCECRAFT_SUPERUSER` before first start to choose the super account
  deliberately. An empty table denies every operation; it never means "super
  for everyone". The server binds to `127.0.0.1` by default and warns when a
  non-loopback bind has no explicit super user.
- Super/admin gates use `require_super`/`require_admin`. Commands that change
  protections, users, groups, depots, triggers, typemaps, quotas, checkpoints,
  journals and other server configuration are gated.
- Passwords are stored as one-way hashes; tickets are validated against a
  connection challenge, not against a client-supplied replay value.
- Protections, ownership checks and `+l` exclusive locks are enforced in the
  handlers that open, edit, delete, move, integrate and submit.

## Workspace file I/O (local clients only)

Workspace paths belong to the client. The server never reads or writes them for
a remote connection. This closes two classes of abuse:

1. **File oracle:** a remote client could otherwise create an open whose
   `local_file` is `/etc/shadow` and ask `fstat -T fileSize,digest` for its size
   and MD5.
2. **Arbitrary write:** a remote client could otherwise place a resolve record
   whose `local_file` points anywhere writable by the server and accept the
   source revision to overwrite it.

The gate is:

```text
peer is loopback  OR  FORCECRAFT_ALLOW_REMOTE_WORKSPACE_IO=1
```

For remote clients without the override:

- `fstat -T fileSize,digest` does not read the workspace; pending-add size and
  digest are omitted rather than computed from a server-side path.
- `integrate`/`merge` cannot prove the workspace is clean, so a resolve record
  is always created instead of risking a clobber.
- `revert -a` keeps files open when it cannot compare workspace content, rather
  than reverting unseen edits.
- `resolve -as` (accept source) and safe resolve are refused with a message
  telling the client to sync/fetch the revision and resolve locally. Explicit
  `-at`, `-ay` and `-am` record the decision without touching a local file.

For trusted shared-filesystem deployments (client and server on the same host,
or a shared root), set `FORCECRAFT_ALLOW_REMOTE_WORKSPACE_IO=1` to restore the
full server-side workspace behaviour.

## Paths and storage

- Depot/archive paths are split into components; empty, `.`, `..`, backslash,
  colon and NUL components are rejected before a filesystem write.
- CAS blob ids must be exactly 64 hex characters; arbitrary ids are not turned
  into paths.
- SQLite statements use bound parameters; no user value is interpolated into
  SQL text.
- Metadata database, WAL and spool files are created mode `0600`; the state root
  is mode `0700`. TLS private keys are not chmodded by the server, but startup
  warns if group/other bits are set.
- Upload spools use a stable name derived from user, client and depot, with a
  whole-file digest/size sidecar. A changed local file restarts the spool
  instead of appending to a stale prefix.
- Quotas are checked before the submit ACK and again under the write lock before
  mutation; the alternate revision paths that are not checked are listed in
  `server-quotas.md`.

## Triggers and monitors

Trigger commands are administrator-authored and run through `sh -c` with the
server account's privileges. `%user%`, `%client%` and `%depotFile%` are
single-quoted, but the command itself is code: only administrators should be
able to edit the trigger table. Treat trigger configuration as equivalent to
shell access on the server host.

## Replication

Replicas run with `FORCECRAFT_REPLICA=1`, serve reads only, and reject every
write or lock decision before its handler. See `server-replication.md`. There
is no journal transport, so a replica must be populated from a verified backup
or shared snapshot; it never decides locks locally.

## Known limitations

- TLS uses server certificates only; there is no client-certificate
  authentication. Use tickets/security levels for user authentication.
- Trust-on-first-use pins a certificate, but the first connection is trust on
  first use by definition. Distribute the expected fingerprint out of band.
- Remote clients lose server-side resolve/fstat convenience (see above) because
  the clean-room server does not implement the reference client's local
  workspace callbacks for those paths.
- The server is single-node. It is not a hardened multi-tenant sandbox; run it
  under a dedicated account and restrict filesystem access to its root.
