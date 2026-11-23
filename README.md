<p align="center">
  <img src="assets/logo/forcecraft-banner.svg" alt="ForceCraft — version control, forged" width="800">
</p>

# ForceCraft

Clean-room version-control tooling for the p4 wire protocol, in Rust.

| Directory | Contents |
|---|---|
| [`Server/`](Server/) | The ForceCraft server: p4-compatible protocol, depots, history, streams, graph repos, authentication, TLS, replication. |
| [`Client/`](Client/) | `fcc`, a clean-room command-line client that speaks the wire protocol directly. |

Both are members of one Cargo workspace:

```sh
cargo build --release
# target/release/forcecraft          server
# target/release/forcecraft-p4p      caching proxy
# target/release/forcecraft-broker   command broker
# target/release/fcc                 client
```

Run the server:

```sh
FORCECRAFT_PORT=1666 FORCECRAFT_ROOT=/tmp/forcecraft ./target/release/forcecraft
```

Talk to it:

```sh
target/release/fcc -p localhost:1666 -u alice -c myws info
target/release/fcc -p localhost:1666 -u alice -c myws add file.txt
target/release/fcc -p localhost:1666 -u alice -c myws submit -d "first change"
```

Documentation:

- [Server README](Server/README.md) — protocol, features, TLS, replication.
- [Server proxy](Server/SERVER_PROXY.md) — `forcecraft-p4p` cache, TLS, monitoring.
- [Server broker](Server/SERVER_BROKER.md) — `forcecraft-broker` policies, filters, redirection.
- [Installation guide](Server/INSTALLATION_INSTRUCTIONS.md) — production setup,
  first super user, users, protections, reverse proxy.
- [Client README](Client/README.md) — `fcc` usage, trust, tickets, limitations.
- [PLAN.md](Server/PLAN.md) — parity roadmap.
- [docs/agent-status.md](docs/agent-status.md) — current client work, the
  remaining password-mangling investigation, and hand-off notes.

## Clean-room

No proprietary source was decompiled or copied. The protocol implementation and
both programs were written from black-box observation of traffic between the
official `p4` client and a running server, plus public documentation. The
`p4` command names are used only for wire compatibility; the server and client
never require or bundle Perforce code.

## License

Apache-2.0. See [LICENSE](LICENSE).
