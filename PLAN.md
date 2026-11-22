# ForceCraft — Parity Plan

Reimplement the version-control server, feature-complete against the official
`p4` client. Clean-room: black-box protocol observation, with decompilation
used only to confirm understanding — never to copy code.

## Principles

- **Wire-protocol parity is the target.** The `p4` client must be able to do
  everything it can do against the reference server.
- **On-disk storage is ForceCraft's own design** (durability matters; the byte
  layout does not have to match). Currently JSON (`state.json`) + archives.
- **Linux first, then Windows. No macOS.**
- Each feature: implement, verify against the `p4` client, commit, push, update README.

## Phase 0 — Foundation (DONE)

- [x] Wire framing: checksum + little-endian length + key/value records
- [x] Connection handshake (`protocol`, `user-discover`)
- [x] `p4 info`, `p4 depots`
- [x] `p4 client -o` / `-i`
- [x] Multi-revision file history

## Phase 1 — Read commands (DONE)

- [x] `p4 files`, `p4 fstat`, `p4 filelog`, `p4 annotate`, `p4 print`, `p4 diff`
- [x] `p4 changes`, `p4 change -o`, `p4 describe`
- [x] `p4 opened`, `p4 have`, `p4 where`
- [x] `p4 users`, `p4 user`, `p4 groups`, `p4 group`
- [x] `p4 counters`, `p4 counter`, `p4 dirs`, `p4 sizes`
- [x] `p4 labels`, `p4 label`, `p4 branches`, `p4 branch`
- [x] `p4 jobs`, `p4 job`, `p4 fix`, `p4 fixes`, `p4 protects`, `p4 protect`
- [x] `p4 typemap`, `p4 triggers`, `p4 spec`
- [x] `p4 diff2`

## Phase 2 — Workspace lifecycle (DONE)

- [x] `p4 add`, `p4 edit`, `p4 delete`, `p4 move`, `p4 revert`, `p4 reopen`
- [x] `p4 submit` (multi-revision, depot archive, `-c`, file subsets)
- [x] `p4 sync` (patterns/`-f`/`-n`/`-q`, per-client have), `p4 flush`
- [x] `p4 status`, `p4 reconcile`
- [x] `p4 lock`, `p4 unlock`
- [x] `p4 integrate`, `p4 copy`, `p4 merge`, `p4 resolve`
- [x] `p4 shelve` / `p4 unshelve` / `p4 reshelve` (with pending changelists)

## Phase 3 — Authentication & security

- [x] `p4 login`, `p4 logout`, `p4 passwd`
- [x] `p4 protects`, `p4 protect`
- [x] `p4 triggers`, `p4 spec`, `p4 typemap`
- [x] Ticket challenge enforcement (`security >= 2`); levels 0–2
- [x] Security levels 2–4 ticket challenge
- [ ] Security levels 3–4 password-policy details (client sends only a hash)
- [ ] Review-daemon notifications (listing is implemented)
- [ ] Full `p4 undo` resolve/submit integration semantics
- [x] Protections write/read enforcement
- [x] Trigger execution (`change-submit`)
- [x] Server properties and per-file attributes
- [x] Archive depots, `p4 archive` / `p4 restore`

## Phase 4 — Branching, labels, jobs (DONE)

- [x] `p4 branch`, `p4 branches`, `p4 integrate` / `copy` / `merge`
- [x] `p4 label`, `p4 labels`, `p4 labelsync`, `p4 tag`
- [x] `p4 jobs`, `p4 job`, `p4 fix`, `p4 fixes`

## Phase 5 — Streams & graph

- [x] `p4 stream -o` / `-i` / `-d`, `p4 streams` (spec storage)
- [x] `p4 switch`, stream `share` views, client `View:` mapping
- [x] Stream `share`/`import`/`exclude` views, `p4 istat`, `p4 streamlog`
- [ ] Stream populate/prune/merge/copy-from semantics and graph views
- [x] Graph depot specs and repo specs/listings
- [ ] Git-compatible graph storage/mirroring and `p4 graph` operations

## Phase 6 — Durability, admin, scale

- [x] On-disk persistence (JSON + archive files), reload on startup
- [x] `p4 verify` (archive digests)
- [x] `p4 admin checkpoint` / `journal` / `stop`, `p4 configure show` / `set` / `unset`
- [x] `p4 dbstat -a`
- [x] `p4 monitor show` / `clear`
- [x] `p4 unsubmit` behind `server.allowrewrite=1`; `p4 resubmit` (`-l`/automatic)
- [x] Default non-replica responses for `pull` / `push` / `journalcopy` / `broker`
- [ ] Actual replication and edge servers

## Packaging & CI (DONE)

- [x] `build.yaml`: Rocky 9 → Rocky 8 → Ubuntu 26.04 → Ubuntu 24.04 → agnostic tarball, then Windows (no macOS)
- [x] CI on every commit to the default branch (`master`)
