# ForceCraft

A clean-room reimplementation of a version-control server in Rust,
interoperable with the official `p4` command-line client.

> **Clean-room**: no proprietary source code was decompiled or copied. Everything
> here is written from scratch against the `p4` wire protocol as observed on the
> socket between the `p4` client and a running server (black-box), plus publicly
> documented behavior.

## Status

A working skeleton that speaks the protocol and serves a few read-only
commands to the real `p4` client:

- [x] Wire protocol framing (checksum + length header, key/value records)
- [x] Connection handshake (`protocol`)
- [x] `p4 info`
- [x] `p4 depots`
- [x] `p4 client -o`
- [ ] `p4 client -i` (create/edit workspace specs)
- [ ] `p4 files` / `p4 fstat`
- [ ] `p4 sync` (file transfer)
- [ ] `p4 add` / `p4 submit`
- [ ] B-tree database + journal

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

```sh
cargo build --release
FORCECRAFT_PORT=1666 FORCECRAFT_ROOT=/tmp/forcecraft-root ./target/release/forcecraft
```

Then, using any official `p4` client:

```sh
p4 -p localhost:1666 info
p4 -p localhost:1666 depots
p4 -p localhost:1666 client -o testws
```

## Why "ForceCraft"

A nod to the version-control lineage ("force") and the ArtCraft application
suite, built on Rust.

## License

Apache-2.0 (see [LICENSE](LICENSE)).
