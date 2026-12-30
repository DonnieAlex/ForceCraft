<p align="center">
  <img src="assets/logo/forcecraft-banner.svg" alt="ForceCraft — version control, forged" width="800">
</p>

# ForceCraft

Experimental clean-room tooling for a subset of the p4 wire protocol, in Rust.

> **Testing only — not for production or important data.** This codebase is
> maintained primarily for testing, compatibility probing and evaluation. Do
> not deploy it as a system of record, do not put important or irreplaceable
> data in it, and do not rely on it for durability, security or availability.
> Every release tag is a test build; the features below are narrow, partially
> tested paths with known and unknown gaps. Nothing here is a production
> readiness claim.

The `0.2.x` tags are rolling test builds. Both the Linux x86_64 tarball and
the Windows x86_64 zip are flat test archives carrying the same five
executables (`forcecraft`/`forcecraft.exe`, proxy, broker, `fcc`, GUI), the
SBOM and notice set, plus exactly two platform-specific installers (server and
clients), docs and, on Linux, the original `forcecraft.svg` icon (17 entries
each). The Linux client installer writes `Icon=forcecraft` and installs the icon
into the user's icon directory. Both archives ship [`USER-GUIDE.md`](USER-GUIDE.md)
with client installer steps, GUI/CLI state locations and thorough cleanup
instructions for a fresh start or machine disposal.

| Directory | Contents |
|---|---|
| [`Server/`](Server/) | Partial server-side wire protocol, storage, history, streams, authentication, TLS and replication code, exercised in narrow local tests. |
| [`Client/`](Client/) | `fcc`, a clean-room command-line client for the subset of commands covered by local tests. |
| [`Gui/`](Gui/) | `forcecraft-gui`, an egui desktop client built on the same client core; many desktop surfaces remain partial or disabled. |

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

Linux x86_64 is the main local test platform. A separate
`forcecraft-windows-x86_64.zip` is built from source on `windows-latest` with
all five PE x86_64 executables, two installer scripts (server and clients),
SBOM and notices; its
checksum is checksum-only, the `forcecraft.exe`/`fcc.exe` service path and
user-installer flow are live-smoke tested, and the proxy/broker/GUI binaries
are PE-checked and string-scanned without Windows runtime verification.
Windows desktop associations and single-instance listener remain unsupported.
macOS is not supported. Platform scope is recorded in
[decision 0007](docs/decisions/0007-macos-support.md) and
[OS integration](docs/os-integration.md). No platform is certified for
production use.

Only point the server at a disposable test directory. Run it in one terminal:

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

`fcc -V` prints the client's product version (0.2.0); published packages carry
rolling 0.2.x test-build tags.

Documentation:

- [Server README](Server/README.md) — protocol, features, TLS, replication.
- [Server storage, locking and typemap roadmap](docs/server-usability-roadmap.md) — scale, large-asset, typemap UI and locking plan.
- [Repository and DVCS command surface](docs/dvcs-surface.md) — supported repo/graph commands and the explicit unsupported operations.
- [Server proxy](Server/SERVER_PROXY.md) — `forcecraft-proxy` cache, TLS, monitoring.
- [Server broker](Server/SERVER_BROKER.md) — `forcecraft-broker` policies, filters, redirection.
- [Installation guide](Server/INSTALLATION_INSTRUCTIONS.md) — installer notes
  for disposable test hosts, first super user, users, protections and proxy
  notes, plus the Windows server+CLI test archive and service checklist; not
  production hardening advice.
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
- [Cross-machine test](docs/CROSS_MACHINE_TEST.md) — one scripted two-client
  path on disposable hosts; not a broad interoperability claim.
- [PARITY.md](PARITY.md) — a small scripted compatibility matrix. Passing its
  scripted cases does not imply broad protocol, GUI or operational parity; no
  percentage or completion claim should be inferred from it.
- [Server PLAN](Server/PLAN.md) — historical parity roadmap; see the status
  banner for the current documents.
- [docs/agent-status.md](docs/agent-status.md) — historical engineering log,
  not current status.
- [SECURITY.md](SECURITY.md) — supported versions, private vulnerability
  reporting and scope.

## Interchangeability with `p4`

Some commands and settings spellings are accepted by both clients in the local
scripted matrices; behaviour outside those cases is unverified and should not
be assumed identical:

- **Commands** — in narrow scripted checks, `p4 info` and `fcc info` return
  equivalent core fields; broader command-for-command equivalence is unverified.
- **Environment** — a subset of `P4*` variables also accepts an `FCC*` spelling
  (`P4USER`/`FCCUSER`, `P4PORT`/`FCCPORT`, `P4CLIENT`/`FCCCLIENT`,
  `P4PASSWD`/`FCCPASSWD`, `P4TICKETS`/`FCCTICKETS`, `P4CONFIG`/`FCCCONFIG`,
  `P4ENVIRO`/`FCCENVIRO`, `P4TARGET`/`FCCTARGET`, `P4PCACHE`/`FCCPCACHE`, ...).
  The `FCC*` form wins when both are set; behaviour for other variables is not
  guaranteed.
- **Settings files** — `.p4config` / `P4ENVIRO` files accept `FCC*` keys in the
  tested paths; `.fccconfig` is discovered alongside `.p4config`.
- **Companion daemons** — `forcecraft-proxy` and `forcecraft-broker` resolve a
  subset of `P4*` settings the same way, and trigger/filter child processes
  receive both spellings (`P4BROKER_PROG` and `FCCBROKER_PROG`, `P4USER` and
  `FCCUSER`, ...). A few legacy `P4P*` names are accepted for compatibility;
  this is not a drop-in guarantee.

## Optional hosted search and review (experimental)

The server contains bounded, opt-in local state for a hosted search index and
change reviews (`FORCECRAFT_SEARCH_INDEX=1`, `FORCECRAFT_REVIEW_SERVICE=1`).
Both are off by default, store files only inside the configured server root,
contact no external host, and have been exercised only in narrow local
loopback tests. Hosted desktop controls stay disabled by default. These are
experimental building blocks, not a production search or review service; see
[decision 0003](docs/decisions/0003-search-review-boundary.md) and
[hosted operations](docs/hosted-search-operations.md).

## Clean-room

No proprietary source was decompiled or copied. The protocol implementation and
both programs were written from black-box observation of traffic between the
reference `p4` client and a running server, plus public documentation. The
`p4` command names and field names are used only for short wire compatibility
tokens; the server and client never require or bundle reference software code.

Help text, form headers, documentation, UI prose and visual assets are original
ForceCraft work. Perforce, P4, P4V and Helix are trademarks of Perforce
Software, Inc.; this project is not affiliated with or endorsed by Perforce.
See [`NOTICE`](NOTICE), [`docs/clean-room.md`](docs/clean-room.md),
[`docs/agents/original-prose.md`](docs/agents/original-prose.md) and
[`ASSETS.md`](ASSETS.md).

## License

GNU Affero General Public License, version 3 only (AGPL-3.0-only). See
[LICENSE](LICENSE) and [docs/licensing.md](docs/licensing.md) for what that
means for distributed builds and for modified network services. The licence
choice does not imply that this test-stage code is fit for production use.
