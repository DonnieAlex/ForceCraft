# Replicas and lock ownership

Status: read-only replica mode · bounded in-server write/lock forwarding
implemented · bounded single-file depot-content forwarding implemented ·
signed ordered journal following for those compact commits implemented ·
metadata-only topology registration and replica status implemented (#687) ·
operator-driven fencing, verified final catch-up, promotion and open/lock
transfer implemented (#688) · reverse resync, epoch/cursor reconciliation and
divergent-commit quarantine implemented (#689; automatic election is out of
scope under decision 0013) · pull-only refresh announced in the success reply ·
post-verification save failures roll back · multi-frame content commands not yet
in the journal

ForceCraft has a single authoritative server process. That process owns depot
content, changelists, opens and **all lock decisions**. The journal described
below is a one-way change feed from that process to an explicit follower; it is
not a multi-master transport. A replica must not pretend to own locks or accept
writes locally.

A replica can forward a small, explicitly bounded metadata/lock subset and one
bounded single-file content write to the commit server over the authenticated
replication channel. The commit server still makes the decision; the replica
never applies a forwarded depot write itself and never decides a lock locally.

## Read-only replica mode

Set either variable when starting a replica:

```sh
FORCECRAFT_REPLICA=1 FORCECRAFT_ROOT=/srv/forcecraft-replica \
FORCECRAFT_PORT=1667 forcecraft
```

`FORCECRAFT_READ_ONLY=1` is accepted as an alias. On startup the server logs:

```text
forcecraft: listening on 0.0.0.0:1667 (root ..., read-only replica)
forcecraft: replica mode: supported writes and lock decisions are forwarded to
commit:1666; everything else is rejected locally
```

With no forwarding target configured, the second line names the missing
configuration and keeps the old fail-closed behavior.

In replica mode:

- Read commands (`files`, `fstat`, `print`, `filelog`, `annotate`, `changes`,
  `describe`, `opened`, `have`, `where`, `dirs`, `sizes`, spec reads and the
  other read-only commands) are served normally.
- `sync`/`update` are served locally from the replica snapshot so a workspace
  can materialize without writing to the commit server. They update the
  replica's workspace/have view only; they never change depot content or lock
  records.
- Authentication handshakes and `p4 pull` remain available so clients can
  connect and the local snapshot can be refreshed.
- A command outside the forwarded subset that could change state, content or
  locks is rejected before it reaches a handler:

  ```text
  This server is a read-only replica; user-edit is not in the forwarded write/lock subset.
  ```

  The client receives an error record and a non-zero exit status. Add, edit,
  delete, move, submit, shelve, resolve, revert, admin and spec writes are all
  covered.
- No open or lock record is created locally. Rejected `add`/`edit`/`lock`
  attempts leave `opened` empty on the replica unless the command was in the
  forwarded subset and the commit server accepted it.
- A forwarded or rejected command is decided before the local handler or store
  read runs, and the replica does not register the asserted user or client for
  it. At `security>=1` the end user must first complete the replica's ticket
  challenge; an unauthenticated request is challenged or refused and never
  relayed. A forwarded command's real reply frames are relayed unchanged. A
  transport failure produces one explicit error and a release; the replica
  snapshot stays as it was.

## Forwarded write and lock subset

The supported subset is deliberately small and single-round-trip on the
forwarding channel:

| Command | Accepted form | Commit-server decision |
|---|---|---|
| `lock`, `unlock` | one or more file arguments, no options | Permissions, the open record and lock state |
| `property -a` | `-n <name> -v <value>` with optional `-s <n>` | Admin/super check, property row |
| `property -d` | `-n <name>` with optional `-s <n>` | Admin/super check, property row |
| `change -d` | exactly one change number | Ownership/super check, open-file guard, change row |
| `contentwrite` | `add`, `edit` or `delete`, one `//depot/...` path, SHA-256 id, decimal size, optional `desc` | Write permission, file state, digest/size verification, one submitted change |

Everything else is outside the subset and returns the routing error above. In
particular the ordinary content and workspace commands (`add`, `edit`, `delete`,
`move`, `submit`, `shelve`, `unshelve`, `resolve`, `revert`, `integrate`, `merge`,
`reopen`, `sync`) need multi-frame client interaction and are not forwarded by
this path. Use the broker whole-command redirect for them, or perform them
directly against the commit server. The `contentwrite` row is a separate,
compact command for one small file; it does not make the ordinary commands
forwardable.

### Bounded depot-content writes

`contentwrite` accepts four positional arguments — action (`add`, `edit` or
`delete`), one concrete `//depot/...` path, the SHA-256 id of the staged body and
its decimal size — plus an optional `desc` field for the change description.
The body is carried in a keyed `data` field on the replica hop only. The subset
accepts at most 65,536 bytes, one file, one action and one submitted change per
command. An `add` requires that the file does not already exist; `edit` and
`delete` require that it does. An `edit` must carry content. Wildcards, `..`,
revision and `@` specifiers and non-`//depot/` paths are refused.

The replica verifies the body's size and SHA-256 before staging it as an
immutable object in its CAS. Staging writes no depot row, change, open record or
lock and does not change the replica snapshot; an unreferenced object left by a
failed forward is reclaimed by the existing CAS garbage collector. The signed
`fc-forward` frame then carries only the compact descriptor and the replica's
reachable `host:port`, so the existing request cap, counter, HMAC and in-flight
cap apply unchanged. Set `FORCECRAFT_ADVERTISE_ADDR` on the replica when it sits
behind NAT; otherwise its configured bind address and port are used.

On the commit server the permission and file-state checks run before any body
is fetched. The object is then fetched from that replica over the authenticated
`fc-fetchblob` transport, which streams 64 KiB frames and verifies the declared
size and SHA-256 before an atomic publish. The handler repeats the verification
after reading the object. A bad digest, a wrong size, a truncated stream or an
unreachable source produces one explicit error and no depot change. Only after
every check passes are the file revision, change row and archive mirror written
under one state write lock and saved. The commit server never accepts
`contentwrite` outside the signed forwarding envelope; a direct request is
refused.

A successful content write changes the commit server only. The success reply
states explicitly that a replica's local view refreshes only on its next
`p4 pull`, so a client is not surprised when an immediate local read is stale.
There is no read-your-writes guarantee on the replica and no local write is
applied on a failed forward. Applying the write locally would leave the replica
with a partial version of the signed snapshot and a depot row the commit server
does not own; pulling the signed snapshot is the only honest refresh path in
this codebase.

The commit handler captures the one file row, change row, two change counters
and the archive bytes before installing them. If the durable save fails after
verification, those rows, counters and the archive mirror are restored under
the same write lock and the client receives an error rather than a success. The
command is fail-stop for that request: no later save can commit a change that
was reported as failed. The signed envelope, replay counter, allowlist and size
cap are unchanged by the rollback.

### Topology and configuration

```text
client ──> replica:1667 ── reads ──> local snapshot
                    │
                    └── fc-forward (signed) ──> commit:1666 ──> decision + reply
```

Replica side:

- `FORCECRAFT_REPLICA=1` (or `FORCECRAFT_READ_ONLY=1`) enables replica mode.
- `FORCECRAFT_COMMIT_SERVER=host:port` names the commit server. When it is not
  set, the existing `FORCECRAFT_MASTER` address is used.
- `FORCECRAFT_REPL_SECRET` must match the commit server. Forwarded requests
  carry a timestamp and HMAC-SHA256 tag over the encoded client frame, using the
  same construction as the snapshot endpoints. Plain TCP is refused unless
  `FORCECRAFT_ALLOW_PLAIN_REPLICATION=1`; a normal deployment uses `ssl:` and
  the existing `FORCECRAFT_SSL_CA` setting.
- The replica sends the authenticated session's user, client, workspace and
  program with the frame. Those values are the ones the commit server evaluates.

Commit-server side:

- `FORCECRAFT_REPL_SECRET` must be configured; without it the forwarding
  endpoint refuses every request.
- `FORCECRAFT_FORWARD_USERS=alice,bob` is the authorization allowlist. An empty
  or absent value disables forwarding completely. `*` trusts any asserted user.
  Only add service accounts or users whose replica-side use you intend; the
  allowlist is the trust boundary.
- The handler runs with `ticket`/`super` checks as usual. A user that is not an
  administrator still cannot use `property -a`/`-d`, and lock/unlock still
  requires write access or ownership of the open record. The replica cannot
  grant a permission the commit server would refuse.
- Under `security>=1`, the replica authenticates the end user before forwarding;
  a forwarded frame then skips a second interactive ticket challenge on the
  commit server because the HMAC is the peer authentication. The target user
  must still exist and pass the normal protection checks, and the client spec
  must already exist if the command needs workspace context.

Forwarding requires both sides to share the replication secret and the commit
server to list the user. Without that configuration the subset returns a
precise failure and never runs locally.

### Forwarding connection bound

One forwarded command owns one commit-server connection from the request until
the reply's `release` frame, so unchecked concurrency would let clients on a
replica consume the commit server's connection slots. The replica therefore
uses a strict in-flight cap instead of a connection pool:

- `FORCECRAFT_FORWARD_MAX_INFLIGHT` bounds simultaneous forwarded commands for
  the whole replica process (default 8).
- `FORCECRAFT_FORWARD_MAX_INFLIGHT_PER_USER` bounds simultaneous forwarded
  commands for one asserted user inside that process (default 2).
- Setting either value to `0` refuses every forwarded request. An unreadable
  value falls back to the default rather than removing the cap.

The permit is taken before the replica allocates a counter or opens a socket,
and it is returned when the reply is relayed or when the attempt fails, times
out or hits a size/frame cap. A request over either limit is refused locally
with an explicit `forwarding capacity exceeded` error and a release; no
connection, counter value or commit-side change is made, so the signing, replay
counter, allowlist and fail-closed behaviour are unchanged.

Connections are not reused because the current forwarding conversation is a
single request terminated by a release, while the commit server keeps
connection-scoped identity, authentication and client state. A pool would have
to add a per-frame session reset and discard a connection whenever a reply ends
mid-stream, times out or exceeds a cap. That lease protocol does not exist, so
sharing a socket between users or commands could mix session state; the
concurrency cap is the safe bound until it does.

### Forwarded-frame replay protection

Every forwarded frame carries `replica` and `seq` fields next to `data`, `ts`
and `mac`. The MAC covers all four values:

```text
signed_input = replica || ":" || seq || ":" || timestamp || ":" || payload
mac          = HMAC-SHA256(key = FORCECRAFT_REPL_SECRET, signed_input)
```

`seq` is a strictly increasing counter for one replica. Rewriting either the
identity or the counter invalidates the MAC.

Replica side:

- The first forwarded command generates a random replica identifier and writes
  it, with the last allocated counter, to `<root>/forward.state` (mode 0600).
  Set `FORCECRAFT_REPLICA_ID` to pin a readable identifier instead; it accepts
  ASCII letters, digits, `.`, `-` and `_`.
- The next counter is persisted with an fsync before the request is sent. A
  crash can therefore skip a value, but it cannot reuse one. A restarted
  replica resumes its sequence instead of starting over.
- If the identity cannot be generated or the state file cannot be written,
  forwarding is refused; no frame is sent.

Commit-server side:

- The last accepted counter for each replica is stored in the authoritative
  metadata database as `meta(key = 'forward-seq:<replica>')`. It is not part of
  the replicated `State` and is never sent to a peer.
- Acceptance is one `IMMEDIATE` SQLite transaction: read the stored value,
  compare, and write the new value before the inner command is decoded or
  dispatched. A duplicate or older counter is refused with a replay error and
  changes no lock, property or change state. Two connections cannot race past
  the check.
- The stored value survives a commit-server restart, so a frame captured before
  the restart is still refused afterwards.
- The timestamp must also sit within `FORCECRAFT_REPL_WINDOW_SECONDS`
  (default 300) of the commit server's clock. An out-of-window frame is refused
  even when its signature and counter format are valid.

Rebuild and rotation:

- A replica rebuilt from an empty root generates a new identifier and starts at
  counter 1. The old `forward-seq:<old-id>` row is left in place, becomes
  unreachable, and needs no cleanup. This is the normal rebuild path.
- Do not reuse a pinned `FORCECRAFT_REPLICA_ID` across a rebuild. If an
  identifier must be reused, clear its stored row on the commit server before
  the rebuilt replica forwards again; otherwise its new counter starts below
  the old floor and every frame is refused until the sequence passes it.
- Restoring the commit server from an older backup can roll its stored counters
  back below a replica's current sequence. The replica's higher counter is
  accepted, but a replica whose counter was already past the restored value
  waits for the gap; rotate that replica identifier if that is not acceptable.

Plaintext forwarding is refused unless `FORCECRAFT_ALLOW_PLAIN_REPLICATION=1`
is set explicitly on the commit server; TLS is the default. The opt-in changes
only transport confidentiality. The HMAC, replica counter and timestamp window
are still enforced, and a missing secret or an unwritable counter store fails
closed instead of falling back to unsigned forwarding.

## Signed journal following

The commit server publishes a bounded, ordered change feed for the compact
single-file writes accepted by `contentwrite`. A follower is an ordinary server
(not a read-only replica) whose `FORCECRAFT_MASTER` names the source. It asks for
new records explicitly with `user-journalfollow`; nothing is pushed and nothing
is polled in the background. Only super users may run the command.

One journal record is one submitted change: depot path, action, SHA-256 content
id, size, change number, description, asserting user and client, and a strictly
increasing source stamp. The source appends a record to
`<root>/replication-journal.jsonl` (mode 0600) only after the change was saved.
It retains at most 64 records and 1 MiB. Older records are dropped; a follower
whose cursor predates the retained window gets an explicit reseed error instead
of a silent skip. The source id is generated once into
`replication-journal.id`, or pinned with `FORCECRAFT_JOURNAL_ID`.

The follower's request carries `journal`, `replica`, `cursor`, the digest of the
entry at that cursor, a timestamp and an HMAC. The reply carries
`fc-journal-entry` frames, one per record, each with the chain's previous
digest, the source stamp, the digest of the exact record bytes, and an HMAC:

```text
request_input = "fc-journal-request:" || journal || ":" || replica || ":" || cursor
                || ":" || head || ":" || timestamp
entry_input   = "fc-journal-entry:"  || journal || ":" || replica || ":" || seq
                || ":" || prev || ":" || timestamp || ":" || digest
mac           = HMAC-SHA256(key = FORCECRAFT_REPL_SECRET, signed_input)
```

The receiver requires the sequence to be the cursor plus one, the previous
digest to equal its stored chain head, the payload digest to match the exact
body bytes, the MAC to verify in constant time and the timestamp to sit inside
`FORCECRAFT_REPL_WINDOW_SECONDS`. The record body is parsed only after those
checks and must itself agree with the signed envelope. A missing secret, a
malformed cursor, a partial signature, a plaintext connection without
`FORCECRAFT_ALLOW_PLAIN_REPLICATION=1`, or a broken chain fails closed. There is
no unsigned or legacy journal mode. The existing forwarding counter, snapshot
stamp and legacy snapshot opt-in are not changed by this path.

Each verified record is installed through the same stamped state path a pull
uses: the source's submitted file and change rows are copied into a follower
state copy and saved in one metadata transaction with the journal stamp
(source stamp plus payload digest). The referenced body is fetched over the
signed `fc-fetchblob` transport and checked for size and SHA-256 first. The
cursor file `<root>/replication-journal.cursor` (mode 0600) advances only after
that save commits. A retry of an identical record advances the cursor without a
second install; a different body at the same stamp is refused by the unchanged
snapshot guard.

Configuration:

- Source: `FORCECRAFT_REPL_SECRET` (required), `FORCECRAFT_FORWARD_USERS` to
  admit the compact writes, and optional `FORCECRAFT_JOURNAL_ID`. TLS is the
  default; use `FORCECRAFT_SSL_CA` on the follower for `ssl:` peers.
- Follower: `FORCECRAFT_MASTER` (the source), `FORCECRAFT_REPL_SECRET`, and
  optional `FORCECRAFT_JOURNAL_FOLLOWER_ID` for a readable follower id. The
  replay guard and cursor are local files, never part of replicated state.

### Lock-transfer semantics

Journal records carry submitted changes only. They never carry an open, a
pending changelist, a lock decision or workspace state, and the follower never
creates one from a journal entry. A local open on a depot path blocks that
path's journal record until it is resolved or reverted; applying a submitted
change underneath a local open would leave an open row the source does not
own. Opens on unrelated paths are left untouched and are never transferred.

There is no automatic promotion or failover election. If the source stops, a
follower continues to serve the last applied snapshot for reads, but it does
not promote itself. An ordinary follower that is not in read-only replica mode
refuses client writes and lock decisions while it has the standby role, and a
read-only replica forwards only its bounded subset to the commit server. Locks
remain owned by the commit server and are taken through the signed forwarding
subset or the broker redirect described above. Following a journal therefore
never creates a second lock authority and never creates a divergent local lock.
Only the explicit operator-driven promotion described below changes a standby
into a commit server.

### Failure and rollback

Verification, blob fetch and digest checks happen before any state row is
touched. A failure stops the batch and leaves the last durable cursor in place,
so the same record can be fetched again. If the stamped save fails, the
follower restores the previous durable state under the state lock — an empty
state on a root that has never saved — and writes neither a file row, a change
row, an archive mirror nor a cursor. A cursor write that fails after the state
committed is recovered by the identical-body retry, which does not duplicate
rows. Mixing a journal with a later full pull is supported only while the
snapshot is strictly newer than the last journal stamp; an older or equal
snapshot is refused by the existing guard. To move a root to a different
journal source, stop the follower and restore the whole root from a verified
backup.

Out of scope here: journaling ordinary multi-frame commands and automatic
failover or self-promotion. Opens and locks move only through the explicit
fenced failover and promotion workflow described below; journal records still
carry submitted changes only. Topology registration is metadata only and is
described in the next section; it does not change journal records, forwarding
permits or lock ownership.

## Topology registry and standby status

Every server keeps one local identity record beside its metadata database:
name, current address, role (`commit`, `standby` or `fenced`), epoch, journal
cursor, fence flag, promotion flag and promoted epoch. The record persists
across restart and is never part of the replicated `State`, so a signed
snapshot cannot overwrite the identity of the server that received it.
`FORCECRAFT_SERVER_NAME` pins a readable name; otherwise a random name is
generated once and kept. The epoch is `0` on a fresh root and changes only
through the explicit fence and promotion commands. A fenced or promoted role is
durable across restart even when the startup environment still names replica
mode or the old master.

A server is a standby when it is a read-only replica or when
`FORCECRAFT_COMMIT_SERVER` / `FORCECRAFT_MASTER` names a commit server.
Otherwise it is a commit server. Within one interval after startup, a standby
with a configured peer and shared `FORCECRAFT_REPL_SECRET` registers and then
refreshes its row every `FORCECRAFT_REGISTRATION_INTERVAL_SECONDS` (default 2
seconds). The refresh carries the server's current journal cursor, so lag falls
after a signed `user-journalfollow` advances that cursor.

Registration is a signed metadata frame, `fc-register`:

```text
fc-register:name\naddress\nrole\nepoch\ncursor\ntimestamp
mac = HMAC-SHA256(key = FORCECRAFT_REPL_SECRET, input = the line above)
```

No secret travels on the wire. The commit server requires `fc-register` over
TLS (unless `FORCECRAFT_ALLOW_PLAIN_REPLICATION=1` is set), verifies the MAC
and the clock window, accepts only the `standby` role, validates a plain
`host:port` address, and rejects a name already used by the commit server. It
then persists the row with `last_seen` in the metadata store. Registration is
refused on a standby; it writes no depot row, open, change or lock.

Lag is computed when the registry is read as the commit journal's retained head
sequence minus the standby's reported cursor. An entry is stale when more than
`FORCECRAFT_TOPOLOGY_STALE_SECONDS` (default 10 seconds) have passed since its
last registration. A stale entry is not silently dropped: it remains persisted
across restarts and is reported with the explicit reason, for example
`health=stale ... reason=no heartbeat for 12s (stale after 10s)`. A restarted
standby re-registers with its persisted name and becomes live again; its new
address and refreshed cursor replace the old row.

`fcc topology` is the read-only status command. It needs an administrator
account and prints one header, one `Server:` row per registered server (the
local server plus the remote entries), the `State:` counts and the replication
boundary line. Each row carries `name`, `role`, `address`, `epoch`, `cursor`,
`lag`, `health`, `last_seen`, and `reason` when stale. An unreadable registry
or unreachable server is reported as an error instead of a synthetic row; the
command never invents nodes and never changes state.

The desktop administration panel has a read-only Topology section (Tools >
Administration > Server Topology...) that reads the same `user-topology`
command. It renders only the returned rows with columns for name, role,
address, epoch, cursor, lag, health and last-seen time. Stale rows show the
server's reason. An empty reply states that no servers were reported, a failed
or disconnected read states that the registry is unreachable, and neither
state reuses old rows or invents a node.

Configuration and scope:

- `FORCECRAFT_SERVER_NAME`: optional name for the local identity record.
- `FORCECRAFT_REGISTRATION_INTERVAL_SECONDS`: standby refresh interval,
  default 2 seconds.
- `FORCECRAFT_TOPOLOGY_STALE_SECONDS`: staleness threshold, default 10 seconds.
- `FORCECRAFT_REPL_SECRET`, `FORCECRAFT_COMMIT_SERVER` / `FORCECRAFT_MASTER`,
  `FORCECRAFT_ALLOW_PLAIN_REPLICATION` and `FORCECRAFT_SSL_CA` keep their
  existing replication meanings.

The topology registry is read-only status. The explicit fence and promotion
commands update the local identity and registry rows (the fenced old master as
`role=fenced` at the frozen epoch and the promoted standby as `role=commit` at
the new epoch); `fcc topology` itself never changes state. Promotion, fencing,
final catch-up and open/lock transfer are described next; reverse resync of a
returning old master is described after them.

## Operator-driven failover: fencing, final catch-up, promotion and open/lock transfer

Failover is explicit and operator-driven under decision 0013. It has one short
write freeze, no automatic election, no quorum, no lease and no self-promotion:

```text
1. fcc failover fence     (on the old commit server)
2. fcc failover catchup   (on the standby, pulls and verifies the final signed snapshot)
3. fcc failover promote   (on the standby, becomes the commit server at the next epoch)
4. fcc failover status    (read-only inspection on either server)
```

All four subcommands require an administrator account; `fence`, `catchup` and
`promote` need a super user or administrator with mutation permission and are
audited. The commands carry their own explicit success and refusal lines.

### Fencing the old master

`fcc failover fence` raises the commit server's epoch from `E` to `E+1`, stores
`role=fenced` and the fence flag, and keeps it readable:

```text
Fenced old-master at epoch 1; writes and lock decisions are now refused and reads remain available.
```

Once fenced, every non-read command that could change depot state, metadata,
content, opens or locks is refused before any handler or user/client
registration runs:

```text
Server is fenced at epoch 1 (stale master): writes and lock decisions are refused; reads remain available. Reconnect clients and brokers to the promoted commit server after operator-driven failover.
```

The refusal uses an error-severity record so a client prints it and exits
non-zero instead of treating a refused write as success. A broker relaying that
record logs the reconnect notice and forwards the same guidance to the client.
Read commands, authentication and signed replication reads (`fc-dumpstate`, `fc-fencestate`,
`fc-fetchblob`, `fc-journal`) remain available. A forwarded write or lock sent
through a replica reaches the same gate and returns the same refusal with the
fenced reason; the replica snapshot is unchanged. A second `failover fence`
returns `already fenced at epoch ...; no epoch change was made` rather than
silently advancing the epoch again. The fence survives restart.

An ordinary follower that has the `standby` role but is not in read-only
replica mode also refuses client writes and lock decisions with an explicit
standby-at-epoch reason. `user-pull` and `user-journalfollow` remain available
for snapshot refreshes while it is still a standby.

### Final signed catch-up

`fcc failover catchup` runs on the standby. It first asks the source for a
signed fence-state statement over the authenticated replication connection:

```text
request  payload = "fc-fencestate" (signed ts/mac)
response input   = "fc-fencestate:" || name || "
" || role || "
" || address
                   || "
" || epoch || "
" || fenced(0|1) || "
" || timestamp
response mac     = HMAC-SHA256(key = FORCECRAFT_REPL_SECRET, input = response input)
```

The response MAC, shape and clock window are verified before use. Catch-up is
refused if the source is not fenced, names the same server, or its fenced epoch
does not advance the standby's epoch; nothing is changed in those cases. After
the fence is confirmed, catch-up pulls one final snapshot through the existing
signed snapshot path (`fc-dumpstate`/`fc-state`, HMAC, timestamp window, replay
digest guard and missing-blob fetch). That snapshot is installed through the
existing stamped transaction and its durable digest is checked against the
verified payload. The verified record (`failover-catchup`) stores the source
name/address, fenced epoch, snapshot timestamp/digest and verification time in
local metadata, not in replicated state. It survives restart, and the success
reply reports the verified epoch, snapshot and how many opens and locks are
ready for transfer. Promotion is impossible until this verified record exists
and still matches the durable snapshot digest.

### Promotion, epoch change and restart

`fcc failover promote` runs on the standby after the verified catch-up. It
computes the new epoch as `fenced_epoch + 1`, checks that the durable snapshot
digest still equals the verified catch-up digest, and moves every open and lock
under the new epoch before switching the identity in one durable sequence:

1. Every valid open record is assigned the new epoch; its lock moves with it.
   Invalid records and duplicate exclusive locks on the same depot are not
   silently accepted under two owners: they are removed and listed for
   re-establishment in the promotion reply and in the transfer record.
2. The state with the moved opens is saved synchronously. If that save fails,
   the previous open epochs are restored in memory and the operator gets an
   explicit failure; the identity is not switched.
3. In one metadata transaction the server records `role=commit`, the new epoch,
   `promoted`, the promoted epoch, the transfer record, and the fenced source
   row (`role=fenced` at the frozen epoch). If that transaction fails, the open
   epochs are rolled back and saved back to their previous values.
4. The promoted server sends a signed `fc-failover-notice` to the old master
   when it is reachable. The old master verifies the notice and records the new
   commit address and epoch so its refusal text and topology row tell clients
   and brokers where to reconnect. A failed notice is reported explicitly in
   the promotion reply and does not undo the already durable promotion.

The success reply includes the new epoch, reconnect guidance for clients and
brokers, the transferred open/lock counts, any refused entries, and whether the
old master notice was delivered. A second `failover promote` without a newer
epoch is refused with `already promoted at epoch ...; a second promotion without
an epoch change is refused`. A promoted server keeps the commit role across
restart even if `FORCECRAFT_REPLICA` and the old master address remain in its
environment; after promotion `user-pull` and `user-journalfollow` are refused
so the old snapshot cannot overwrite the new commit authority. The old master
stays fenced across restart and keeps any reconnect guidance it accepted.

### Lock and open authority under the new epoch

An open record carries the epoch under which it was granted. A lock or unlock
decision requires the server to be the writable commit authority at that epoch
and the open record to match the server's current epoch. A stale-epoch open is
refused with an explicit path and both epochs, listed for re-establishment under
the current epoch. Two clients cannot hold an exclusive lock on the same depot
path: the second lock is refused with the owner, client and current epoch. On
the old master every lock decision is refused by the fence before the handler
runs; on a standalone promoted commit the snapshot is the only transferred
open/lock authority. The two servers therefore never grant the same exclusive
lock, and no stale-epoch server decides a lock or a write.

The registry on both servers shows the new roles and epoch: the fenced old
master as `role=fenced` at the frozen epoch and the promoted standby as
`role=commit` at the promoted epoch. `fcc failover status` also reports the
local role, epoch, fence/promotion flags, the verified catch-up record and the
transfer counts and refused list.

### Repeatable drill

`scripts/replication-failover-drill.sh` starts two loopback servers, seeds
submitted content plus an open and lock, refuses catch-up before the freeze,
fences the master, checks reads and stale-master refusals (including a
forwarded lock), restarts the fenced master, pulls the final signed snapshot,
restarts the standby, promotes it, refuses a second promotion, verifies writes
and locks under epoch 2, checks lock contention, restarts the promoted commit,
and restarts the old master to confirm the fence and reconnect guidance persist.
Environment overrides: `SERVER_BIN`, `FCC`, `PARITY_TMPDIR` (or
`REPL_B_WORK`); `--keep` preserves the sandbox and logs. Every server it starts
is stopped on exit. The sibling `scripts/replication-resync-drill.sh` covers
the returning old master and quarantine decisions described above.

### Reverse resync: rejoining the fenced old master

A fenced old master does not silently return to service. The operator starts
reverse resync explicitly on that server:

```text
fcc failover rejoin
```

The target promoted commit server comes from `FORCECRAFT_COMMIT_SERVER` or
`FORCECRAFT_MASTER`, or from the signed failover notice recorded when the
standby was promoted. `rejoin` is refused unless this server is fenced.

The rejoining server first asks the target for a signed `fc-resyncstate`
statement and one complete state snapshot. The response MAC covers the server
name, role, address, epoch, journal identifier, journal cursor and chain head
digest, the target's last replicated state timestamp, the SHA-256 of the exact
snapshot bytes, and the timestamp:

```text
"fc-resyncstate:" || name || "\n" || role || "\n" || address || "\n"
                  || epoch || "\n" || journal || "\n" || cursor || "\n"
                  || head || "\n" || state_ts || "\n" || state_digest
                  || "\n" || timestamp
```

The receiver verifies the request signature, response MAC, clock window, field
shapes, snapshot digest and every missing blob before comparing anything. The
target serves this statement only while it is an active `commit` server at its
promoted epoch; a fenced or standby server refuses.

#### Epoch and cursor reconciliation

`rejoin` compares the local fenced identity and journal position with the
signed promoted statement. It refuses, leaving both servers unchanged, when:

- the local server is not fenced, the target is not an active commit server, or
  the target names the same server;
- the local fenced epoch is ahead of the promoted commit epoch;
- the local epoch equals the promoted epoch on a different server
  (equal-but-different state is not reconciled silently);
- the local journal source matches the promoted source and the local cursor is
  ahead of the promoted cursor;
- the local journal source matches and the cursor is equal but the chain digest
  differs (equal-but-different); or
- the local replication snapshot stamp is newer than the promoted snapshot or
  differs at the same timestamp.

A local cursor that is behind the promoted journal is a normal stale standby:
it catches up from the promoted snapshot and aligns to the promoted cursor. A
different local journal source (the old master's own journal) is archived, not
treated as the promoted journal's cursor.

#### Divergent local commits and quarantine

Before any state is replaced, the old master compares its submitted commits
(change metadata and exact file revisions with depot, action, content id,
content size and content digest) against the promoted snapshot. Commits that
match are reconciled as already present. Any local commit that is absent from
the promoted snapshot or differs from it is divergent and is copied into
explicit quarantine instead of being merged or dropped:

```text
<root>/quarantine/<id>/record.json
<root>/quarantine/<id>/blobs/<content-id>
```

The entry id names the change and a short fingerprint of the full commit. The
record keeps the change row, file revision metadata, source and target
epochs/servers, the reason, and body copies made before any save or garbage
collection could remove them. A first rejoin that finds a new divergence
writes the entries with `status=pending` and refuses with the entry ids, while
the old master remains fenced and its active state is unchanged.

Quarantine decisions are explicit operator commands:

```text
fcc failover quarantine list
fcc failover quarantine keep <id>
fcc failover quarantine discard <id>
```

`list` is read-only and prints each entry's id, status, change, author,
description, file revisions, reason and on-disk path. `keep` retains the record
and copied bodies under the quarantine directory, outside depot history.
`discard` removes the stored body bytes and records `status=discarded` so the
decision and its fingerprint remain visible; the divergent commit never enters
depot history. A rejoin is still refused while any entry is `pending`; once
every divergent commit for the local state is `kept` or `discarded`, the next
`rejoin` proceeds. Divergent commits are never auto-merged into the promoted
server and are never silently dropped.

#### Catch-up, demotion and standby status

After reconciliation with no pending quarantine, `rejoin` archives the old
master's own journal files under
`<root>/quarantine/old-master-journal-e<epoch>-<time>/`, installs the verified
promoted snapshot through the existing stamped transaction, aligns the local
journal cursor to the promoted journal id/cursor/head, and atomically changes
the identity to `role=standby` at the promoted epoch with `fenced=false`,
`rejoined=true` and the promoted commit recorded as its persistent standby
target. The same transaction refreshes the promoted commit's registry row in
the local topology.

The returned old master then behaves like any standby: it serves reads and
refuses client writes and lock decisions, pulls state with `p4 pull`, follows
the signed journal with `user-journalfollow` (starting after the aligned
cursor), and registers its role, epoch, cursor and lag in the promoted commit's
topology registry. The standby role, epoch and promoted target survive restart
even when the old environment still describes a commit server and names no new
master. `fcc failover status` also prints the `Quarantine:` pending, kept and
discarded counts.

`fcc failback` remains the separate, unchanged refusal. Reverse resync uses the
explicit `failover rejoin` and `failover quarantine` subcommands. Automatic
election, quorum, leases and zero-freeze promotion remain out of scope under
decision 0013.

### Repeatable reverse-resync drill

`scripts/replication-resync-drill.sh` starts a master and standby, promotes the
standby after fencing the old master, rejoins the old master as a standby,
restarts it, verifies it pulls new promoted state, follows the promoted journal
and appears as `role=standby` with cursor and lag in the promoted topology. A
second three-node run exercises divergent quarantine keep/discard decisions and
refuses to rejoin until they are made. Environment overrides are the same as
the failover drill (`SERVER_BIN`, `FCC`, `PARITY_TMPDIR` or `REPL_C_WORK`);
`--keep` preserves the sandbox and logs. Every server it starts is stopped on
exit.

## Populating a replica

Because there is no replication transport, populate the replica root from a
verified backup, a filesystem snapshot, or shared storage:

```sh
scripts/backup-server.sh --root /srv/forcecraft --dest /srv/bundle
# restore into /srv/forcecraft-replica while the replica is stopped
```

The replica reads `metadata.db` and CAS blobs exactly like the commit server.
A read-only replica is refreshed by an external process; it does not poll or
tail a journal. An ordinary follower can request signed journal records
explicitly with `user-journalfollow`, as described above.

### Content transport

`p4 pull` (`FORCECRAFT_MASTER`) exchanges the signed state snapshot and then
fetches every referenced blob that is missing locally over one authenticated
`fc-fetchblob` connection; each object is SHA-256/size verified before the
atomic publish. A pulled replica can serve `print`/`sync` without a separate
blob copy step. A forwarded `contentwrite` uses the same transport in reverse:
the replica stages the body in its CAS, the commit server fetches it with a
signed `fc-fetchblob` request, and the same digest/size rules gate the depot
change.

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

The receiver's replay guard is a signed timestamp paired with the digest of the
exact payload bytes that carried it. The digest is inside the signed input
because the MAC covers the whole payload: changing any snapshot row changes the
digest even when the timestamp stays the same.

- A snapshot with a strictly newer timestamp is installed normally.
- A strictly older timestamp is rejected with a replication error and leaves
  the local state untouched, even when the signature is still inside the clock
  window.
- An equal timestamp is installed only when the payload digest is identical to
  the last accepted one. That is the idempotent re-send of the same signed
  body: no row, counter or stamp changes. An equal timestamp with a different
  payload is a replay attempt and is refused; two different snapshots signed in
  the same second no longer use last-write-wins.
- The 300-second signed clock window, HMAC verification and the legacy opt-in
  are unchanged. A frame outside the window is reported as a clock error and a
  missing or partial signature is never downgraded.

The durable guard is a `replication-stamp` row in the authoritative metadata
store, committed in the **same SQLite transaction** as the state it protects.
If the save fails or the process stops before the commit, neither the state nor
the accepted stamp advances; a rejected push leaves the previous snapshot
serving reads. `<root>/replication.stamp` is an operator-facing mirror of that
row (`timestamp digest`) written after the commit. The database row is
authoritative, so a stale mirror after a crash cannot rewind the guard. Do not
edit the mirror to accept a snapshot; reseed the whole root instead.

Operator implications:

- Keep source timestamps monotonic. A master whose clock moves backwards can
  make a genuinely newer snapshot look stale; fix the clock rather than
  deleting the stamp.
- To re-seed a root from a different snapshot source, stop the receiver and
  restore the root from a verified backup. Removing only `replication.stamp`
  leaves the durable row in `metadata.db` in place. Legacy roots with a
  timestamp-only mirror and no database row refuse equal-timestamp retries
  because no payload digest is available; the next strictly newer snapshot
  migrates them to the paired form.

### Legacy unsigned snapshots

`FORCECRAFT_REPL_ALLOW_LEGACY=1` still admits frames with no `ts`/`mac`, but
those frames now have an ordering guard. A legacy frame carries the plain
secret, so the peer is known, but it makes no claim that can be checked for
freshness. The first unsigned snapshot a root accepts stores the SHA-256 digest
of the exact payload bytes along with the time the receiver accepted it. That
guard is committed in the same transaction as the state; the operator mirror is
written only after that commit. The digest carries a `legacy-unsigned:` prefix
so it cannot be mistaken for a signed stamp.

From then on the receiver compares payload digests instead of timestamps:

- A byte-identical re-send is idempotent. It leaves the state and the guard
  unchanged; a repeated push makes no state change at all, and a pull refreshes
  the local copy from the same body.
- Any different unsigned body is refused. With no signed timestamp there is no
  way to show that it is newer than the body already installed, so accepting it
  could roll the root back to a captured snapshot.
- A root that has accepted a signed snapshot refuses every unsigned frame,
  even one with a body it has seen before. This includes a root whose only
  record is a timestamp-only mirror from an older build. Enabling the legacy
  opt-in therefore cannot weaken signed mode or downgrade an existing root.
- When a legacy root starts receiving signed frames, the signed timestamp must
  be strictly newer than the time recorded with the unsigned guard. That
  installs the snapshot and replaces the legacy guard with a normal signed
  stamp. A signed frame from the same second as the last unsigned apply is
  refused; repeat it after the next second rather than deleting the stamp.

Operator implications:

- Seed an unsigned root only once. Plan the move to signed peers before the
  snapshot body changes; after the first apply, only the identical body may be
  re-sent.
- Do not leave the legacy opt-in enabled as a permanent mode. It limits replay
  but cannot authenticate a different body or prove that it is newer. A source
  that must keep sending changed snapshots needs signed `ts`/`mac` frames.
- A signed root cannot be migrated back to unsigned mode by configuration. To
  change the snapshot source, restore the whole root from a verified backup
  with the receiver stopped.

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
server, which makes the lock/open decision. This is broker-level routing and is
still the supported path for the full command surface.

The in-server subset above is different: the client talks only to the replica,
the replica relays the command over the signed replication channel, and the
commit server's real reply is returned to the client. Both paths leave the lock
and open decision on the commit server.

## What is not implemented

- Journal records for the ordinary multi-frame content commands (`add`, `edit`,
  `delete`, `submit`, `shelve`, `resolve`, `integrate`, and the rest of the write
  family). The signed journal carries the compact single-file `contentwrite`
  commits only; the ordinary commands need a workspace exchange that neither
  this relay nor the journal carries. Use the broker or the commit server
  directly.
- Applying a successful forwarded decision to the read-only replica snapshot,
  including a content write. The replica keeps its previous snapshot until the
  next `p4 pull`; there are no read-your-writes guarantees on the replica. The
  success reply says so explicitly. A non-replica follower applies journal
  records, not forwarded decisions, through its own stamped path.
- Automatic election, quorum, leases, self-promotion or zero-freeze failover.
  Operator-driven fencing, verified final catch-up, promotion and open/lock
  transfer are implemented (#688). Without an automatic election and
  lock-ownership conflict model, self-promotion could create two authorities
  for the same lock, so a standby never promotes itself.
- Automatic failback orchestration or zero-freeze return. Reverse resync is
  the explicit `failover rejoin` command after epoch/cursor reconciliation and
  explicit quarantine decisions; a divergent local commit is never auto-merged,
  and a server is never promoted, fenced or demoted by a timer.
- Replica consistency checks beyond the signed ordering, digest, cursor and
  snapshot guards described above.

Replica mode is deliberately fail-closed: a replica cannot silently create
divergent opens or locks. The journal path keeps that property by carrying only
submitted changes and by refusing a record whose path is open locally.
