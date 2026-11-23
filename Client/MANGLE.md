# Password mangling

`fcc` and the official `p4` client must send the same value for the same typed
password, because the server stores exactly what it receives (hashed at rest,
but the value itself is opaque). This note documents the transformation, how it
was derived, and how it was verified.

The implementation lives in [`src/mangle.rs`](src/mangle.rs) and is wired into
`Session::answer_prompt` in [`src/session.rs`](src/session.rs).

## Where the parameters come from

When the server wants a password it sends a `client-Prompt` message. For
password prompts it includes:

```
mangle: A1B2C3D4E5F60718293A4B5C6D7E8F90
user:   <account the password belongs to>
```

`mangle` is the seed; `user` is the account whose key is used. The account is
the prompt's `user`, not necessarily the connecting user: `p4 passwd otheruser`
mangles with `otheruser`. If the server adds a `truncate` field, the password is
first truncated to 16 bytes, as the reference client does.

The ForceCraft server sends the same seed (`PASSWORD_MANGLE` in
`Server/src/main.rs`), so both clients agree.

`fcc` mangles only when the prompt actually carries a `mangle` field; without
it, the plaintext is sent as before.

## Algorithm

```
key_hex = uppercase_hex(MD5(mangle_seed_bytes + user_bytes))   # 32 chars
key     = key_hex[0..16]                                       # 16 ASCII bytes

for each 16-byte block of password (zero padded):
    block = feistel_encrypt(key, block)     # 128-bit block, 128-bit key
    emit uppercase_hex(block)               # 32 chars
```

The output length is therefore `32 * ceil(password_len / 16)` characters, and an
empty password mangles to the empty string. Blocks are independent; there is no
chaining and no IV.

`feistel_encrypt` treats both key and block as 128 single-bit values, least
significant bit of each byte first.

Fixed tables (indices as used by the round function):

```
T[0..8)   = 7 6 2 1 5 0 3 4
T[8..16)  = 2 5 4 0 3 1 7 6
T[16..32) = 12 15 7 10 14 13 11 0  2 6 3 1 9 4 5 8
T[32..48) =  7  2 14 9  3 11  0 4 12 13 1 10 6 15 8 5
```

(The reference client's table block has eight more entries after these; the
password encryption path never reaches them.)

Rounds, for `r = 0..16`:

```
key_base = (56 * r) mod 128
read_half  = 64 if r even else 0        # f-function input
write_half =  0 if r even else 64       # half updated this round

for sub = 0..8:
    at     = read_half + 8*sub
    lo     = data[at+0] + 2*data[at+1] + 4*data[at+2] + 8*data[at+3]
    hi     = data[at+4] + 2*data[at+5] + 4*data[at+6] + 8*data[at+7]
    sel    = key[(key_base + sub) mod 128]
    a      = T[32+lo]*16 + T[16+hi]
    b      = T[32+hi]*16 + T[16+lo]
    f      = a if sel == 0 else b

    xor_base = (key_base + 8*sub) mod 128
    for j = 0..8:
        target = j + 8*(((T[j] + sub) mod 8) + (8 if r odd else 0))
        src    = T[8+j]
        data[target] ^= bit(f, src) ^ key[(xor_base + src) mod 128]
```

Finally the two 64-bit halves are swapped (the Feistel network's last-round
swap), and the 128 bits are packed back into 16 bytes, again least significant
bit first.

Two details are easy to get wrong and are covered by tests: the selector bit
uses `(key_base + sub)`, while the XOR key uses `(key_base + 8*sub)`; and the
key group rotates by 56 bits per round, not by 64.

## Official documentation

The P4 CLI reference describes the surrounding behavior:

* [`p4 passwd`](https://help.perforce.com/helix-core/server-apps/cmdref/2026.1/Content/CmdRef/p4_passwd.html)
  changes a user's password and "never sends plaintext passwords over the
  network. A challenge/response mechanism is used to send the encrypted
  password to the P4 Server." Superusers may pass a `user` argument to change
  another account's password.
* [`p4 login`](https://help.perforce.com/helix-core/server-apps/cmdref/2026.1/Content/CmdRef/p4_login.html)
  authenticates the user and stores a ticket (in `P4TICKETS`), which later
  commands present instead of the password.
* [Using your password](https://help.perforce.com/helix-core/server-apps/cmdref/2026.1/Content/P4Guide/security.password.use.html)
  lists the supported ways to supply it: `p4 login`, `P4PASSWD`, `-P`, or the
  platform credential store.
* [Server security levels](https://help.perforce.com/helix-core/server-apps/p4sag/current/Content/P4SAG/security-levels.html)
  explains that level 0/1 allow password authentication while level 3 and
  above require ticket-based (`p4 login`) authentication.

This matches the flows `fcc` implements: `dm-Login`/`dm-Passwd` prompts carry a
password (which must be mangled), while `security >= 2` challenges are answered
with the ticket response and never contain a password. The documented
"challenge/response" wording is about the protocol around authentication, not
about the per-block transformation below: observation shows the prompt reply is
a deterministic function of `(mangle seed, user, password)` with no nonce.

## Evidence from the shipped binary

Ghidra/REA evidence for the functions named below (all from the official
`p4` binary, SHA-256
`41b2d2f9fa41b2e2775471103270c59d0b098504d52abf3e3e0ce6171ecdc877`):

| Fact | Address | REA Evidence |
|---|---|---|
| Table initializer (the 56-entry block) | `0x68ee00` | `ev_b691a268990238313fe3c46059617fd890f1c735b055d9490959ab2ff868aa67` |
| Per-16-byte-block driver | `0x68f190` | `ev_5cc3a25aaadad2b43f97417624d10e5161ef3ae7b16e006648d544d5e80ba382` |
| Block loop (chunks password, zero pads) | `0x68f4f0` | `ev_c961786467b1d756d16b0356f423c02ef1e25c359759b36cd71a325cc46a678a` |
| Round function (16 rounds, nibble tables) | `0x68eec0` | `ev_ca94cc5f0a1d88a8ae3deb618e5465f734556a387a1dc18c2aff0455b642d133` |
| SEED key schedule (OpenSSL) | `0x94ed00` | `ev_3e599908e75f7f1a12c198aeed451e3d79bf324c8655fe2ab6ab8aa4a097a11e` |
| SEED block encrypt (OpenSSL) | `0x94f860` | `ev_08b23b1c138036798992a9d9be8fc25e75a58a76f19cd7aecbcaf6b833c2af12` |

### Confirmed key/IV/input layout

`0x68f190` copies at most 16 bytes of the prompt's uppercase MD5 hex string
into its key buffer, and `0x68f4f0` splits the password into 16-byte chunks with
zero padding. At the entry of the round function `0x68eec0`, gdb showed:

* `rdx` = the 128 single-bit values of one 16-byte password block
  (`abc` + 13 zero bytes for the `abc` example),
* `rcx` = the 128 bits of the 16 ASCII key characters
  (`3B7EC748F1E1560E` for user `testuser`),
* `esi` = 0 (encrypt direction),
* no IV, nonce, or chaining state is passed; each block is independent.

That is the complete input layout. The key was confirmed to be
`MD5(seed || user)` by dumping the MD5 transform input:

```text
"A1B2C3D4E5F60718293A4B5C6D7E8F90" + "testuser" + 0x80 + zero padding + length 0x140
```

### The SEED/CFB lead was excluded

The binary does contain OpenSSL SEED: the four 256-entry S-box tables are at
`0xc23740`, and `0x94ed00`/`0x94f860`/`0x9504c0` are SEED key schedule,
encrypt, and decrypt (decompiled via REA; table references and 32-word subkey
schedule visible in the pseudocode). The string `SEED-CFB` at `0xa6c89f` is
read by EVP/provider registration and property lookup.

Runtime evidence shows none of this is on the password path:

* Breakpoints on `0x94ed00`, `0x94f860`, and `0x9504c0` over a full
  `p4 passwd`: **0 hits**.
* Armed from process start, the `SEED-CFB` literal is read **3 times before the
  password prompt appears**, with backtraces in the OpenSSL name/provider
  lookup region (`0x7c27cb`, `0x7c8fee`, `0x7c8fe8`).
* Armed immediately after entering the mangle block driver (`0x68f190`), a
  hardware read watchpoint on the SEED S-box at `0xc23740` and on the
  `SEED-CFB` literal at `0xa6c89f` recorded **0 reads** through both password
  prompts.

The transformation is therefore the custom 16-round Feistel described above,
not SEED-CFB. An earlier snapshot in `docs/agent-status.md` recorded the
`SEED-CFB` string access; the watchpoints above show that access belongs to
the crypto provider's name/property machinery, not to the mangle path.

## Behavioral evidence

All of this was derived from observed behavior, not from vendor source.

1. **Wire/state samples.** The samples in `docs/agent-status.md` (16-byte,
   17-byte, 1-byte and user-specific cases) were confirmed by setting passwords
   with the official client against ForceCraft and reading the stored value.
2. **gdb on the official client during `p4 passwd`.**
   * The client read the prompt fields `mangle`, `user`, `truncate`, `noecho`,
     `noprompt`, and `digest` by name.
   * It computed `MD5("A1B2C3D4E5F60718293A4B5C6D7E8F90" + user)`, visible as a
     single 64-byte MD5 block `... + username + 0x80 + zero padding + length`
     (digest `3b7ec748f1e1560eaaf299847c3d4b9d` for `testuser`).
   * It copied 16 bytes of the uppercase digest string into the key buffer.
   * A breakpoint on the per-block routine showed 16-byte input blocks and the
     128-bit key built from those 16 ASCII bytes, plus the nibble tables and
     the 16-round loop structure reproduced above. The SEED/CFB possibility is
     addressed in the previous section.
3. **Equivalence checks.**
   * `fcc passwd` then official `p4 login` succeeds.
   * Official `p4 passwd` then `fcc login` succeeds.
   * For the same password and user, both clients cause the server to store the
     identical mangled value (the test server used for the comparison stores
     the received value; the value was identical).
   * At `security=2`, both clients log in with the mangled password and then
     answer the challenge with their ticket.
   * Unit tests cover every sample in `docs/agent-status.md`, including
     multi-block, single-byte, empty, and user-dependent cases.

## Reproduction notes

Key addresses and gdb snippets used above (image base `0x400000`, ET_EXEC):

```gdb
# Key derivation: 64-byte MD5 block, $rsi points at it.
break *0x98e290

# Per-block driver / round function.
break *0x68f190
break *0x68eec0          # inspect rdx (block bits), rcx (key bits), esi (mode)

# SEED routines: never hit during p4 passwd.
break *0x94ed00          # SEED_set_key
break *0x94f860          # SEED_encrypt
break *0x9504c0          # SEED_decrypt

# After entering the mangle driver, prove SEED is not read.
break *0x68f190
rwatch *(int*)0xc23740   # SEED S-box table
rwatch *(char*)0xa6c89f  # "SEED-CFB" literal
```

## Limitations

* The reference client has a second prompt variant selected by a `digest`
  field. The ForceCraft server and the official server flows exercised here use
  the `mangle` field, so `fcc` only implements that variant; if a server asks
  for `digest`, `fcc` still sends the plaintext.
* `truncate` is honored only when the server sets it; the ForceCraft server does
  not, so full-length passwords are mangled.
