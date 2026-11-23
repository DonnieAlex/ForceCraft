# ForceCraft P4 Broker — `forcecraft-broker`

`forcecraft-broker` is the ForceCraft clean-room implementation of the Perforce
Broker (`p4broker`). It accepts `p4` client connections and applies a per-command
policy before forwarding each command to a target server or an alternate server.

It is not a depot server. It parses only the command envelope needed for policy
(name, flags, arguments, user, workspace, client program and version) and then
relays the complete request/response stream.

- Source: `Server/src/broker.rs`, `Server/src/relay.rs`
- Binary: `target/release/forcecraft-broker`
- Reference behavior: `p4broker` 2025.2 embedded help, sample configuration,
  error strings, and black-box testing. No proprietary source is used.

## Quick start

```sh
cargo build --release -p forcecraft

cat > /etc/forcecraft/broker.cfg <<'EOF'
target    = localhost:1666;
listen    = 1667;
directory = /var/lib/forcecraft-broker;
logfile   = broker.log;
redirection = selective;

command: opened
{
    flags   = -a;
    action  = reject;
    message = "p4 opened -a is restricted";
}
EOF

forcecraft-broker -c /etc/forcecraft/broker.cfg
```

Clients connect to the broker's listen port:

```sh
p4 -p broker.example.com:1667 info
p4 -p broker.example.com:1667 opened -a
```

With no command rules, the broker is a transparent pass-through.

## Command line

| Option | Meaning |
|---|---|
| `-c FILE` | Configuration file (required unless `-C`, `-h` or `-V`). |
| `-C` | Print a sample configuration and exit. |
| `-d` | Re-exec detached as a daemon. |
| `-f` | Handle connections sequentially in one thread. |
| `-q` | Suppress startup messages. |
| `-v LEVEL` | Enable debug logging; may be repeated. |
| `-h` | Usage. |
| `-V` | Version. |
| `--ssl-cert FILE` | PEM certificate served to clients. |
| `--ssl-key FILE` | PEM private key for `--ssl-cert`. |
| `--ssl-ca FILE` | CA bundle used to verify `ssl:` targets/altservers. |
| `--ssl-insecure` | Accept any upstream certificate. Test/lab only. |
| `-Gc` | Generate a self-signed certificate/key with `openssl` and exit. |
| `-Gf` | Print the configured certificate fingerprint and exit. |

Options can also be supplied in `P4BROKEROPTIONS`; command-line values are
applied after environment values. `-Gc` and `-Gf` do not require `-c`; when no
configuration is given they use the current directory and the default
`ssl-cert.pem` / `ssl-key.pem` names.

## Configuration

The parser accepts comments (`#`), quoted strings, `;` terminators, and block
braces on either the header line or the following line.

### Top-level settings

| Setting | Meaning |
|---|---|
| `target` | Upstream server address, required. `ssl:host:port` supported. |
| `listen` | Broker listen endpoint, required. `ssl:...` serves TLS. |
| `directory` | Broker home directory; relative log/cert paths resolve here. |
| `logfile` | Audit log path. |
| `debug-level` | Debug setting, recorded and enables stderr diagnostics. |
| `admin-name`, `admin-phone`, `admin-email` | Administrative contact metadata. |
| `server.id` | Broker serverID shown in logs/startup. |
| `compress` | Parsed and recorded. The relay currently forwards frames uncompressed. |
| `service-user` | Parsed and logged. Per-command client tickets still flow through. |
| `ticket-file` | Parsed and stored for operators. |
| `redirection` | `selective` (default) or `pedantic`. |
| `checkauth` | `true`/`false`, validated and recorded. |

The broker refuses to start if `target` or `listen` is missing, if they are the
same endpoint, if an altserver has no target, or if a rule is malformed.

### Alternate servers

```text
altserver: replica
{
    target = localhost:1669;
}
```

The name `random` is reserved for `destination = random`. The broker's own
listen endpoint cannot be used as an altserver.

### Command rules

```text
command: <regex>
{
    flags     = <regex>;
    args      = <regex>;
    user      = <regex>;
    workspace = <regex>;
    prog      = <regex>;
    version   = <regex>;

    action      = pass | reject | redirect | filter;
    destination = <altserver>;      # redirect only
    execute     = <program>;        # filter only
    message     = "text";           # reject
}
```

Every condition is optional. A command matches when the command name matches
`command` and every present condition matches. Matching is **first-match** in
file order, which supports the common "allow one user, then reject everyone"
pattern from the reference sample.

The command name is derived from the p4 function (`user-opened` -> `opened`).
`user-discover` is surfaced as `discover` and normally passes through so the
client can complete its handshake.

#### Actions

- **pass** — forward to the configured `target`.
- **reject** — return a p4 `client-Message` and `release` without contacting the
  target for that command.
- **redirect** — send this command to the named altserver, or to a random
  configured altserver.
- **filter** — execute an external program, then apply the returned action.

#### Selective vs pedantic redirection

- `selective`: rules may redirect commands until one command has executed
  against the master target; after that, the rest of the client connection is
  pinned to the master.
- `pedantic`: matching rules always redirect.

Each command uses a fresh upstream connection with a replay of the client's
protocol handshake. This keeps redirection and failure isolation simple; the
tradeoff is one handshake per command.

## Filter protocol

A filter receives one JSON object on stdin:

```json
{
  "command": "changes",
  "args": ["-m5"],
  "flags": "-m5",
  "user": "alice",
  "workspace": "myws",
  "prog": "p4",
  "version": "2025.2/LINUX26X86_64/2882317",
  "target": "localhost:1666"
}
```

It writes one JSON object on stdout:

```json
{
  "action": "pass",
  "message": "optional",
  "destination": "optional-altserver",
  "args": ["-m1"]
}
```

- `action` is required: `pass`, `reject`, or `redirect`.
- `args`, when present, replaces the command's positional arguments before the
  command is forwarded. This can add, remove, or rewrite flags.
- `message` is used for `reject`.
- `destination` is used for `redirect`.

The program runs with `P4BROKER_COMMAND`, `P4BROKER_USER`,
`P4BROKER_CLIENT`, `P4BROKER_PROG`, and `P4BROKER_TARGET` in its environment.
It has a 10-second limit. Stdout and stderr are drained concurrently so large
output cannot deadlock the broker.

Example shell filter that blocks `changes`:

```sh
#!/bin/sh
cat >/dev/null
printf '{"action":"reject","message":"changes is disabled by policy"}\n'
```

```text
command: changes
{
    action  = filter;
    execute = /etc/forcecraft/filters/deny-changes.sh;
}
```

Example filter that rewrites the argument list:

```sh
#!/bin/sh
cat >/dev/null
printf '{"action":"pass","args":["-m1"]}\n'
```

## TLS

```sh
# TLS clients -> plaintext target
forcecraft-broker -c broker.cfg --ssl-cert broker.pem --ssl-key broker-key.pem

# plaintext clients -> TLS target
forcecraft-broker -c broker.cfg --ssl-ca ca.pem

# TLS both ways
forcecraft-broker -c broker.cfg --ssl-cert broker.pem --ssl-key broker-key.pem \
  --ssl-ca ca.pem
```

Use `listen = ssl:1667;` for ready-to-serve TLS. `-Gc` creates a self-signed
certificate with localhost/127.0.0.1 SANs for testing. Production deployments
should use a CA-signed certificate and the client's normal `p4 trust` flow.

## Logging and auditing

Startup, configuration, and every decision are written to `logfile` (if set)
and to stderr when `-q` is not used or a debug setting is present:

```text
command=opened user=alice client=myws prog=p4 decision=reject: restricted
command=changes user=alice client=myws prog=p4 decision=redirect->replica
```

Logs include the command, user, workspace, client program, and decision. They
do not include tickets or file contents.

## Deployment notes

- Put the broker near the target server or on a reliable management network.
- Altservers should share authentication with the target so tickets remain
  valid across redirects (for example a shared auth server in the reference
  product).
- Protect the configuration file: it can execute filter programs and route
  commands.
- Example systemd unit:

```ini
[Unit]
Description=ForceCraft P4 Broker
After=network-online.target

[Service]
ExecStart=/usr/local/bin/forcecraft-broker -c /etc/forcecraft/broker.cfg -q
Restart=on-failure
User=forcecraft
Group=forcecraft

[Install]
WantedBy=multi-user.target
```

## Security

- Filters are arbitrary executables. Only root/administrators should be able to
  edit the broker configuration or filter paths.
- The broker runs filters directly, without a shell, and passes command data in
  JSON and environment variables.
- The broker does not log tickets.
- `--ssl-insecure` is for testing only.
- Reject rules should be written before permissive rules to avoid accidental
  pass-through.

## Known limitations

- Broker **triggers** (the reference `trapProg` mechanism) are not implemented
  yet; use `filter` for request-time decisions.
- DCS router mode / `p4zk`, ZooKeeper routing, and cluster discovery are not
  implemented.
- Hot configuration reload is not implemented; restart to apply changes.
- `service-user`, `ticket-file`, `checkauth`, and `compress` are validated and
  recorded but do not yet add broker-side authentication or compression.
- Each command opens a fresh upstream connection. This is correct but adds
  handshake overhead compared with a multiplexed implementation.
- A client's `user-discover` is handled before a normal command and always goes
  to the base target. Commands that are answered during discovery (for example
  parts of `p4 info`) may not be redirected by a rule written for `info`; use
  rules for the actual command names you want to route.
- There is no automatic failover to another altserver if a target is down.
- Filter programs have a 10-second limit; long-running filters are killed.

## Tests

Unit coverage includes configuration parsing, first-match policy behavior,
command metadata extraction, argument rewriting, and the shared frame stream.

Manual interoperability checks performed against:

- ForceCraft server: pass-through, reject, redirect to a second server, filter
  reject, filter argument rewrite, TLS listen.
- Official `p4d` 2025.2: pass-through, reject, redirect to a ForceCraft
  altserver, maintenance-mode reject on the first command (synthetic handshake).
