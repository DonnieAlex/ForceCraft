# ForceCraft — Parity Plan

> **Status: historical roadmap.** The phase checkboxes and "IN PROGRESS" labels
> below are the original planning record; they were not maintained after the
> work landed. An unchecked item does not mean the feature is missing. For the
> current release status and measured results use the root
> [`README.md`](../README.md), [`PARITY.md`](../PARITY.md),
> [`Server/PARITY.md`](PARITY.md), [`Client/PARITY.md`](../Client/PARITY.md) and
> [`docs/gui-parity/README.md`](../docs/gui-parity/README.md). Release 0.2.0 is
> the first public release; Linux x86_64 remains the only platform with the
> desktop GUI and platform-integration artifact, the Windows server+CLI+installer
> archive `forcecraft-windows-x86_64.zip` is published alongside the Linux
> tarball and live-smoked from its unpacked files in CI, Windows has no GUI or
> desktop association, and macOS is unsupported.

Reimplement the version-control server, feature-complete against the official
`p4` client. Clean-room: black-box protocol observation, with decompilation
used only to confirm understanding — never to copy code.

## Principles

- **Wire-protocol parity is the target.** The `p4` client must be able to do
  everything it can do against the reference server.
- **On-disk storage is ForceCraft's own design** (durability matters; the byte
  layout does not have to match). Currently SQLite metadata (`metadata.db`) +
  content-addressed blobs, with legacy `state.json` as migration input.
- **Linux first, then Windows. No macOS.**
- Each feature: implement, verify against the `p4` client, commit, push, update README.

## Phase 0 — Foundation (DONE)

- [x] Wire framing: checksum + little-endian length + key/value records
- [x] TLS transport for `ssl:host:port` clients (TLS 1.2, PEM cert/key) and replication peers
- [x] Connection handshake (`protocol`, `user-discover`)
- [x] `p4 info`, `p4 depots`
- [x] `p4 client -o` / `-i` / `-d`, `p4 clients`
- [x] Client `View:` mapping and stream-generated views
- [x] Multi-revision file history

## Phase 1 — Read commands (DONE)

- [x] `p4 files` (`-e`/`-m`/`@label`), `p4 fstat`, `p4 filelog` (`-m`), `p4 annotate`
- [x] `p4 print` (`@label`, `-q`, `-a`, `-T`), `p4 diff` (`-du`), `p4 diff2` (`#rev`)
- [x] `p4 changes` (submitted/pending/shelved, file filters, `-l`/`-m`/`-c`/`-u`)
- [x] `p4 change -o` / `-i` / `-d`, `p4 describe` (`-du`/`-ds`)
- [x] `p4 opened` (`-a`/`-c`/`-C`), `p4 have`, `p4 where`
- [x] `p4 users`, `p4 user -o` / `-i` / `-d`
- [x] `p4 groups`, `p4 group -o` / `-i` / `-d` (nested subgroups)
- [x] `p4 counters`, `p4 counter`, `p4 keys`, `p4 key`, `p4 dirs`, `p4 sizes` (`-s`), `p4 cstat`
- [x] `p4 labels`, `p4 label -o` / `-i` / `-d`, `p4 labelsync` (revisioned), `p4 tag`
- [x] `p4 jobs` (`-e`/`-l`/`-m`), `p4 job -o` / `-i` / `-d`, `p4 fix` (`-d`), `p4 fixes`
- [x] `p4 branches`, `p4 branch -o` / `-i` / `-d`
- [x] `p4 streams`, `p4 streamlog`, `p4 stream -o` / `-i` / `-d`
- [x] `p4 protect -o` / `-i`, `p4 protects` (write/read enforcement)
- [x] `p4 configure show` / `set` / `unset` (incl. `security`)
- [x] `p4 typemap -o` / `-i` (applied on add), `p4 triggers -o` / `-i`
- [x] `p4 spec -o <type>` field definitions
- [x] `p4 property -a` / `-d` / `-l`, `p4 attribute -n` (`fstat -Oa`, `print -T`)
- [x] `p4 verify` (archive digests), `p4 dbstat -a`, `p4 monitor show` / `clear`
- [x] `p4 admin checkpoint` / `journal` / `stop`
- [x] `p4 resolved`, `p4 integrated`, `p4 review` / `p4 reviews` (listing), `p4 login2`
- [x] `p4 logger`, `p4 streamspec`, `p4 list` (usage/default responses)

## Phase 2 — Workspace lifecycle (DONE)

- [x] `p4 add` (multiple files, `-t`/`-n`), `p4 edit`/`open`/`delete` (`-n`)
- [x] `p4 move`, `p4 undo` (submit applies the restored content), `p4 reopen` (`-t`)
- [x] `p4 revert` (`-k`/`-n`), `p4 status`, `p4 reconcile` (`-n`), `p4 clean` (`-n`)
- [x] `p4 submit` (file subsets, `-c`, `-r`, depot archive + change/rev records)
- [x] `p4 sync` (patterns, `@label`, `-f`/`-n`/`-k`/`-q`, per-client have state)
- [x] `p4 flush`
- [x] `p4 lock`, `p4 unlock` (lock state shown in `opened`)

## Phase 3 — Authentication & security (DONE)

- [x] `p4 login`, `p4 logout`, `p4 passwd`
- [x] Ticket storage and `security=2..4` challenge
- [x] Protections write/read enforcement, host-aware rules, nested groups
- [x] Super-user authorization for administrative commands
- [x] Validated ticket challenge responses, frame-size cap, safe path handling
- [x] `0600` state/archive permissions, quoted trigger substitutions
- [x] Trigger execution (`change-submit` / `change-content` / `change-commit`)
- [x] `p4 pull` / `p4 push` state replication and `FORCECRAFT_MASTER` / `FORCECRAFT_EDGE`
- [x] Multi-server specs (`p4 server`, `p4 servers`)

## Phase 4 — Branching, labels, jobs (DONE)

- [x] `p4 branch`, `p4 branches`, `p4 integrate` / `copy` / `merge` / `resolve`
- [x] `p4 label`, `p4 labels`, `p4 labelsync`, `p4 tag`, `@label` sync/files/print
- [x] `p4 jobs`, `p4 job`, `p4 fix`, `p4 fixes`
- [x] `p4 shelve` / `p4 unshelve` / `p4 reshelve`
- [x] `p4 unsubmit` (`server.allowrewrite=1`), `p4 resubmit`

## Phase 5 — Streams & graph (DONE)

- [x] `p4 stream -o` / `-i` / `-d`, `p4 streams`, `p4 streamlog`
- [x] `p4 switch`, `p4 istat`
- [x] Stream `share` / `import` / `exclude` views
- [x] `p4 populate`, `p4 prune`
- [x] Graph depot specs, `p4 repo -o` / `-i` / `-d`, `p4 repos`, bare Git storage
- [x] `p4 graph log` / `rev-list` / `cat-file`

## Phase 6 — Durability, admin, scale (DONE)

- [x] On-disk persistence (JSON + archive files), reload on startup
- [x] Checkpoints/journals, `p4 admin`
- [x] `p4 verify`, `p4 dbstat`, `p4 monitor`
- [x] Archive depots: `p4 archive -D`, `p4 restore -D`, non-empty depot guards
- [x] State replication between ForceCraft servers (`pull` / `push`)

## Packaging & CI (DONE)

- [x] `build.yaml`: Rocky Linux 9 container → one portable tarball; scheduled Tuesday/Thursday and manual dispatch publish a release
- [x] CI on the Tuesday/Thursday schedule and on manual dispatch (`master`)

---

## Companion daemons — reference proxy and broker (IN PROGRESS)

The reference release also ships two proxy executables. They are **not servers**:
each listens for `p4` protocol connections and opens one upstream connection to a
real server. ForceCraft should implement them as separate binaries in this
repository, sharing one relay/framing module with the server so protocol
behavior cannot drift.

Reference behavior comes from the 2025.2 binaries' embedded help text, sample
configuration, and error strings, plus black-box testing against the official
`p4` client. No proprietary source is used.

Implementation note: expose the framing code from `src/protocol.rs` through a
small library target (`src/lib.rs`) before starting 7.0, then add
`src/bin/forcecraft-proxy.rs` and `src/bin/forcecraft-broker.rs`. The existing
server binary and its on-disk format stay unchanged.

### When to start

| Work | Earliest start | Hard dependency |
|---|---|---|
| Phase 7.0 — transparent relay (proxy skeleton) | **Now**, after Phase 6 | `protocol.rs` framing; no server-state changes |
| Phase 7.1 — file cache | After 7.0 passes pass-through tests | Stable `sync` / `print` / `submit` transfers |
| Phase 7.2 — cache coordination | After 7.1 | Multi-client stress harness |
| Phase 7.3–7.4 — operations, TLS, monitoring | In parallel with 7.2 | 7.0 |
| Phase 8.0–8.1 — broker config + policy engine | After 7.0 is merged | Shared relay, command parser, ticket pass-through |
| Phase 8.2 — replica redirection | After 8.1 **and** replica/edge semantics are settled | `FORCECRAFT_MASTER` / `FORCECRAFT_EDGE`, server specs |
| Phase 8.3–8.5 — filters, triggers, routing modes | After 8.1 | Sandboxed process execution, auth |
| Phase 9 — integrated topologies + shipping | After 7.6 and 8.7 | Both binaries and existing CI |

**Recommendation: build the proxy first, then the broker.** The proxy is a mostly
opaque byte relay plus a cache; it can be developed and tested against an
official `p4d` without changing ForceCraft's server. `p4broker` is a superset of
that relay with command inspection, policy, and routing, so starting it earlier
would duplicate the relay and make both harder to test.

Do **not** start `p4broker` redirection/filter work before the relay and
authentication paths are stable: a broker that mishandles tickets or replays a
request to the wrong server is worse than no broker.

### Implementation status — 2026-11-23

- [x] Shared `lib.rs` + `relay.rs`; server, proxy, and broker use one framing implementation
- [x] `forcecraft-proxy` binary: listener, upstream relay, `-p`/`-t`, `P4PORT`/`P4TARGET`, `P4POPTIONS`
- [x] Digest-addressed file cache (`-r`/`P4PCACHE`, `-R`/`P4PROOT`, `-e`, `P4PFSIZE`)
- [x] Cache hits served locally as `client-WriteFile` bodies with the server's original `client-CloseFile`; atomic writes, size policy, purge
- [x] Cache fault coordination (single-flight per digest), `-S`
- [x] `-d`, `-f`, `-i`, `-q`, `-V`, `-v`, `-L`, `-l`, `-mN`, `-xD`
- [x] Inbound and outbound TLS, `-Gc`/`-Gf`, CA and insecure modes
- [x] Tested in front of ForceCraft and official `p4d` 2025.2 (`info`, submit, sync, cache hit)
- [x] `forcecraft-broker` binary: config parser, target/listen/altservers, command rules
- [x] Actions `pass`/`reject`/`redirect`/`filter`, conditions, first-match precedence
- [x] Selective/pedantic redirection, random destination, per-command upstream handshake
- [x] Filter JSON protocol with argument rewrite, timeout, concurrent stdout/stderr drain
- [x] Broker TLS, logging/audit, config validation, sample `-C`
- [x] Tested against ForceCraft and official `p4d` (pass, reject, redirect, filter, maintenance mode)
- [x] Documentation: `SERVER_PROXY.md`, `SERVER_BROKER.md`
- [x] CI packaging includes `forcecraft-proxy` and `forcecraft-broker`
- [ ] Broker triggers (`trapProg`), DCS/`p4zk`, hot reload
- [ ] Broker-side `service-user`/`checkauth`/`ticket-file` enforcement
- [ ] Transport compression, full `-l`/`-m` admin protocol, cache size eviction
- [ ] Automated end-to-end tests in CI; integrated topology tests

### Phase 7 — reference proxy parity (IN PROGRESS)

Deliverable: `forcecraft-proxy`, installable/aliasable as the reference proxy command. It must work in
front of any reference software-compatible server, including the official `p4d`, so it can
be validated independently of ForceCraft.

**7.0 — Relay foundation**

> **Status (2026-11-23):** the core proxy is implemented in `Server/src/proxy.rs`,
> `cache.rs`, and `relay.rs`, documented in [SERVER_PROXY.md](SERVER_PROXY.md),
> and verified against official `p4d` 2025.2. Implemented: relay, flags and
> `P4*`/`FCC*` environment, raw-DEFLATE client compression, opt-in upstream
> recompression, digest cache with size eviction and server-size validation,
> single-flight faults, `lbr.proxy.case`, purge, cache-on-submit for raw
> representations, monitor queries, TLS, `-Gc`/`-Gf`, and serverID
> display/set. Remaining: upstream compression is opt-in until the server
> speaks `compress1`; cache-on-submit cannot synthesize `p4d`'s framed
> representation; monitor snapshots are not an official `pdb.monitor`
> database.

- [ ] Accept `p4` client connections on `-p` / `$P4PORT` and connect upstream to `-t` / `$P4TARGET` (default `reference:1666`)
- [ ] Opaque frame relay for handshake, commands, progress, file content, and `release`; preserve message boundaries and ordering
- [ ] Correct half-close/error propagation: client abort, upstream close, `Connect to server failed; check $P4PORT.`
- [ ] Forward negotiated protocol level, compression, and authentication/tickets without minting credentials
- [ ] `-d` daemon, `-f` single-threaded, `-i` inetd (socket on stdin/stdout), `-q` quiet startup
- [ ] `-V` version, startup banner, `@(#)ForceCraft-Proxy/...`-style build identity
- [ ] `$P4POPTIONS` environment option string
- [ ] Configurable log/error output (`-L` / `$P4LOG`) and debug levels (`-v` / `$P4DEBUG`)

**7.1 — File cache**

- [ ] Cache directory selection: `-r` / `$P4PCACHE` for cached content, `-R` / `$P4PROOT` for the proxy database root (defaults to the cache directory)
- [ ] Content-addressed, sharded cache keyed by depot path/revision/digest, with temp-file + atomic rename
- [ ] Cache only files at or above `-e size`; honor `$P4PFSIZE` limits
- [ ] Serve cache hits without contacting the server when the client asks for an already-cached revision
- [ ] Populate the cache on `sync`/`print` and on submit where safe (`Cache-on-submit`, `ProxySubmitFile`)
- [ ] Cache invalidation when a revision's digest changes; never serve a stale or partially written blob
- [ ] `--cache-purge` and `proxy.clearcachethresh` (days; `0` disables); explain when purge is requested without a threshold
- [ ] `Proxy could not update its cache` / invalid-cache-directory diagnostics

**7.2 — Cache fault coordination**

- [ ] Single-flight a cache miss so concurrent clients wait for one upstream fetch
- [ ] Fault publish limits: `-S` disable coordination, `net.maxfaultpub` size cap
- [ ] Lock/ownership handling for crashed or stale fetch owners (`Locked Pid ... invalidating cache`)
- [ ] Case folding: `lbr.proxy.case` = 1 always-insensitive / 2 follow server / 3 always-sensitive
- [ ] Warn that changing case mode requires clearing the existing cache

**7.3 — Monitoring and operations**

- [ ] `-l` and `-l -s` in-flight request display/summary
- [ ] `-m1`..`-m3` connection detail
- [ ] `proxy.monitor.level` 0–3 and `proxy.monitor.interval`
- [ ] `lbr.stat.interval` file-status interval
- [ ] Upstream server identity/version reporting and `-xD [svrID]` display/set
- [ ] Graceful shutdown, daemon/service behavior, log rotation-friendly output

**7.4 — TLS and certificates**

- [ ] Forward TLS between client↔proxy and proxy↔server without breaking trust
- [ ] `-Gc` generate private key + certificate and exit
- [ ] `-Gf` display public-key fingerprint and exit
- [ ] SHA-256 self-signed certificate generation, matching 2025.2 behavior
- [ ] Clear errors for certificate/trust mismatches; never silently downgrade

**7.5 — Compression and compatibility**

- [ ] Pass through client↔proxy compression
- [ ] `-c` disable proxy↔server recompression
- [ ] `-u service` proxy authorization user
- [ ] Validate against official `p4` + official `p4d`, and against `forcecraft`

**7.6 — Acceptance tests**

- [ ] `p4 info`, `depots`, `files`, `print`, `sync`, `submit`, `opened`, `changes`, `login/logout`
- [ ] Large-file sync through proxy with cache cold/warm
- [ ] Concurrent identical syncs (single upstream fetch)
- [ ] Interrupted transfer leaves no corrupt cache entry
- [ ] Cache purge, size threshold, case-folding, and monitoring modes
- [ ] Proxy restart reuses cache and preserves correctness

### Phase 8 — `p4broker` (reference broker) parity (IN PROGRESS)

Deliverable: `forcecraft-broker` (installable/aliasable as `p4broker`). It listens
on its own port and forwards to `target`, applying per-command policy. Default
behavior with no rules is transparent pass-through.

> **Status (2026-11-23):** implemented in `Server/src/broker.rs` and documented
> in [SERVER_BROKER.md](SERVER_BROKER.md), verified with official `p4`/`p4d` and
> `fcc`. Implemented: config grammar/validation, command policy engine, pass/
> reject/respond/redirect/filter actions, reference line-oriented trigger
> programs with exact diagnostics and sandboxing, JSON filters as
> `filter-json`, redirect (selective/pedantic), per-command checkauth with
> maxPerm, service-user/ticket-file authentication, audit logging, and TLS.
> Remaining: REWRITE/ROUTE trigger responses, DCS/`p4zk`, hot reload, and
> transport compression.

**8.0 — Configuration and lifecycle**

- [ ] `-c <file>` load config; `-C` print a sample configuration; `-h`; `-V`
- [ ] `-d` daemon, `-f` single-threaded, `-q` quiet
- [ ] `$P4BROKEROPTIONS` option string
- [ ] Config grammar: comments, quoted strings, `;` terminators, nested `altserver`/`command` blocks
- [ ] Required settings and diagnostics: `listen`, `target`, `directory`, `logfile`, `debug-level`, `admin-name`, `admin-phone`, `admin-email`, `server.id`
- [ ] `compress`, `service-user`, `ticket-file`, `redirection`, `checkauth`
- [ ] Validate `target`/`listen` are distinct, altserver names are unique, `random` is reserved
- [ ] Target server version check (`server too old for this broker`)
- [ ] Reject an upstream peer that is not a reference server (`partner ... is not a reference software Server`)
- [ ] Startup banner: broker serverID, version, encryption, listen address, certificate expiry

**8.1 — Command policy engine**

- [ ] Parse client command name, flags, and arguments from the protocol stream
- [ ] Match `command: <regex>` rules, including exact-match anchoring (`^...$`)
- [ ] Conditions: `flags`, `args`, `user`, `workspace`, `prog`, `version`
- [ ] Actions: `pass`, `reject`, `redirect`, `filter`
- [ ] `reject` with `message`
- [ ] `redirect` to a named `altserver` or `random`
- [ ] `filter` via `execute = <path>` with a compatible request/response contract
- [ ] Deterministic rule precedence, verified against the reference broker
- [ ] Default allow-all when no rule matches; startup config dump at debug level
- [ ] Reject invalid destinations, unknown altservers, and malformed filter responses

**8.2 — Redirection and replicas**

- [ ] `altserver: <name> { target = ... }` definitions
- [ ] `redirection = selective | pedantic`
- [ ] Selective mode: allow per-command redirection on a connection until one command has executed against the master, then pin the rest of that connection to master
- [ ] `destination = random` selection
- [ ] Shared authentication across target/altservers (`P4AUTH`-style ticket validity)
- [ ] Clear errors when a redirect target is absent or not configured
- [ ] Guard against redirect loops (`too many redirections`) and refuse redirection when disabled
- [ ] Do not redirect state-changing commands to read-only replicas unless policy explicitly says so

**8.3 — Filters and trigger programs**

- [ ] External filter process lifecycle, timeouts, and exit-code handling
- [ ] Filter can rewrite arguments, choose a destination, or reject
- [ ] `Invalid response from broker trigger '%trapProg%'` and `Broker error executing` diagnostics
- [ ] Broker trigger programs with validated responses
- [ ] Sandboxed execution: explicit working directory, bounded environment, no shell injection
- [ ] Audit log of rejected/filtered/redirected commands (user, client, command, rule, reason)

**8.4 — Authentication and security**

- [ ] Ticket pass-through and `service-user` authentication to the target
- [ ] `checkauth = true|false` validation and broker-side authentication behavior
- [ ] Alternate `ticket-file`
- [ ] TLS `-Gc` / `-Gf` certificate handling, SHA-256 self-signed generation
- [ ] Do not leak upstream credentials or tickets into logs
- [ ] Fail closed on authentication errors (`Authentication at broker failed!`)

**8.5 — Advanced routing (optional / deferred)**

- [ ] DCS router mode with `p4zk` (explicitly optional; requires ZooKeeper integration)
- [ ] Router validation: missing `serverId`, `zk.host.port.pairs`, `p4.utils.dir`, `cluster.id`
- [ ] High-availability/failover integration beyond the existing `pull`/`push` model
- [ ] Hot configuration reload (only if reference behavior is verified)

**8.6 — Operations**

- [ ] Broker log with configurable debug levels
- [ ] Connection/command counters and active-connection visibility
- [ ] Graceful shutdown and daemon/service integration
- [ ] Configuration validation before accepting connections; refuse to start on fatal errors

**8.7 — Acceptance tests**

- [ ] No-rule config passes every command through with client-visible behavior identical to a direct connection
- [ ] Reject maintenance mode (`command: .*`) with configured message
- [ ] Allow `p4 opened -a` for one user, reject for everyone else
- [ ] Redirect read-only commands to a replica; writes still reach master
- [ ] Selective vs pedantic connection behavior
- [ ] Filter rewrites/denies a `p4 changes` request
- [ ] Ticket/login flow through broker with `service-user`
- [ ] Bad config, bad filter, dead altserver, and old target server produce actionable errors

### Phase 9 — Integrated topologies and shipping (PLANNED)

- [ ] Topology tests: `p4` → broker → `p4d`; `p4` → broker → replica; `p4` → proxy → server; `p4` → broker → proxy → server
- [ ] Failover/reconnect behavior when an upstream or altserver disappears
- [ ] End-to-end performance check: cache hit ratio, broker latency overhead
- [ ] Extend `build.yaml` to build and package both binaries on Linux and Windows
- [ ] Tarball layout and service files for server, proxy, and broker
- [ ] Document `P4PORT` / `P4TARGET` / `P4PCACHE` / `P4POPTIONS` / `P4BROKEROPTIONS` deployment patterns and sample configs
- [ ] README status matrix for server, proxy, and broker parity
