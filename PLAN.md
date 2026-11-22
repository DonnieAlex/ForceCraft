# ForceCraft — Parity Plan

Reimplement the version-control server, feature-complete against the official
`p4` client. Clean-room: black-box protocol observation, with decompilation
used only to confirm understanding — never to copy code.

## Principles

- **Wire-protocol parity is the target.** The `p4` client must be able to do
  everything it can do against the reference server.
- **On-disk storage is ForceCraft's own design** (durability matters; the byte
  layout does not have to match).
- **Linux first, then Windows. No macOS.**
- Each feature: implement, verify against the `p4` client, commit, push.

## Phase 0 — Foundation (DONE)

- [x] Wire framing: checksum + little-endian length + key/value records
- [x] Connection handshake (`protocol`, `user-discover`)
- [x] `p4 info`
- [x] `p4 depots`
- [x] `p4 client -o` and `p4 client -i` (in-memory client store)

## Phase 1 — Read commands

- [ ] `p4 files`, `p4 fstat`, `p4 filelog`
- [ ] `p4 print`, `p4 annotate`, `p4 diff`, `p4 diff2`
- [ ] `p4 changes`, `p4 change -o`/`-i`, `p4 describe`
- [ ] `p4 opened`, `p4 have`, `p4 where`
- [ ] `p4 users`, `p4 user -o`/`-i`, `p4 groups`, `p4 group -o`/`-i`
- [ ] `p4 counters`, `p4 counter`, `p4 dirs`, `p4 sizes`
- [ ] `p4 labels`, `p4 label`, `p4 branches`, `p4 branch`

## Phase 2 — Workspace lifecycle (write commands)

- [ ] `p4 add`, `p4 edit`, `p4 delete`, `p4 revert`
- [ ] `p4 submit` (the core write path), `p4 reopen`
- [ ] `p4 sync`, `p4 flush` (file transfer, compression, delta)
- [ ] `p4 resolve`, `p4 integrate`, `p4 copy`, `p4 merge`
- [ ] `p4 lock`, `p4 unlock`
- [ ] `p4 shelve`, `p4 unshelve`

## Phase 3 — Authentication & security

- [ ] `p4 login`, `p4 logout`, `p4 passwd`, `p4 login -s`
- [ ] Ticket sessions; security levels 0–4
- [ ] `p4 protects`, `p4 protect -o`/`-i`
- [ ] `p4 triggers`, `p4 spec`, `p4 typemap`

## Phase 4 — Branching, labels, jobs

- [ ] `p4 integrate`/`copy`/`merge` refinements, `p4 branch`, `p4 branches`
- [ ] `p4 label`, `p4 labelsync`, `p4 tag`
- [ ] `p4 jobs`, `p4 job`, `p4 fix`, `p4 fixes`

## Phase 5 — Streams & graph

- [ ] `p4 stream`, `p4 streams`, `p4 switch`
- [ ] Graph depot (git-compatible)

## Phase 6 — Durability, admin, scale

- [ ] B-tree database + journal (on-disk persistence), checkpoint/recovery
- [ ] `p4 verify`, `p4 dbstat`, `p4 admin`, `p4 configure`, `p4 monitor`
- [ ] `p4 pull`/`push`/`journalcopy` (replication), edge servers

## Packaging & CI

- [ ] `build.yaml`: Rocky 9 → Rocky 8 → Ubuntu 26.04 → Ubuntu 24.04 → agnostic tarball, then Windows
- [ ] CI on every commit to the default branch (`master`)
