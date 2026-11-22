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

- [x] `build.yaml`: Rocky 9 → Rocky 8 → Ubuntu 26.04 → Ubuntu 24.04 → agnostic tarball, then Windows (no macOS)
- [x] CI on every commit to the default branch (`master`)
