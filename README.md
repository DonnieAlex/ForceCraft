# ForceCraft

A clean-room reimplementation of a [Perforce Helix Core](https://www.perforce.com/products/helix-core)
server (`p4d`) in Rust, interoperable with the official `p4` client.

> **Clean-room**: no Perforce source code was decompiled or copied. Everything
> here is written from scratch against the wire protocol as observed on the
> socket between the official `p4` client and `p4d` (black-box), plus publicly
> documented behavior.

## Status

A working skeleton that speaks the protocol and serves a few read-only
commands to the real `p4` client:

- [x] Wire protocol framing (checksum + length header, key/value records)
- [x] Connection handshake (`protocol`)
- [x] `p4 info`
- [x] `p4 depots`
- [ ] `p4 client` (create/edit workspace specs)
- [ ] `p4 files` / `p4 fstat`
- [ ] `p4 sync` (file transfer)
- [ ] `p4 add` / `p4 submit`
- [ ] B-tree database + journal (the `db.*` files)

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
P4PORT=1666 P4ROOT=/tmp/forcecraft-root ./target/release/forcecraft
```

Then, using any official `p4` client:

```sh
p4 -p localhost:1666 info
p4 -p localhost:1666 depots
```

## Why "ForceCraft"

A nod to the Perforce ("force") lineage and the ArtCraft application suite,
built on Rust.

## License

MIT
