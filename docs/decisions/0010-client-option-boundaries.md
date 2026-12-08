# Decision 0010 — Client identity, retry and language boundaries

Status: accepted, 2026-12-08. Issue: #513. Related: #473 and decision 0009.
Supersedes no earlier record.

## 1. Question

The global option surface has four remaining gaps: a client host override, a
retry count, a message-language selector and a scripting switch. Should each
become a full feature, a bounded surface, or an explicit refusal?

## 2. What exists today

- The session already has a `host` field and sends it in every command frame,
  but the value was always the machine host name. The greeting ignored the
  field and reported the machine name separately.
- A connection uses fixed transport timeouts and makes one attempt. There is no
  place where a retry could be requested.
- Messages are English literals in the client and server. The repository ships
  no translation catalog and has no message lookup layer.
- There is no embedded command language, interpreter or script state. Commands
  are a single process invocation with arguments.
- Charset behavior is fixed by decision 0009: UTF-8 only, with explicit
  refusals.

## 3. Options

### A. Host override (chosen)

Complexity: small. `-H HOST` and `P4HOST`/`FCCHOST` set one validated token on
the session configuration. The same value goes into the greeting and every
command frame, so the server reports the requested client host.

Failure modes: an empty, whitespace-bearing or control-bearing value is refused
before a connection. A host name is an identity label, not a route: changing it
does not change where the client connects.

### B. Connection retry count (chosen, bounded)

Complexity: small. `-r N` allows zero to ten extra attempts. Only a transport
timeout, an interrupted system call or a temporarily unavailable socket is
retried, and only around opening a fresh connection and greeting. A command is
sent exactly once. A timeout after the command frame has been written is
reported as non-retryable because the server may already have applied it.

Failure modes: a route that stays broken still fails after the bounded number
of attempts. A server that applies a command and then times out is not replayed;
the message tells the user to inspect state before running it again.

### C. Message-language selection (bounded, English only)

Complexity: small. `-L LANGUAGE` and `P4LANGUAGE`/`FCCLANGUAGE` accept the
spellings that name English (`en`, `en_*`, `en-*`, `C`, `POSIX`) and refuse
every other non-empty value with the no-catalog reason.

Failure modes: a user who needs translated messages must wait for a catalog
feature. The client never pretends to switch language while emitting English.

### D. Scripting switch (refused)

Complexity of a real implementation: an interpreter, a command object model,
error and exit semantics, a sandbox, documentation and a stability promise.
Accepting `--script` without that engine would be a false claim.

Failure modes of acceptance without an engine: a script that expects a
language surface silently runs as an ordinary argument list. The chosen refusal
names the missing engine and points to a shell or `-x FILE` for plain argument
lists.

## 4. Decision

- Implement the host override and carry one value through greeting and command
  frames.
- Implement a bounded retry count for pre-command connection timeouts. Never
  replay a command frame.
- Keep the visible language surface English-only and refuse other values
  before connecting.
- Refuse `--script` explicitly; do not claim a language that is not present.
- Keep decision 0009 unchanged for `-C`, `-Q`, `P4CHARSET` and
  `P4COMMANDCHARSET`.

## 5. Consequences

- `-h` documents the accepted host, retry and language values and names the
  scripting refusal.
- Tests cover host precedence, the retry bound and classification, the
  non-retryable timeout sentence, and the language and scripting refusals.
- A future translation catalog or scripting engine needs its own issue and must
  replace the refusal with a tested surface, not silently relax it.
