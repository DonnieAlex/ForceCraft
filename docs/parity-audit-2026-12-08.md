# Parity audit — 2026-12-08

Status: completed audit of the shipped 0.2.0 tree against the installed reference
client/server. Findings are filed as P0 (severe compatibility gaps) and P1
(missing features); this page is the durable index.

## Reference and subject

| Item | Value |
|---|---|
| Reference server | `p4d` `P4D/LINUX26X86_64/2025.2/2882317` (2026/01/27), SHA-256 `00910c3e0147da1bf606eaa8518c86ca7b1a4d51d10ceb03bce4a89b665e5d9f` |
| Reference client | `p4` `P4/LINUX26X86_64/2025.2/2882317`, SHA-256 `41b2d2f9fa41b2e2775471103270c59d0b098504d52abf3e3e0ce6171ecdc877` |
| Subject | ForceCraft 0.2.0, `master` `cfcef4a` |
| Workspace suite | 1076 tests: server 577 (574 unit + 3 replication integration), client 129, GUI 370 |
| Recorded matrices | client 69/69 and server 81/81 (default and store+lazy); commands 42/42; authorization 70/70; daemons and topology pass |

## Method

1. **REA static evidence.** Opened the reference `p4d` with `open_binary`
   (`format: elf`, `x86_64`) and used `binary_overview` (56,294 procedures,
   48,524 defined strings) plus `search_strings` for the `user-*` protocol
   inventory (111 names). This is shipped-artifact evidence; it does not
   establish execution.
2. **Black-box surface diff.** Started fresh reference and ForceCraft servers on
   loopback and captured `p4 help commands`, `p4 help administration`,
   `p4 help dvcs`, `p4 help <command>` for all 99 client commands, `p4 -h`,
   `p4d -h`, and the equivalent `fcc help`/`-h` output. Command acceptance was
   probed on both servers rather than inferred from help text.
3. **Differential fixture.** The same add/submit/sync/print sequence ran against
   both servers for filetype behaviour (`+k`, `+x`, `+S`, auto-detection) and
   for print/history.
4. **Review carry-over.** The independent batch-2 code/security review findings
   that remain open are listed here as well, so they are not lost.

Reproduction artifacts were disposable and are not committed; the commands are
quoted in each issue.

## P0 — severe gaps and differences

| Issue | Gap | Observed |
|---|---|---|
| #506 | Server CLI ignores every `p4d` option and silently starts on defaults; `-jc/-jj/-jd` start a server instead of checkpointing | `forcecraft -r R -p P` listens on `127.0.0.1:1666` and `root /tmp/forcecraft-root` |
| #507 | Filetype semantics incomplete | `text+k` leaves `$Id$` unexpanded; `text+x` syncs mode 444 instead of 555; executable add auto-detects as `text`, not `text+x` |
| #508 | Client machine-readable/global options missing | `-Mj`, `-G`, `-z`, `-s`, `-I`, `-x`, `-b` all rejected as unknown global options |

## P1 — missing features

| Issue | Gap |
|---|---|
| #509 | Client utility commands `aliases`, `ignores`, `set`, `tickets` |
| #510 | 31 administrative/observability commands (`journals`, `log*`, `dbverify`, `dbschema`, `obliterate`, `renameclient/user`, `failover/failback`, `topology`, `ldap*`, `storage`, `zip/unzip`, …) |
| #511 | Case-insensitive server mode (`p4d -C1`) |
| #512 | Server-served `p4 help <topic>` text; `fcc help commands` has no such topic |
| #513 | Client identity/locale/retry/scripting options `-C/-Q`, `-H`, `-L`, `-r`, `--script` |
| #514 | Per-command option surface: 86 of 99 command help pages differ; several are functional (`print --offset/--size`, `fstat -T`, `sync -p`, `submit -r`, `reconcile -n/-w`, `stream --obliterate`) |
| #515 | DVCS packaging/remote commands `remote`, `remotes`, `zip`, `unzip` (related: #476) |

## Review carry-over

| Issue | Item |
|---|---|
| #516 | Forwarded replica frames can be replayed within the 300 s window; needs a persisted counter/nonce |
| #517 | `getrandom` failure falls back to predictable token material; must fail closed |
| #518 | Forwarding opens one commit connection per command; add a pool/rate limit |

The review's critical findings were fixed before this audit: replica forwarding
now authenticates the end user before relaying, MFA challenges are bound to the
password account, and `+l` survives type-change requests and submit. Shelf
visibility, reshelve/unshelve targets, the `property -l` classifier, qualified
`sync #rev`, move-without-open, `sync -n` resolve side effects and lock-recovery
TOCTOU were fixed in the second pass.

## What matches

- 95 of 99 `p4 help commands` entries have a ForceCraft command (the four gaps
  are #509); `help` and `trust` are handled outside the generic command map.
- Core read/write, shelving, locking, resolve, streams, specs, jobs, labels,
  branches, typemap, triggers, configure, depots, users/groups and the admin
  subset (`checkpoint`, `journal`, `sysinfo`, `resource-monitor`, `dbstat`,
  `verify`, `archive`, `restore`, `gcblobs`) are implemented and covered by the
  recorded matrices.
- `p4 info` and `p4 configure show` match the reference fields (apart from the
  intentional product/version identity).
- The clean-room boundary is unchanged: no vendor code, text or assets were
  used; command/flag names are compatibility surfaces only.

## Limits

- The audit is Linux x86_64 and loopback only; TLS, proxy, broker and multi-host
  paths were not re-audited here.
- Help-text parsing establishes documented surface, not every undocumented
  behaviour; the per-command issue (#514) calls for acceptance-based checks.
- GUI feature parity is tracked separately in
  [`gui-parity-roadmap.md`](gui-parity-roadmap.md); this audit focused on the
  client/server command and option surface.
- REA static analysis of a 26 MB `.text` does not prove execution; runtime
  observations come from the black-box runs above.
