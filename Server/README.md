# ForceCraft

A clean-room reimplementation of a version-control server in Rust,
interoperable with the official `p4` command-line client.

This directory is the server member of the ForceCraft workspace. The clean-room
client lives in [`../Client`](../Client/README.md); the repository overview is
in [`../README.md`](../README.md).

> **Clean-room**: no proprietary source code was decompiled or copied. Everything
> here is written from scratch against the `p4` wire protocol as observed on the
> socket between the `p4` client and a running server (black-box), plus publicly
> documented behavior.

## Status

A working, durable server that speaks the `p4` wire protocol. The commands
below are implemented and verified against the official `p4` client.

**Protocol & foundation**

- [x] Wire framing (checksum + length header, key/value records)
- [x] Connection handshake (`protocol`, `user-discover`)
- [x] Multi-revision file history (edit → submit creates a new revision)

**Read commands**

- [x] `p4 info`, `p4 depots`, `p4 depot -o` / `-i` / `-d` (local & stream depots)
- [x] `p4 files` (`-e`, `-m`, `@label`), `p4 fstat`, `p4 filelog` (`-m`), `p4 annotate`, `p4 print` (patterns, `@label`, `-q`, `-a`, `-T attr`), `p4 diff` (`-du`), `p4 diff2`
- [x] `p4 changes` (submitted/pending/shelved, file filters, `-l`/`-m`/`-c`/`-u`), `p4 change -o` / `-i` / `-d`, `p4 describe` (`-du`/`-ds`)
- [x] `p4 opened`, `p4 have`, `p4 where`
- [x] `p4 users`, `p4 user -o` / `-i` / `-d`, `p4 groups`, `p4 group -o` / `-i` / `-d` (nested subgroups)
- [x] `p4 counters`, `p4 counter`, `p4 keys`, `p4 key`, `p4 dirs`, `p4 sizes` (`-s`), `p4 cstat`
- [x] `p4 labels`, `p4 label -o` / `-i` / `-d`, `p4 labelsync` (revisioned), `p4 tag`
- [x] `p4 jobs` (`-e`/`-l`/`-m`), `p4 job -o` / `-i` / `-d`, `p4 fix` (`-d`), `p4 fixes`
- [x] `p4 branches`, `p4 branch -o` / `-i` / `-d`
- [x] `p4 resolved`, `p4 integrated` (empty result), `p4 login2`, `p4 logger`, `p4 streamspec`, `p4 list`, `p4 review` / `p4 reviews` (listing)
- [x] `p4 stream -o` / `-i` / `-d`, `p4 streams`, `p4 switch` (share/import/exclude views)
- [x] `p4 servers`, `p4 server -o` / `-i` / `-d`
- [x] `p4 repos`, `p4 repo -o` / `-i` / `-d` (graph-depot repo specs + bare Git storage)
- [x] `p4 graph log` / `rev-list` / `cat-file` (read-only Git repos)
- [x] `p4 protect -o` / `-i`, `p4 protects` (write/read enforcement), `p4 configure show` / `set` / `unset` (incl. `security`)
- [x] `p4 typemap -o` / `-i` (applied on add), `p4 triggers -o` / `-i`, `p4 spec -o <type>` (field definitions)
- [x] `p4 property -a` / `-d` / `-l`, `p4 attribute -n` (shown via `fstat -Oa` / `print -T`)
- [x] `p4 archive -D`, `p4 restore -D` (archive depots)
- [x] `p4 verify` (archive digests), `p4 dbstat -a`, `p4 monitor show` / `clear`, `p4 admin checkpoint` / `journal` / `stop`

**Workspace & write commands**

- [x] `p4 clients`, `p4 client -o` / `-i` / `-d` (client spec store, auto-registration)
- [x] Client `View:` mapping and stream-generated views
- [x] `p4 populate` (depot path, branch view and stream forms; local trees import through `add`/`submit`)
- [ ] Guided fresh-server stream creation (`docs/plans/streams-from-start.md`)
- [x] `p4 add` (multiple files, `-t`/`-n`), `p4 edit`/`open`/`delete` (`-n`), `p4 move`, `p4 revert` (`-k`/`-n`), `p4 reopen` (`-t`)
- [x] `p4 submit` (file subsets, `-c`, `-r`, depot archive + change/rev records)
- [x] `p4 sync` (patterns, `@label`, `-f`/`-n`/`-k`/`-q`, per-client have state), `p4 flush`
- [x] `p4 status`, `p4 reconcile` (`-n`), `p4 clean` (`-n`)
- [x] `p4 lock`, `p4 unlock` (lock state shown in `opened`)
- [x] `p4 integrate`, `p4 copy`, `p4 merge`, `p4 resolve` (branching)
- [x] `p4 shelve`, `p4 unshelve`, `p4 reshelve` (pending changelists)
- [x] `p4 unsubmit` (`server.allowrewrite=1`; becomes a shelf), `p4 resubmit` (`-l`/automatic)

**Authentication**

- [x] `p4 passwd`, `p4 login`, `p4 logout` (tickets, `security=2..4` challenge)
- [x] `p4 pull` / `p4 push` state replication between ForceCraft peers

**Persistence & build**

- [x] On-disk persistence (JSON metadata + depot archives), reload on startup
- [x] Crash-consistent state snapshots: staged write + `fsync` + atomic rename,
      directory `fsync`, checksum sidecar and a previous-generation fallback
- [x] CI on a Tuesday/Thursday schedule and manual dispatch (`build.yaml`): Rocky Linux 9 container, portable tarball, published release

See [PLAN.md](PLAN.md) for the full parity roadmap and what remains, and
[INSTALLATION_INSTRUCTIONS.md](INSTALLATION_INSTRUCTIONS.md) for a complete
production installation, TLS, first-super-user, user/group, protection, and
reverse-proxy setup guide.

**Companion daemons**

The server workspace also builds two protocol-aware proxies:

- [`forcecraft-proxy`](SERVER_PROXY.md) — a caching reference-protocol proxy. It relays between
  clients and an upstream server and caches file bodies by digest.
- [`forcecraft-broker`](SERVER_BROKER.md) — a command broker. It applies
  `pass`/`reject`/`redirect`/`filter` policies per p4 command.

```sh
cargo build --release -p forcecraft
./target/release/forcecraft-proxy -p 1667 -t 127.0.0.1:1666 -r /var/cache/fc-proxy
./target/release/forcecraft-broker -c /etc/forcecraft/broker.cfg
```

## The wire protocol

A packet is:

```
[ checksum: u8 ][ length: u32 little-endian ][ payload ]
```

where `checksum` is the XOR of the four length bytes. The payload is a sequence
of records:

```
key \0   value_len: u32 LE   value   \0
```

An empty key marks a positional argument; the `func` field names the RPC.
`func = protocol` is the handshake, `func = release` ends a server response,
and `client-*` / `user-*` name the server→client / client→server calls.

See [`src/protocol.rs`](src/protocol.rs) for the implementation and tests.

## Build & run

From the repository root:

```sh
cargo build --release -p forcecraft
FORCECRAFT_PORT=1666 FORCECRAFT_ROOT=/tmp/forcecraft-root ./target/release/forcecraft
```

`cargo build --release` without `-p` builds the client too.

### TLS (`ssl:host:port`)

ForceCraft can serve the p4 protocol over TLS. Provide a PEM certificate chain
and unencrypted PEM private key (or `FORCECRAFT_SSL=1` to use
`$FORCECRAFT_ROOT/ssl-cert.pem` and `ssl-key.pem`):

```sh
FORCECRAFT_PORT=1666 \
FORCECRAFT_ROOT=/srv/forcecraft \
FORCECRAFT_SSL_CERT=/etc/forcecraft/server.pem \
FORCECRAFT_SSL_KEY=/etc/forcecraft/server.key \
./target/release/forcecraft
```

Connect with the official client using its SSL syntax and establish trust:

```sh
p4 -p ssl:example-server.com:1666 trust -y
p4 -p ssl:example-server.com:1666 info
p4 -p ssl:example-server.com:1666 files //...
```

ForceCraft serves TLS 1.2 for compatibility with current `p4` clients. The
client stores the server fingerprint in its trust file; use a CA-signed
certificate for normal deployments, or `p4 trust` for a self-signed one.

Replication peers must share a strong `FORCECRAFT_REPL_SECRET`; the internal
state endpoints are disabled unless it is set. `FORCECRAFT_MASTER` /
`FORCECRAFT_EDGE` also accept `ssl:host:port`, with `FORCECRAFT_SSL_CA` naming
the peer CA certificate:

```sh
# replica that pulls from a TLS master
FORCECRAFT_REPL_SECRET=change-me \
FORCECRAFT_MASTER=ssl:master.example.com:1666 \
FORCECRAFT_SSL_CA=/etc/forcecraft/ca.pem ./target/release/forcecraft
# server that pushes to a TLS edge
FORCECRAFT_REPL_SECRET=change-me \
FORCECRAFT_EDGE=ssl:edge.example.com:1666 \
FORCECRAFT_SSL_CA=/etc/forcecraft/ca.pem ./target/release/forcecraft
```

Replication frames (`fc-dumpstate` requests, `fc-loadstate` requests, and
`fc-state` responses) carry `ts` (Unix seconds) and `mac`: HMAC-SHA256 under
`FORCECRAFT_REPL_SECRET` over `ASCII(decimal ts) || ":" || payload`, as
lowercase hex. The payload is the JSON `data` bytes verbatim for state frames,
and the fixed literal `fc-dumpstate` for dump requests. **Signed frames do not
carry the secret**, so capturing one cannot yield the HMAC key. The receiver
rejects a missing or mismatched tag and a timestamp more than
`FORCECRAFT_REPL_WINDOW_SECONDS` seconds away from its own clock (default 300).
Keep peer clocks synchronized (NTP). The built-in `FORCECRAFT_MASTER` pull and
`FORCECRAFT_EDGE` push sign outgoing frames and verify incoming ones
automatically. `FORCECRAFT_REPL_ALLOW_LEGACY=1` is for a mixed-version rolling
upgrade only: it also sends/accepts the old plain `secret` field and logs a
warning; remove it once all peers are upgraded. Operators can produce or check a
tag with the stdlib helper:

```sh
# state frame (fc-loadstate data / fc-state data)
FORCECRAFT_REPL_SECRET=change-me scripts/repl-sign.py sign --payload-file snapshot.json
# ts=1795949815
# mac=390422826fb0a621fde5c637b8285770829d48264cb3b9dc16330093328766d6
FORCECRAFT_REPL_SECRET=change-me scripts/repl-sign.py verify --payload-file snapshot.json --ts 1795949815 --mac 390422826fb0a621fde5c637b8285770829d48264cb3b9dc16330093328766d6

# fc-dumpstate request (fixed payload)
FORCECRAFT_REPL_SECRET=change-me scripts/repl-sign.py sign --payload fc-dumpstate
```

`p4 pull` fetches missing CAS blobs after the signed snapshot. `p4 push`
includes the master's advertised address and the edge fetches missing blobs
before applying the state; set `FORCECRAFT_ADVERTISE_ADDR` when the master is
not reachable at its local socket address. If missing content cannot be fetched,
the push reports a replication error and the receiver keeps its previous state
instead of accepting a metadata-only snapshot.

### Security settings

- At `security=0` an empty protections table allows ordinary access but does
  not make every user super. The first registered account becomes a hidden
  bootstrap super user; set `FORCECRAFT_SUPERUSER=<name>` before first start to
  choose explicitly. The table stays empty, matching the reference. At
  `security>=1` an empty table denies until an administrator installs one. On a
  non-loopback bind the server warns when `FORCECRAFT_SUPERUSER` is unset, when
  `security` is `0`, or when TLS is disabled.
- Bind with `FORCECRAFT_BIND` (default `127.0.0.1`); set it to `0.0.0.0` only
  when the server must be reachable directly. Behind a proxy keep
  `127.0.0.1`. Set `FORCECRAFT_ADVERTISE_ADDR=host:port` when the public
  address differs from the backend address.
- Server-side workspace file I/O and initial-password bootstrap are opt-in:
  `FORCECRAFT_ALLOW_LOCAL_WORKSPACE_IO=1` and/or
  `FORCECRAFT_ALLOW_INITIAL_PASSWORD_BOOTSTRAP=1`. A loopback peer is not proof
  of a local client when a broker or reverse proxy is in front; do not enable
  these behind a forwarder. Without them, remote-safe fstat/resolve behavior is
  used and passwords must be set locally first.
- Mutual TLS is optional: set `FORCECRAFT_TLS_CLIENT_CA` to a client CA and
  `FORCECRAFT_TLS_CLIENT_CERT_MAP` to a fingerprint→user file. `fcc`/GUI send
  a client certificate from `FORCECRAFT_TLS_CLIENT_CERT` and
  `FORCECRAFT_TLS_CLIENT_KEY`.
- `FORCECRAFT_AUDIT_LOG` appends one JSON line per accepted mutating command
  (no field values, so no passwords). It is created `0600`; external shipping
  is left to a log collector.
- Passwords are stored salted and stretched (SHA-256, 120k iterations) rather
  than as reusable material; legacy records are upgraded on the next successful
  login. Comparisons are constant-time.
- Tickets are random 128-bit values and expire after 12 hours. Every challenge
  (both `p4 login` and each later connection that needs authentication) carries a
  fresh 128-bit random token, and the response is validated by deriving it from
  the stored ticket and that exact token. A response captured from an earlier
  challenge therefore does not authenticate, even if the ticket is unchanged.
  The derived official response is
  `MD5(MD5(challenge || ticket) || daddr)` (uppercase hex; `daddr` is the
  `daddr` field of the client's `crypto` request), with the first digest alone
  accepted for older clients. `fcc`'s `MD5(ticket + ":" + challenge)` is also
  accepted, so tickets issued by either client work with the other. The stored
  `ticket_checks` map is retained only for on-disk state compatibility; it is
  not consulted for authentication. Use TLS anyway: the ticket and challenge
  still travel on the wire.
- Authentication is enforced at `security` level 1 and above (level 0 trusts
  client-supplied user names). Only users created with `p4 user -i` (or the
  configured `FORCECRAFT_SUPERUSER`) may set an initial password without a
  ticket; unknown names cannot self-provision. Set
  `dm.user.setinitialpasswd=0` to disable the bootstrap entirely, and set
  passwords **before** raising `security`. The first registered user remains
  the bootstrap super user; set `FORCECRAFT_SUPERUSER` to choose that account
  deliberately. At `security>=1` an empty table denies every operation until a
  new table is installed. An
  invalid `security` value is reported and treated as level 0. The server warns about passwordless accounts on a
  non-loopback start. A server with no passwords is unreachable except through
  `FORCECRAFT_SUPERUSER` once initial password setting is disabled.
- `admin` access covers metadata administration but is not `super`: changing
  protections, triggers, configuration, server specs, or administrative
  commands requires `super`.
- Protections follow the reference semantics: permission levels are cumulative
  (`list` < `read` < `open` < `write` < `admin` < `super`), the table is
  evaluated in order, and exclusionary path mappings lower the level for
  earlier lines while a later line may re-grant. `=read`/`=open`/`=write`
  exclusions remove only that right. List access reveals names and metadata;
  read access is required for file content. Host fields accept IP addresses,
  comma-separated lists, CIDR notation (IPv4 and IPv6), and `proxy-` prefixes.
  Group owners are not group members, `=branch` denials are honoured, and an
  empty protections table grants nothing. Content transfer (`sync`, `update`,
  `print`) always requires read access; list access only reveals metadata.
  Changing counters or keys requires admin access, and the protections table
  itself is super-only.
- Administrative commands (`protect`, `triggers`, `configure`, depot/stream/
  server/repo specs, groups, `admin`, keys/properties, archive/restore) require
  super access.
- Server state and archive files are written with mode `0600`; the root
  directory is `0700`.
- Wire frames are capped at 256 MiB; unsafe depot/repo paths are rejected.
- Trigger substitutions (`%user%`, `%client%`, `%depotFile%`) are shell-quoted.
- Use TLS for any non-loopback deployment; plain TCP and plain replication are
  supported for trusted/internal networks.

Then, using any official `p4` client:

```sh
p4 -p localhost:1666 info
p4 -p localhost:1666 depots
p4 -p localhost:1666 client -o testws
```

### Checking a backup bundle

Create a checkpoint (`fcc -u admin admin checkpoint`) and build the bundle with
`scripts/backup-server.sh`. Before replacing a live root, check the bundle:

```sh
scripts/verify-backup.sh /path/to/bundle
```

The verifier reads only the bundle. It checks that `metadata.db` is readable,
that every database-referenced blob is present under `blobs/` with its recorded
size and digest, that `blobs.manifest` agrees, and that private files are
owner-only. It prints a short summary on success; on failure it lists each
missing, corrupt or exposed entry and exits nonzero. Use `--quiet` when only the
exit status matters. After restoring a verified bundle and starting the server,
run `fcc admin verifyblobs`. The full stop/verify/restore/rollback procedure is
[`docs/restore-runbook.md`](../docs/restore-runbook.md); a planned binary or
configuration upgrade uses
[`docs/upgrade-rollback.md`](../docs/upgrade-rollback.md). Counter and log
controls are listed in [`docs/observability.md`](../docs/observability.md).

`fcc admin sysinfo` prints the build version, server root, transport, replica
mode, uptime, state counts and the admission counters. It is super-only and
never includes passwords, tickets or key material.

## Why "ForceCraft"

A nod to the version-control lineage ("force") and the ArtCraft application
suite, built on Rust.

## License

AGPL-3.0-only (see [LICENSE](../LICENSE) and
[`docs/licensing.md`](../docs/licensing.md)).
