# Decision 0008 — DVCS transfer accepted as scope

Status: accepted 2026-12-08, superseded in part 2026-12-13. Issue: #476.
Scope change: #675. Extends the boundary recorded by #303; supersedes no
earlier record.

## 0. Scope change (2026-12-13)

DVCS transfer is now accepted scope and tracked as epic #675: repository init
and clone, fetch and push with atomic refs, remote administration, the
zip/unzip package boundary where the reference exposes it, tests and
documentation. It is actionable and queued behind the current batch; the
refusals stay in place until each milestone lands.

Scope note (2026-12-29, delivery update): milestones M1-M4 are implemented in
the #675 lane. The supported surface is recorded in
[`docs/dvcs-surface.md`](../dvcs-surface.md): init and clone over the existing
session with repository-scoped read/write protections, fetch and fast-forward
only push with one atomic ref transaction and package validation, client-side
remote/remotes records, and offline `zip`/`unzip` over the internal
`forcecraft-repo-package 1` manifest-plus-pack format. The internal package
format is integrity-checked by SHA-256 and is not encrypted; it is not a
standard ZIP container or a reference-archive compatibility claim, and unknown
markers are refused. Forced updates, deletes, GUI transfer dialogs, progress
and cancellation surfaces, a graph ref listing, and reference archive
compatibility remain outside this delivery and keep explicit refusals. The
reasoning below records why the earlier 0.2.x boundary was drawn where it was
and stays historically accurate.

## 1. Question

ForceCraft can store a repository specification, create a bare repository and
read history and objects from it. It cannot clone, fetch, push or exchange an
offline package, and the remaining names (`remote`, `remotes`, `zip`, `unzip`)
have no implementation. Should this cycle add the smallest real transfer, or
should the boundary stay where it is?

The answer has to cover the existing storage, the read commands, the replica
transport and the cost of shipping a half-working DVCS.

## 2. What exists today

- A repository specification is a server record plus a bare repository under
  the server root. Saving a spec attempts `git init --bare`; the spec can still
  be stored when the binary is unavailable, so the directory is not guaranteed.
- `user-graph` serves `log`, `rev-list` and `cat-file`. These are read-only,
  bounded and object-oriented. There is no ref listing, no tree walk, no pack
  and no transaction.
- Repository create, update and delete require a super user. Graph reads use
  the ordinary authenticated session. There is no repository-scoped read or
  write grant.
- `user-push` and `user-pull` replicate server state between ForceCraft
  servers. They exchange a signed full-state snapshot and content-addressed
  bodies using a shared replication secret, with chunked frames and
  integrity checks. Both require a super user. They do not carry repository
  refs or a repository pack, and they operate across a different trust
  boundary: a peer receives the server's metadata and content store, not one
  repository.
- The client has no remote record, local object store, ref namespace, pack
  reader, negotiation state or checkout path. The GUI has a Repos tab for
  specifications and no transfer dialog, queue entry, progress surface or
  cancellation path.

## 3. Decision

DVCS transfer remains **out of scope for the 0.2.x line**. The supported
repository boundary is repository specification administration plus read-only
graph queries.

- `init`, `clone` and `fetch` stay explicit local refusals. They must continue
  to fail before a connection is opened, so the message describes a missing
  product capability rather than an unreachable server or a bad port.
- `remote`, `remotes`, `zip` and `unzip` are **non-goals for this line**. They
  must not be described as available, and they must not acquire a partial
  implementation that cannot complete a round trip. #515 owns the precise
  refusal and help surface for those names.
- `push` and `pull` keep their current meaning: server-to-server replica
  replication, not repository transfer.
- No code path may simulate a transfer, copy files into a workspace, or present
  a repeated `graph cat-file` walk as a clone.
- The P2-5 parity row stays blocked, not done. It can be marked complete only
  when a real transport is implemented and verified.

The reasons are cumulative:

1. **No repository authorization model.** Writes are administrative and
   super-user-only; reads are not scoped to a repository. A transfer would
   either be limited to super users or silently widen access to every
   authenticated user. Neither is acceptable.
2. **No object or ref transport.** `graph cat-file` reads one object at a time.
   The replica snapshot is server-wide, super-user-only and semantically
   unrelated to a repository. None of it is a fetch or a push.
3. **No client-side repository model.** A clone needs remote records, an object
   store, refs, pack verification, a target workspace and a conflict path. None
   exists, and a file copy would leave a tree that only looks synchronized.
4. **No package contract.** A package needs a versioned layout, a manifest, a
   checksum and validation. An archive of the bare directory would carry
   server configuration and hooks, and it could not be verified or imported
   safely.
5. **No test or support capacity for a second protocol.** A transport needs
   negotiation, progress, cancellation, failure recovery, conflict reporting,
   destructive-push protection, authorization tests and long-running transfer
   tests. Shipping a narrow slice without that set would be less honest than a
   refusal.
6. **Priority.** The work is P3, no operator demand is recorded for it, and the
   current batch is focused on correctness and compatibility of the existing
   surface.

## 4. Rejected short paths

- **Build a clone by looping over `graph cat-file`.** Rejected: it cannot
  recover refs or trees, is not atomic, needs one round trip per object and
  would produce a local mirror with no trustworthy history.
- **Reuse the replica snapshot transport for clients.** Rejected: it transfers
  whole-server state and content, requires a shared secret and super-user
  rights, and has no repository scope. A client must never be able to replace
  server metadata as a side effect of a fetch.
- **Tunnel a repository service through `user-graph`.** This is the closest
  real path: the server already has bare repositories and an authenticated
  session. It is still not the smallest slice, because it needs ref
  advertisement, want/have negotiation, pack streaming, object verification,
  ref transactions, authorization and a client object store. It is not
  approved by this record and would need its own design and evidence.
- **Add a separate HTTP or SSH listener.** Rejected: it duplicates the session
  authentication and TLS policy, adds a second network surface, and creates a
  second place to enforce rate limits, timeouts and logging.
- **Zip the bare repository directory.** Rejected: a directory archive is not a
  package contract. It can include configuration, hooks and unrelated files,
  and it has no manifest, object closure check or conflict rule.
- **Use filesystem access to the server's bare repository.** Rejected as a
  client feature. It is already the operator path and remains outside the
  command surface.

## 5. Shape required if transfer is ever reopened

A future proposal must reuse the existing authenticated session and the
existing bare repositories. It must not add a second listener or a second
credential store. The smallest acceptable shape is a repository package: a
versioned manifest plus a pack, carried over the session for fetch and push,
or written to and read from an archive for offline exchange.

The following rules are requirements, not suggestions.

### 5.1 Remote records

- A remote is a named record with a server address, a repository path and an
  optional default branch. It is client-side configuration, not server state.
- A remote stores no password, token, private key or URL userinfo. A value that
  embeds credentials is rejected.
- `remote -o` and `remotes` print the record with any credential-like field
  redacted. Deleting a remote never contacts or changes the server.
- A remote name is unique per client configuration; an unknown name fails with
  the name and the available names, not with a network error.

### 5.2 Credentials and authorization

- Fetch and push authenticate through the existing connection path: the same
  server address, TLS policy, user, ticket and login challenge as every other
  command. No transfer-specific secret is introduced.
- Credentials never appear in progress output, summaries, package files,
  remote records or logs. A refused login fails before any pack is requested.
- The server enforces read permission for fetch and write permission for push.
  Repository administration stays super-user-only. Protected refs and server
  policy override any client request.
- If no repository-scoped write grant exists, push remains unavailable. A
  transport must not be the reason a permission model is invented in a hurry.

### 5.3 Progress and cancellation

- Progress is written to stderr from real transfer counters: objects and bytes
  actually sent or received, plus a final ref summary. It must not invent a
  percentage before the first object arrives.
- A quiet mode suppresses progress but never the final summary or an error.
  Machine-readable output goes to stdout and stays separate from progress.
- Cancellation closes the connection. The peer discards its temporary pack and
  leaves every ref unchanged. A cancelled transfer reports that no ref moved.

### 5.4 Failure and atomicity

- Fetch writes to a temporary pack, verifies the manifest, the declared
  checksum and the closure of every referenced object, then installs it. Any
  failure removes the temporary file and leaves the local repository unchanged.
- Push validates the complete pack and the requested ref changes before it
  updates anything. Ref updates are one transaction: either every accepted ref
  moves or none does. A rejected ref is reported with its old and new id.
- A dropped connection, a short frame, a bad checksum or an unsupported object
  aborts the operation. The first cut does not resume; the operator retries.
- Limits on pack size, object count and elapsed time are checked before large
  allocations, and an over-limit request is refused with the limit named.

### 5.5 Conflict rules

- Fetch is additive. Objects are installed, remote-tracking refs advance only
  on a fast-forward, and local branches are never rewritten. A divergent ref is
  reported and left for an explicit merge.
- Push is compare-and-swap against the advertised old id. A non-fast-forward
  update is rejected unless the operator asks for a forced update. There is no
  implicit merge, rebase or overwrite.
- Importing a package follows the same rules: an empty target may be
  initialized; a non-empty target accepts only a fast-forward; anything else
  is refused with the conflicting refs listed.

### 5.6 Destructive push

- A forced update requires an explicit force flag. Interactive use also asks
  for confirmation that names the ref and shows the old and new ids.
- Non-interactive use requires the force flag plus a separate acknowledgement;
  a single flag is not enough to rewrite history unattended.
- Deleting a branch or tag requires an explicit delete request and the same
  confirmation. It is never inferred from an empty source.
- Server-side protection and permissions are checked after the client request.
  A client cannot force through a protected ref.

### 5.7 Offline packages

- `zip` and `unzip` use the same manifest and pack as the online path. The
  manifest records the format version, repository name, refs with object ids,
  default branch, object count, byte count and a SHA-256 digest over the pack.
- The package contains no credentials, no absolute server paths and no server
  configuration or hooks. Import verifies the digest and object closure before
  writing.
- The package is integrity-protected by its checksum, not encrypted. The
  documentation must say so and must not imply confidentiality.
- The accepted archive layout must be confirmed against the compatibility
  fixture before the command is advertised. A package that only ForceCraft can
  read is not a compatibility claim.

### 5.8 Client and GUI

- The GUI may add a transfer dialog only after the command path exists. It uses
  the existing activity queue for progress and cancellation and shows the same
  ref summary and failure text as the CLI.
- No dialog, menu item or tooltip may imply that a transfer is available before
  the transport is implemented and gated.

## 6. Rules that stay in force now

- [`docs/dvcs-surface.md`](../dvcs-surface.md) remains the authoritative
  boundary statement for the command surface.
- `init`, `clone` and `fetch` refuse before connecting, name the supplied
  source or remote when there is one, and exit with status 1.
- `push` and `pull` remain replica operations with their existing super-user
  and configuration requirements. They are not repository transfer.
- `remote`, `remotes`, `zip` and `unzip` must not be documented or displayed as
  working. Until #515 lands, they are unknown commands; #515 replaces that with
  a precise refusal and help note.
- No GUI transfer dialog, progress window or cancellation surface is added.
- No operator guide suggests that a local checkout can be produced from a
  repository specification.

## 7. What remains open

- [PENDING] #515 must add tested, precise refusals for `remote`, `remotes`,
  `zip` and `unzip`, or implement them only after this decision is reopened.
- [PENDING] No repository-scoped read or write authorization exists.
- [PENDING] `user-graph` has no ref-listing command; any fetch or push needs
  one.
- [PENDING] No client remote record, object store, pack reader or checkout
  path exists.
- [PENDING] No package layout, manifest or import validation exists.
- [PENDING] P2-5 remains blocked; clone, fetch and push are not implemented and
  are not claimed.

## 8. Conditions for revisiting

Reopen this decision only when all of the following are named and evidenced:

1. a repository-scoped authorization model for read and write;
2. a ref-listing and negotiation design that reuses the authenticated session;
3. an approved transport design with progress, cancellation, atomic ref
   updates and destructive-push protection;
4. a client repository model with an object store and a conflict path;
5. a versioned package layout and a round-trip compatibility test;
6. a named owner and the transfer, failure and authorization tests needed for
   the gate.

Until then the boundary stays: repository specifications and read-only graph
queries are supported, and every transfer command is an explicit refusal.
