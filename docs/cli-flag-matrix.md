# CLI startup flag and error-text matrix

Status: active · recorded 2026-12-10 · issue #597 · evidence EV-010 1407–1416.

This document records the narrow startup-help pass over the shipped
compatibility surface for the server, proxy and broker. Only flag tokens and
short functional literals were compared. Help paragraphs, explanatory prose and
diagnostics from embedded libraries were not retained; the ForceCraft
implementation remains the source of all wording here.

## 1. What was compared

- **Observed surface:** the option names printed by the three startup-help
  paths and the short error phrases that scripts can select. An observed name
  establishes a compatibility token, not a claim about handler behavior.
- **ForceCraft surface:** `Server/src/main.rs` (`SERVER_HELP`,
  `parse_server_cli`), `Server/src/proxy.rs` (`ProxyConfig::apply`,
  `print_usage`, `startup_banner`) and `Server/src/broker.rs` (`BrokerCli`,
  `print_usage`, `startup_banner`).
- **Decision rule:** an option is either accepted with the same token, or
  refused with a named reason before a listener opens. Silently accepting and
  ignoring a token is never recorded as parity.

A `†` marks a token that is an extension of the compatibility surface and is
not claimed as matched behavior.

## 2. Server startup flags

### Accepted with the same token

`-r`, `-p`, `-L`, `-J`, `-A`, `-q`, `-d`, `--daemonsafe`, `-f`, `-i`, `-n`,
`-v`, `-N`, `-C1`, `--pid-file[=FILE]`, `-jc`, `-jj`, `-jd`, `-jv`, `-z`, `-Z`,
`-h`/`--help`, `-V`/`--version`.

The `-J off` spelling is accepted as the no-journal value. `-jc`, `-jj`, `-jd`
and `-jv` keep their checkpoint and journal meanings; `-z`/`-Z` are accepted
only alongside a checkpoint or journal mode, as in the existing behavior.
ForceCraft-only `--pid-file` is marked `†` where it extends the observed form.

### Refused with a named reason

The observed startup-help pass also names the options below. They are now
refused by name, with an original reason, instead of falling through to the
generic unknown-option error:

| Token group | Tokens | Reason summary |
|---|---|---|
| Separate services | `-a`, `-g`, `-t`, `-u` | No separate authentication, change-number or remote-service route; replication uses the explicit follower surface. |
| Checkpoint and replay variants | `-b`, `-jcp`, `-jcpm`, `-jdp`, `-jdpm`, `-jr`, `-jrc`, `-jro`, `-jrp`, `-jvp`, `-jvv`, `-jvvp` | The store has one checkpoint/journal path and no live journal replay; supported modes are `-jc`, `-jj`, `-jd`, `-jv`. |
| Table commands and raw store tools | `-c`, `-cshow`, `-Fm`, `-Fs`, `-k`, `-K`, `-xj`, `-xv`, `-xvU`, `-xx`, `--fieldname`, `--jfield`, `--limit`, `--show-realtime` | The SQLite store exposes these operations through administration commands and `admin verifymeta`, not raw table or checkpoint-history switches. |
| Identity, type and certificate setup | `-Id`, `-P`, `-R`, `-m`, `-s`, `-S`, `-xD`, `-Gc`, `-Gf`, `-xi`, `-xu` | Server identity and type belong to the server specification or configuration; certificate generation belongs to the proxy and broker commands. |

The full per-flag reason strings live in `REFUSED_STARTUP_OPTIONS` in
`Server/src/main.rs` and are listed in `SERVER_HELP`. The focused test
`observed_startup_flags_are_accepted_or_refused_by_name` checks every entry.

## 3. Proxy startup flags

Every flag token in the narrow startup-help pass is accepted by this
implementation: `-d`, `-f`, `-i`, `-q`, `-c`, `-R`, `-h`/`-?`, `-V`, `-r`,
`-p`, `-t`, `-e`, `-u`, `-v`, `-L`, `-Gc`, `-Gf`, `-l` with optional `-s`,
`-m1`–`-m3`, `-xD` with an optional id, `--cache-purge`, and the `-v` tunables
`lbr.stat.interval`, `proxy.monitor.level`, `proxy.monitor.interval`,
`net.maxfaultpub`, `lbr.proxy.case`, `proxy.clearcachethresh`.

`P4POPTIONS` is applied before the explicit command line, which wins on a
repeated flag. Attached short values such as `-e1M` and `-m2` are accepted.
TLS options, cache-fault coordination and the size-based eviction switches are
ForceCraft extensions (`†`) beyond the observed help tokens; their scope is
recorded in EV-010 1387–1396 and the TLS decision document.

No observed proxy token is refused in this pass. An unrecognized option still
fails with a named error before a listener opens.

## 4. Broker startup flags

Every observed broker token is accepted: `-C`, `-c FILE`, `-d`, `-f`, `-h`,
`-q`, `-V`, `-v`, `-Gc`, `-Gf`. `P4BROKEROPTIONS` is applied before the
explicit command line, which wins on a repeated flag. Configuration,
identity enforcement, trigger handlers and TLS options are covered by EV-010
1387–1396. No observed broker token is refused in this pass; an unrecognized
option is named and fails before a listener opens.

## 5. Error-text comparison

Only short functional phrases were compared. The ForceCraft sentences are
original and keep the value, unit and scope that a script needs.

| Case | Observed functional token | ForceCraft wording anchor | Decision |
|---|---|---|---|
| File-size quota | `maximum file size`, `Maximum file size exceeded` | `maximum file size is N bytes`, `upload exceeds the maximum file size of N bytes` | Shared token kept; sentence is original. |
| User/depot quota | `quota` | `Submit failed: user '…' would use … bytes; the quota is … bytes.` and the depot form | Shared token kept; scope attribution is ForceCraft prose. |
| Length limit | `internal length limit` | Bounded validation errors name the field and the limit in ForceCraft prose | Functional concept kept; no copied sentence. |
| Frame cap | `frame size`, `frame limit` | `blob chunk exceeds the 64 KiB frame limit`, `forwarded frame exceeds the size cap` | Shared concept and numeric cap kept; no copied sentence. |
| Option bounds | `expected 1, 2, or 3` for the monitor level | `invalid -m level '…' (expected 1, 2, or 3)` | Bounded values kept; error sentence is original. |

The narrow pass explicitly excluded diagnostics that belong to embedded
libraries rather than CLI behavior: regular-expression syntax and automaton
errors, protobuf size errors, debug-information readers, allocator and buffer
messages, TLS library error text and operating-system error strings carried
inside those libraries. Their presence in a shipped artifact says nothing about
the command-line surface, so no comparison or test depends on them. The focused
test `cli_limit_errors_keep_the_shared_functional_tokens` asserts that
CLI-authored errors contain none of those library-origin phrases.

## 6. Startup banner and language labels

The observed proxy and broker startup notices are a single line containing a
name token and a `starting` marker. ForceCraft prints one line on stderr
instead: `forcecraft-proxy: listening on … -> … (cache …)` and
`forcecraft-broker: listening on … -> … (N rule(s))`. Both are suppressed by
`-q`. The comparison records line count, stream and endpoint attribution; the
expressive sentence is not copied. The helpers `startup_banner` in each module
are covered by focused tests.

The language and encoding pass compared only the accepted value tokens:
`en`/`C`/`POSIX` for language names and `utf8`/`utf-8` for character sets.
ForceCraft still accepts those spellings; #676 extends the bounded character
set with ISO-8859-1 spellings (`iso8859-1`, `iso-8859-1`, `latin1`, `latin-1`)
and wire marker `2`, while other values are refused before connecting with an
original sentence naming the supported set. The English-only catalog boundary
is unchanged. Help labels use `-L, --language NAME`, `-C, --charset NAME` and
`-Q, --command-charset NAME`; the test
`observed_language_and_encoding_tokens_keep_original_labels` pins the tokens
and the original wording.

## 7. Residual

- The observed option pass establishes names and a few short literals, not
  handler-level equivalence. Refused flags are documented divergences, not
  implementations.
- No live peer was driven through every accepted flag in this batch; the
  matrices are parse-level and the existing loopback tests cover the runtime
  paths.
- Library-origin diagnostics remain outside the comparison by design.
- Later batches keep their own evidence numbers; this batch stops at 1416.
