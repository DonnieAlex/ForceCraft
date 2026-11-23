# `fcc` — ForceCraft clean-room client

`fcc` is a command-line client for the p4 binary wire protocol. It links no
vendor library: framing, prompts, tickets, TLS trust, and file transfer are all
implemented here from observed wire behavior.

It is the base for a complete clean-room replacement client and is developed
against the ForceCraft server in [`../Server`](../Server).

## Build

From the repository root:

```sh
cargo build --release -p forcecraft-client
# binary: target/release/fcc
```

Or build the whole workspace (server and client):

```sh
cargo build --release
```

## Quick start

Start a server (see [`../Server/README.md`](../Server/README.md)) and point
`fcc` at it:

```sh
export P4PORT=localhost:1666
export P4USER=alice
export P4CLIENT=myws

fcc info
fcc client -o                       # print the client spec
fcc add file.txt
fcc submit -d "first change"
fcc files //...
fcc print //depot/file.txt
```

The client determines its workspace root from the current directory. A client
spec is registered automatically on the first workspace command, mapping
`//depot/...` to that directory under the client name.

## Global options

Global options go **before** the command, so command flags such as
`submit -d "text"` keep their meaning.

| Option | Meaning |
|---|---|
| `-p, --port ADDR` | `host:port` or `ssl:host:port` (env `P4PORT`) |
| `-u, --user NAME` | user name (env `P4USER`) |
| `-c, --client NAME` | client/workspace name (env `P4CLIENT`) |
| `-d, --cwd PATH` | working directory reported to the server |
| `-P, --password PASS` | password for `login`/`passwd` (env `P4PASSWD`) |
| `--insecure` | accept any TLS certificate (testing only) |
| `-v, --verbose` | print wire message names to stderr |
| `-h, --help` | help; `fcc help <command>` for one command |
| `-V, --version` | version |

Environment: `P4PORT`, `P4USER`, `P4CLIENT`, `P4PASSWD`, `P4TICKETS`,
`FORCECRAFT_TRUST`.

## Commands

Workspace and history:

```
info, login [-s], logout, passwd [user]
files, fstat, print [-q] [-a], sync [-f] [-n] [-q]
add, edit, open, delete, move, revert, opened
submit [-d text] [-c change], changes, describe
where, have, dirs, status, sizes, filelog, annotate, grep
diff, diff2, lock, unlock, integrate, copy, merge, resolve
shelve, unshelve, resubmit, reshelve, reopen, switch
populate, prune, undo, clean, flush
```

Server inventory and administration:

```
depots, clients, users, groups, jobs, labels, branches, streams, servers, repos
protect, protects, triggers, typemap, configure
admin, key, keys, property, counters, dbstat, monitor
archive, restore, pull, push, fetch
```

Spec commands accept `-o` to print a spec and `-i` to read one from standard
input:

```sh
fcc client -o > my.client
fcc client -i < my.client

fcc user -i <<'EOF'
User:	bob
Email:	bob@example.com
FullName:	Bob Brown
EOF

fcc depot -i <<'EOF'
Depot:	tools
Description:
	Internal tools
Type:	local
Map:	tools/...
EOF
```

When a spec command sends `-i`, the client reads all of stdin before opening
the connection and supplies it when the server asks.

## TLS and trust

TLS uses trust-on-first-use, like the reference client. The server certificate
fingerprint is stored in `~/.forcecraft_trust` (override with
`FORCECRAFT_TRUST`).

```sh
# Show the fingerprint without trusting it yet
fcc -p ssl:p4.example.com:1666 trust

# Pin it
fcc -p ssl:p4.example.com:1666 trust -y

# List pins, or remove one
fcc trust -l
fcc trust -d

# Now use the server
fcc -p ssl:p4.example.com:1666 info
```

A different certificate for a pinned server is refused with a fingerprint
mismatch. `--insecure` bypasses pinning for throwaway local tests and should
not be used against a real server.

TLS 1.2 and 1.3 are offered; the ForceCraft server currently negotiates TLS
1.2 for `p4` client compatibility.

## Tickets

`login` obtains a ticket and stores it in the ticket file:
`$P4TICKETS` if set, otherwise `~/.forcecraft_tickets`. The format is the
familiar `host:port=user:ticket` line format.

```sh
fcc login                          # prompts without echo
fcc -P 'secret' login              # automation
fcc login -s                       # ticket status
fcc logout
```

At `security=2` and above every command is challenged for a valid ticket. The
client answers the challenge from the stored ticket; a missing or forged
ticket produces `Your session has expired, please login again.`

## File transfer

`sync` and `revert` implement the server's file-transfer callbacks
(`client-OpenFile` / `client-WriteFile` / `client-CloseFile`), create parent
directories, and set read-only/read-write permissions. `submit` and `shelve`
stream local file contents back to the server and complete the commit
handshake.

Server-supplied paths are checked before writing: relative paths and paths with
`..` components are refused.

## Limitations (current)

- **Password encoding.** `fcc` sends the password exactly as typed; the
  official `p4` client sends a mangled form. Passwords are therefore portable
  between `fcc` clients but not interchangeable with passwords set by the
  official client on the same account. Use one client to manage passwords until
  this is implemented.
- **Reconcile.** `status`, `reconcile`, and `clean` are not implemented; the
  client reports this instead of pretending the workspace was scanned.
- **Diff quality.** `diff` prints a simple line-by-line diff against the local
  file; it is not a full Myers diff. `diff2` is computed by the server.
- **Address parsing.** `host:port` and `ssl:host:port` are supported; bracketed
  IPv6 literals are not yet parsed.
- **Client environment files.** `P4CONFIG`, `P4ENVIRO`, and per-directory
  configuration discovery are not implemented.
- Replication commands (`pull`, `push`, `fetch`) assume the server side has
  been configured with `FORCECRAFT_REPL_SECRET` and peer addresses.

## License

Apache-2.0. See [`../LICENSE`](../LICENSE).
