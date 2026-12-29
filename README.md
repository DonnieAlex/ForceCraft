<p align="center">
  <img src="assets/logo/forcecraft-banner.svg" alt="ForceCraft — version control, forged" width="800">
</p>

# ForceCraft

Clean-room version-control tooling for the p4 wire protocol, in Rust.

**Release 0.2.0 is the first public release.** It ships the Linux x86_64
server, `fcc` command-line client and `forcecraft-gui` desktop client, plus a
Windows x86_64 archive (`forcecraft-windows-x86_64.zip`) with the server, CLI
client and service installer.

| Directory | Contents |
|---|---|
| [`Server/`](Server/) | The ForceCraft server: p4-compatible protocol, depots, history, streams, graph repos, authentication, TLS, replication. |
| [`Client/`](Client/) | `fcc`, a clean-room command-line client that speaks the wire protocol directly. |
| [`Gui/`](Gui/) | `forcecraft-gui`, an egui desktop client built on the same client core. |

All three are members of one Cargo workspace. The workspace's default members
are the server and client, so build the GUI explicitly or build every member:

```sh
cargo build --release --workspace
# target/release/forcecraft          server
# target/release/forcecraft-proxy     caching proxy
# target/release/forcecraft-broker   command broker
# target/release/fcc                 client
# target/release/forcecraft-gui      desktop client

# Server and client only (the workspace default):
cargo build --release
# GUI only:
cargo build --release -p forcecraft-gui
```

## Platform support

Linux x86_64 is the supported deployment target and the only platform with the
full desktop GUI and platform-integration artifact. The release also publishes
`forcecraft-windows-x86_64.zip` for Windows x86_64: the server
(`forcecraft.exe`), CLI client (`fcc.exe`), native service installer and
checklists, SBOM and notice set. The Windows archive is built, content-checked
and live-smoke tested from its unpacked files on `windows-latest` in CI; its
checksum is published without a detached signature. The Windows desktop GUI,
desktop associations and single-instance listener remain unsupported and are
not in the archive. macOS is not supported. The scope is recorded in
[decision 0007](docs/decisions/0007-macos-support.md). See
[OS integration and platform support](docs/os-integration.md) for the desktop
client's Open With, file-association and single-instance behaviour.

Run the server in one terminal:

```sh
mkdir -p /tmp/forcecraft
FORCECRAFT_PORT=1666 FORCECRAFT_ROOT=/tmp/forcecraft ./target/release/forcecraft
```

Talk to it from another terminal. The first `fcc` workspace command registers
the client spec automatically and maps `//depot/...` to the current directory:

```sh
echo "first change" > file.txt
target/release/fcc -p localhost:1666 -u alice -c myws info
target/release/fcc -p localhost:1666 -u alice -c myws add file.txt
target/release/fcc -p localhost:1666 -u alice -c myws submit -d "first change"
```

`fcc -V` prints the client version. The server, client and GUI all report the
same 0.2.0 release identity.

Documentation:

- [Server README](Server/README.md) — protocol, features, TLS, replication.
- [Server storage, locking and typemap roadmap](docs/server-usability-roadmap.md) — scale, large-asset, typemap UI and locking plan.
- [Repository and DVCS command surface](docs/dvcs-surface.md) — supported repo/graph commands and the explicit unsupported operations.
- [Server proxy](Server/SERVER_PROXY.md) — `forcecraft-proxy` cache, TLS, monitoring.
- [Server broker](Server/SERVER_BROKER.md) — `forcecraft-broker` policies, filters, redirection.
- [Installation guide](Server/INSTALLATION_INSTRUCTIONS.md) — the supported
  Linux systemd installer, production setup, first super user, users,
  protections, reverse proxy, and the published Windows server+CLI archive
  (`forcecraft-windows-x86_64.zip`) with its service installer and checklist;
  no Windows GUI or desktop association ships.
- [Fresh-server stream operator runbook](docs/streams-runbook.md) — create a
  stream depot, mainline and child, associate a workspace, set permissions,
  back up and upgrade a stream server, and recover from validation failures.
- [OS integration and platform support](docs/os-integration.md) — platform
  support, Open With, file associations, Show In and Unix single-instance
  focus.
- [Client README](Client/README.md) — `fcc` usage, trust, tickets, limitations.
- [Server restore runbook](docs/restore-runbook.md) — verify a bundle, restore,
  roll back and check the result.
- [Observability reference](docs/observability.md) — metadata, admission,
  proxy/cache and audit counters with their environment controls.
- [Server upgrade and rollback runbook](docs/upgrade-rollback.md) — back up,
  verify, replace binaries, upgrade replicas and roll back safely.
- [TLS, DNS and reverse-proxy cookbook](docs/tls-reverse-proxy.md) — local CA,
  TLS termination or SNI passthrough, trust and troubleshooting.
- [Certificate revocation decision](docs/decisions/0001-crl-ocsp.md) — local
  CRL only; no distribution-point fetch and no OCSP.
- [Cross-machine test](docs/CROSS_MACHINE_TEST.md) — install, connect two
  clients, populate a depot, and verify sync/submit end to end.
- [PARITY.md](PARITY.md) — current server 81/81 and client 69/69 parity results,
  with the historical runs labelled.
- [Server PLAN](Server/PLAN.md) — historical parity roadmap; see the status
  banner for the current documents.
- [docs/agent-status.md](docs/agent-status.md) — historical engineering log,
  not current status.
- [SECURITY.md](SECURITY.md) — supported versions, private vulnerability
  reporting and scope.

## Interchangeability with `p4`

The server accepts either client and treats them identically on the wire:

- **Commands** — `p4 info` and `fcc info` do the same thing; user-facing
  messages use the caller's own program name (`Unknown command. Try 'p4 help'`
  for `p4`, `'fcc help'` for `fcc`).
- **Environment** — every `P4*` variable has an interchangeable `FCC*` spelling
  (`P4USER`/`FCCUSER`, `P4PORT`/`FCCPORT`, `P4CLIENT`/`FCCCLIENT`,
  `P4PASSWD`/`FCCPASSWD`, `P4TICKETS`/`FCCTICKETS`, `P4CONFIG`/`FCCCONFIG`,
  `P4ENVIRO`/`FCCENVIRO`, `P4TARGET`/`FCCTARGET`, `P4PCACHE`/`FCCPCACHE`, ...).
  The `FCC*` form wins when both are set; `P4*` remains a fallback, so existing
  installations keep working untouched.
- **Settings files** — `.p4config` / `P4ENVIRO` files accept `FCC*` keys too;
  `.fccconfig` is discovered alongside `.p4config`.
- **Companion daemons** — `forcecraft-proxy` and `forcecraft-broker` resolve their
  `P4*` settings the same way, and trigger/filter child processes receive both
  spellings (`P4BROKER_PROG` and `FCCBROKER_PROG`, `P4USER` and `FCCUSER`, ...).
  The legacy `P4P*` proxy variable spellings (`P4PCACHE`, `P4PFSIZE`,
  `P4POPTIONS`, ...) remain accepted for drop-in compatibility; `FCCP*`/`FCC*`
  forms are preferred.

## Clean-room

No proprietary source was decompiled or copied. The protocol implementation and
both programs were written from black-box observation of traffic between the
reference `p4` client and a running server, plus public documentation. The
`p4` command names and field names are used only for wire compatibility; the
server and client never require or bundle reference software code.

Help text, form headers, documentation, UI prose and visual assets are original
ForceCraft work. Perforce, P4, P4V and Helix are trademarks of Perforce
Software, Inc.; this project is not affiliated with or endorsed by Perforce.
See [`NOTICE`](NOTICE), [`docs/clean-room.md`](docs/clean-room.md),
[`docs/agents/original-prose.md`](docs/agents/original-prose.md) and
[`ASSETS.md`](ASSETS.md).

## License

GNU Affero General Public License, version 3 only (AGPL-3.0-only). See
[LICENSE](LICENSE) and [docs/licensing.md](docs/licensing.md) for what that
means for distributed builds and for modified network services.
