# ForceCraft reference broker — `forcecraft-broker`

`forcecraft-broker` is the ForceCraft clean-room implementation of the reference software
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
target      = localhost:1666;
listen      = 1667;
directory   = /var/lib/forcecraft-broker;
logfile     = broker.log;
admin-name  = "Admins";
admin-phone = 999/911;
admin-email = p4-admins@example.com;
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
| `--ssl-client-ca FILE` | Require inbound client certificates signed by this CA. |
| `--ssl-client-cert-map FILE` | Map inbound certificate fingerprints to users. |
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
| `debug-level` | Debug levels such as `server=1`; values `1`+ enable trace output. |
| `admin-name`, `admin-phone`, `admin-email` | Required administrative contact metadata. |
| `server.id` | Broker serverID shown in logs/startup. |
| `compress` | Parsed and recorded. The relay currently forwards frames uncompressed. |
| `service-user` | Parsed, validated, and logged for reference compatibility. It is never used to answer a client's challenge (that would let a client claim the service account without a ticket). |
| `ticket-file` | P4TICKETS-format file used to look up the `service-user` ticket. Relative paths resolve under `directory`. |
| `redirection` | `selective` (default) or `pedantic`. |
| `ssl-client-ca` | CA file for inbound client certificates. Requires TLS on `listen`. |
| `ssl-client-cert-map` | Optional fingerprint-to-user file for inbound client certificates. Requires `ssl-client-ca`. |

The broker refuses to start if `target`, `listen`, `directory`, `admin-name`,
`admin-phone` or `admin-email` is missing, if `target` and `listen` are the
same endpoint, if an altserver has no target, if a redirect destination is not
a defined altserver, or if a rule is malformed. `compress` and per-handler
`checkauth` accept only the literal values `true` and `false`, matching the
reference broker. `checkauth` is a command-handler parameter, not a global
setting.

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
    flags     = -a -l;             # short flags; --long is also accepted
    args      = <regex>;
    user      = <regex>;
    workspace = <regex>;
    prog      = <regex>;
    version   = <regex>;

    action      = pass | reject | respond | redirect | filter | filter-json;
    destination = <altserver>;      # redirect only
    execute     = <program>;        # filter/filter-json only
    message     = "text";           # reject/respond require it
    checkauth   = true | false;     # optional access probe
}
```

Every condition is optional. A command matches when the command name matches
`command` and every present condition matches. Matching is **first-match** in
file order, which supports the common "allow one user, then reject everyone"
pattern from the reference sample.

`flags` is a list of required flags, not a regex. Only single-character flags
(`-a`) and long flags (`--all`) are accepted; combined forms such as `-al` are
rejected at configuration time. A command carrying `-al` satisfies rules that
require `-a` and `-l`.

The command name is derived from the p4 function (`user-opened` -> `opened`).
`user-discover` is surfaced as `discover` and normally passes through so the
client can complete its handshake.

#### Actions

- **pass** — forward to the configured `target`. An optional `message` is shown
  before the command output.
- **reject** — return a p4 error message and `release` without contacting the
  target for that command. `message` is required.
- **respond** — return an informational message and `release`; the command is
  not sent anywhere. `message` is required.
- **redirect** — send this command to the named altserver, or to a random
  configured altserver. A `message` is shown before the command runs.
- **filter** — execute a reference-compatible trigger program (line protocol).
- **filter-json** — execute the clean-room JSON filter (extension).

#### Authentication check (`checkauth`)

A handler may set `checkauth = true`. Before honoring the action, the broker
runs a `user-protects -m` probe on the user's connection. Auth challenges are
relayed to the client (or answered with the service ticket when the challenge
names the service user). The probe output is not shown to the user. If the
probe fails, the command is rejected with `Authentication at broker failed!`
and the connection is not forwarded. `checkauth = false` (or omitting it)
skips the probe. The highest permission observed by the probe is available to
trigger programs as `maxPerm`.

#### Selective vs pedantic redirection

- `selective`: rules may redirect commands until one command has executed
  against the master target; after that, the rest of the client connection is
  pinned to the master.
- `pedantic`: matching rules always redirect.

The broker sends the client's protocol handshake to the target immediately. If
the target withholds its protocol reply (official `p4d` batches it until the
first command), the broker sends a synthetic greeting so clients that wait for
it can proceed and suppresses the real reply. The first command reuses that
greeting connection; later commands use fresh upstream connections with a
replayed handshake. This keeps redirection and failure isolation simple at the
cost of one handshake per command.

## Trigger programs (`action = filter`)

A reference-compatible trigger receives one line per field on stdin:

```text
brokerListenPort: 1667
brokerTargetPort: localhost:1666
command: changes
clientProg: p4
clientVersion: 2025.2/LINUX26X86_64/2882317
clientProtocol: 99
apiProtocol: 99999
workspace: myws
user: alice
clientIp: 10.0.0.5
clientHost: workstation
cwd: /home/alice/project
clientPort: broker.example.com:1667
maxPerm: write
argCount: 1
Arg0: -m5
```

`maxPerm` is present only after a successful `checkauth` probe. Non-printable
characters in arguments are percent-encoded (`%09` for a tab). The program
writes exactly one response on stdout:

```text
action: PASS
message: optional notice

action: REJECT
message: required rejection reason

action: RESPOND
message: required informational message

action: REDIRECT
altserver: replica
message: optional notice

action: CONTINUE
```

Action values are case-sensitive. `REJECT` and `RESPOND` require a non-empty
`message`; `REDIRECT` requires an `altserver` (or the reserved `random`).
`CONTINUE` defers to the next matching command handler. Messages may be quoted
and may contain `\n`, `\t` and `\r` escapes. An invalid response is rejected
with the reference wording:

```text
Invalid response from broker trigger '/path/to/program':

	<response>

is not a valid response.
```

An unknown action produces `Invalid action '<value>'.`. A syntactically valid
response is honoured even when the program exits non-zero (matching the
reference); a timeout or unexecutable program produces
`Broker error executing '/path/to/program'`.

Programs run without a shell, with the broker directory as their working
directory, a bounded environment (`PATH`, `HOME`, `LC_ALL`, `P4BROKER_*` and
`FCCBROKER_*`), stdin/stdout/stderr pipes, and a 10-second limit. No tickets or
passwords are placed in the environment or logs.

Example trigger that blocks `changes`:

```sh
#!/bin/sh
cat >/dev/null
printf 'action: REJECT\nmessage: changes is disabled by policy\n'
```

```text
command: changes
{
    action  = filter;
    execute = /etc/forcecraft/triggers/deny-changes.sh;
}
```

## JSON filters (`action = filter-json`)

The clean-room JSON filter extension is unchanged. It receives one JSON object
on stdin (`command`, `args`, `flags`, `user`, `workspace`, `prog`, `version`,
`target`) and writes one JSON object on stdout:

```json
{"action":"pass","message":"optional","destination":"optional-altserver","args":["-m1"]}
```

`action` is `pass`, `reject`, or `redirect`. `args`, when present, replaces the
command's positional arguments. The program runs with
`P4BROKER_COMMAND`, `P4BROKER_USER`, `P4BROKER_CLIENT`, `P4BROKER_PROG`,
`P4BROKER_VERSION`, `P4BROKER_TARGET` and matching `FCCBROKER_*` variables in
the same sandbox and timeout as trigger programs.

```text
command: changes
{
    action  = filter-json;
    execute = /etc/forcecraft/filters/rewrite-changes.sh;
}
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

# TLS both ways plus inbound client-certificate authentication
forcecraft-broker -c broker.cfg --ssl-cert broker.pem --ssl-key broker-key.pem \
  --ssl-client-ca client-ca.pem --ssl-client-cert-map client-users.txt
```

Use `listen = ssl:1667;` for ready-to-serve TLS. `-Gc` creates a self-signed
certificate with localhost/127.0.0.1 SANs for testing. Production deployments
should use a CA-signed certificate and the client's normal `p4 trust` flow.

### Inbound client certificates

`--ssl-client-ca` (or `FORCECRAFT_TLS_CLIENT_CA`, or `ssl-client-ca` in the
configuration file) makes the listener mutual TLS: every client must present a
certificate that chains to that CA. A missing, expired or wrong-CA certificate
fails the TLS handshake; the broker logs the reason and closes the connection
without opening an upstream connection or forwarding any frame.

`--ssl-client-cert-map` (or `FORCECRAFT_TLS_CLIENT_CERT_MAP`) adds an optional
mapping file. Each non-comment line is a SHA-256 fingerprint of the client leaf
certificate followed by a user name. Fingerprints may contain colons and are
case-insensitive.

```text
# cert-fingerprint user
5E:1A:...:C9 alice
0f2c...9a8b bob
```

A certificate whose fingerprint is in the map binds the connection to that
user: every command must name the same account, and the broker rejects a
mismatch before policy evaluation, triggers or any upstream request. The
identity check runs once per command; the map itself is re-read on new
connections when the file changes (rate limited), and a failed reload keeps the
last good map.

A certificate signed by the configured CA but absent from the map is not an
error: it keeps the normal ticket path described below. An unmapped certificate
therefore authenticates to the target exactly as a non-TLS client would.

The mapping file without a client CA is a startup error, and a client CA without
`--ssl-cert`/`--ssl-key` is rejected too, so a configuration mistake cannot
silently serve plaintext. Relative paths resolve under `directory`.

## Authentication and `service-user`

Client authentication normally passes straight through: the broker forwards the
target's `client-Crypto` challenge and the client's `crypto` response. Tickets
are never logged, copied into configuration, or placed in trigger environments.
With inbound client certificates configured, a mapped certificate determines the
broker-side identity for policy, triggers and `checkauth`; the target connection
still uses the normal relayed ticket path, so target and broker identities must
agree. An unmapped certificate uses the ticket path unchanged.

`service-user` and `ticket-file` are parsed and the ticket file is validated
(current `server=user:hash` and legacy `user:server=hash` layouts), but the
service ticket is deliberately **not** used to answer challenges on
client-originated connections. Doing so would let any client that claims the
service user's name inherit that account without presenting a ticket. All
client challenges are relayed so each client proves its own identity.

The only broker-originated authentication is the `checkauth` probe, which runs
as the command's user and therefore also requires a client-usable path; it
never substitutes another identity. If a probe or command cannot authenticate,
the broker fails closed:

```text
Authentication at broker failed!
```

The broker continues running, audits the rejection, and leaves the client
connection usable. Startup logs report the service-user name and ticket-file
path, but never the ticket value.

## Logging and auditing

Startup and configuration are written to `logfile` (if set) and to stderr when
`-q` is not used. Every policy decision is written to the audit log:

```text
command=opened user=alice client=myws prog=p4 ip=10.0.0.5 rule=#1(opened) decision=reject: opened -a is restricted (reject)
command=changes user=alice client=myws prog=p4 ip=10.0.0.5 rule=#2(changes) decision=redirect->replica (trigger:redirect)
command=clients user=alice client=myws prog=p4 ip=10.0.0.5 rule=#3(clients) decision=reject: Authentication at broker failed! (checkauth:...)
```

Each line includes the command, user, workspace, client program, peer IP, the
matched rule (index and pattern), and the action/reason. Pass-through decisions
with no matching rule use `rule=-`. Audit lines are also printed to stderr when
a debug level is enabled. `debug-level = server=1` (or `-v server=1`) enables
per-command tracing; higher values are accepted for compatibility. Logs never
include tickets, passwords, or file contents.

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
Description=ForceCraft reference broker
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

- Filters and triggers are arbitrary executables. Only root/administrators
  should be able to edit the broker configuration or program paths.
- The broker runs programs directly, without a shell, with a bounded
  environment and an explicit working directory.
- The broker does not log or export tickets or passwords.
- Inbound client-certificate authentication fails closed: a handshake rejected
  by the configured CA closes the connection before any upstream request, and a
  mapped certificate cannot claim another user.
- `--ssl-insecure` is for testing only.
- Reject rules should be written before permissive rules to avoid accidental
  pass-through.

## Known limitations

- DCS router mode / `p4zk`, ZooKeeper routing, and cluster discovery are not
  implemented.
- Hot configuration reload is not implemented; restart to apply changes.
- `compress` is validated and recorded; the relay still forwards frames
  uncompressed.
- Each command opens a fresh upstream connection. This is correct but adds
  handshake overhead compared with a multiplexed implementation. The initial
  greeting uses one connection for the protocol handshake and first command.
- The service ticket is not used to answer client challenges (that path was a
  critical impersonation bug); every client must present its own ticket.
- A client's `user-discover` is handled before a normal command and always goes
  to the base target. Commands that are answered during discovery (for example
  parts of `p4 info`) may not be redirected by a rule written for `info`; use
  rules for the actual command names you want to route.
- There is no automatic failover to another altserver if a target is down.
- Trigger and filter programs have a 10-second limit; long-running programs are
  killed.
- Reference `REWRITE` and `ROUTE` trigger responses are not implemented; use
  `filter-json` for argument rewriting and ordinary `redirect` rules for
  routing.

## Reference confirmation (clean-room)

Behavior was checked against the official reference broker documentation:

- Command handler specifications and filter-program formats:
- Global settings (`service-user`, `ticket-file`, `redirection`):
- Legacy broker guide (filter programs and action list):

Behavior was then confirmed by decompiling the shipped `p4broker` 2025.2
binary (`SHA-256
82438122d637e3d0bd562504d122eedda8b140742410a2932f5f2567435f1bcf`) with
Ghidra through REA. No vendor source was copied; only observable behavior and
identifiers are recorded here.

- Trigger request construction is in `FUN_0041bde0`: it builds the dictionary
  in the documented order (`brokerListenPort`, `brokerTargetPort`, `command`,
  `clientProg`, `clientVersion`, `clientProtocol`, `apiProtocol`, `workspace`,
  `user`, `clientIp`, `clientHost`, `cwd`, optional limits,
  `proxyIp`/`proxyLevel`/`brokerLevel`, `clientPort`, optional `maxPerm`,
  `argCount`, `ArgN`). (REA evidence
  `ev_43924a6ce6e01fabb4883f5fee6bc2bc04aae1cb7034369bd4967a8fd7f47027`.)
- The trigger response parser in the same function reads `action`, then
  requires `message` for the REJECT and RESPOND enum values and `altserver`
  for REDIRECT. Missing values route to the
  `Invalid response from broker trigger '%trapProg%'` template at `0x91bd30`.
- The action string table at `0xb56ca0` contains exactly `PASS`, `REJECT`,
  `REDIRECT`, `FILTER`, `RESPOND`, `REWRITE`, `ROUTE`, `CONTINUE`.
  `FUN_0041a250` compares action strings case-sensitively and emits
  `Invalid action '%action%'.` for unknown values.
- `checkauth` runs `user-protects -m` (`FUN_00415430`); `FUN_00417100` performs
  the probe before the action and records the result as `GotMaxPerm`, which
  `FUN_0041bde0` passes to trigger programs as `maxPerm`. (REA evidence
  `ev_11d3bd40067f1e60dcfb2022077a0d411c306726c34e67622d2c4ad31b0b90a0`.)
- Configuration stores `service-user` and `ticket-file` at context offsets
  `0x128` and `0x138` (configuration dump `FUN_0041d110`; command-context copy
  `FUN_004122e0`). Black-box tests against official `p4d` security level 3
  showed the crypto challenge names the command's user, so a service-user
  ticket is accepted only for that service user. (REA evidence
  `ev_4d69532904959f570217860f6f5ecab778d1ca9970346cb00a57db487b63a6c4`.)
- The reference errors `Invalid response from broker trigger`,
  `Invalid action`, `Broker error executing`, and
  `Authentication at broker failed!` are reproduced verbatim.

## Tests

Unit coverage (51 broker tests at this revision) includes:

- Configuration grammar, reference-mandatory settings, per-handler
  `checkauth`, strict booleans, action-specific required parameters, altserver
  destination validation, and first-match policy behavior.
- Reference flag-list parsing and short/long flag matching (including `-al`
  satisfying `-a` and `-l`).
- Trigger response validation: accepted `PASS`/`REJECT`/`RESPOND`/`REDIRECT`/
  `CONTINUE`, case sensitivity, required message/altserver, unknown actions,
  and the exact invalid-response wording.
- Trigger request rendering, field order, `maxPerm`, argument count, and
  percent-encoding of non-printable arguments.
- Ticket-file parsing (current and legacy layouts), service-ticket selection,
  and the ticket challenge-response vector captured from the official client.
- Inbound mutual TLS generated at test time with `openssl`: a mapped
  certificate is accepted, a missing or wrong-CA certificate fails the
  handshake before any upstream connection, an unmapped certificate keeps the
  ticket fallback, and a mapped certificate cannot claim another user. The
  suite skips these cases with a clear message when `openssl` is absent.
- Debug-level parsing and the shared frame stream.

Manual interoperability checks performed against:

- ForceCraft server with `fcc` and official `p4`: plain pass-through, reject,
  respond, redirect with notice, trigger PASS/REJECT/RESPOND/REDIRECT/CONTINUE,
  JSON filter reject, flag matching, and `checkauth`.
- Official `p4d` 2025.2 at security level 3: pass-through with a client ticket,
  `checkauth` success with a valid ticket, `checkauth` failure with no ticket
  (`Authentication at broker failed!`), `service-user` challenge answered from
  `ticket-file`, and fail-closed behavior with a missing ticket file.
- The shipped `p4broker` 2025.2 was used as the behavioral oracle for trigger
  request fields, response validation strings, `checkauth`, and service-user
  ticket semantics.
