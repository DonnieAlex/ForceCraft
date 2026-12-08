# Decision 0011 — A server-stored Message of the Day

Status: accepted, 2026-12-08. Issue: #474. Related: #293, #305. Supersedes no
earlier record; it extends the surface described by decision 0002 without
reopening the update or analytics decision.

## 1. Question

The desktop Help menu has a Message of the Day action, but the client core has
no command that returns one. The action is therefore disabled and the roadmap
still lists Message of the Day as a Help-surface gap. Should ForceCraft keep
that gap, or should it add a command and a storage rule of its own?

## 2. What exists today

- `Gui/src/main.rs` disables the Help action, the dashboard notice and the
  Notification Center entry with a reason that the core has no command.
- The server state has no notice field, no editor and no read route for one.
- The CLI has no command that reads or writes a notice.
- Decision 0002 deliberately leaves the update placeholder and What's New
  local. It does not require Message of the Day to stay absent; it only fixes
  the rule that the application must not invent a hosted service.

There is no reference command to preserve here. This is a ForceCraft extension,
so the compatibility rule is the opposite of a protocol field: the command must
not take a name or shape that a future reference-compatible command would need.

## 3. Options

### A. A ForceCraft-specific stored notice and `motd` command (chosen)

Complexity: one small state record, one read/write command, a bounded body and
a desktop read path. The record lives with the other server metadata and
survives a restart through the normal save path.

Failure modes: a server-wide notice can be stale, and a user who expects the
notice to follow a workspace or a user will be surprised by the broader scope.
A refused write must not leave a half-saved body, and a very large body must not
be accepted only to be truncated at display time.

Offline operation: unchanged. The notice is read from the configured server;
there is no second service, endpoint or background fetch.

Privacy: the server already knows the authenticated user and the notice is
shown only inside that session. No address, version, platform or usage data is
sent anywhere new.

### B. Keep the action disabled

Complexity: none.

Failure modes: the roadmap keeps a permanent Help gap even though ForceCraft
owns both the client and the server and can store the text itself. The disabled
reason would remain accurate but the surface would never become useful.

### C. Put the text in an existing generic property and read it indirectly

Complexity: small, but the GUI and CLI would need a private property name and a
parser for a value that was designed for key/value settings rather than a
display notice.

Failure modes: a property is not a message; it has no natural empty state, no
writer identity or update time, and an administrator could change it without
understanding that the desktop renders it. This hides a product decision inside
a generic setting.

## 4. Decision

ForceCraft owns a single server-wide Message of the Day.

- The wire function is `user-motd`. The client command is `motd`.
- `motd` or `motd -o` reads the notice. Any authenticated session may read it.
- `motd -i` reads plain text from standard input and stores it. `motd -d`
  clears it. Both writes require a super user.
- The stored record keeps the text, the user that last wrote it and the update
  time. It is part of the normal server metadata save, so a restart preserves
  it and a metadata snapshot carries it.
- The body is limited to 8192 bytes and 200 lines. A write above either limit is
  refused with the exact limit; it is not silently shortened. A read of a
  legacy or hand-edited body that exceeds a limit is bounded again on the way
  out with an explicit truncation note.
- The desktop reads the notice at most once per connection session, after a
  successful connection-bearing command. The read is a queued job: it never
  gates the initial view, the menu, or the first frame.
- A non-empty notice becomes one informational, dismissible notification. The
  notice is session-scoped, so a new session may show it again, while dismissing
  it in the current session prevents the automatic notice from being recreated.
  The Help action and the notification action open the full text without
  fetching it a second time.
- An empty notice is an explicit empty state, not a fabricated server message.
  A server that does not implement the extension is treated as having no notice;
  the local dialog states the limit instead of presenting an error banner.

## 5. Rules that remain in force

- The read is server metadata from the configured connection only. There is no
  hosted message service, no default endpoint and no background poll.
- The desktop never blocks startup or a confirmation on the notice. The dialog
  is a normal window and the notice is a normal notification.
- A write is all-or-nothing: an empty body, a null byte, an oversized body or a
  body above the line cap leaves the previous notice untouched.
- The super-user check is the server's check, not a disabled desktop control.
  A client that calls the command directly receives the same refusal.
- The body is plain text. It is not a specification form and the desktop does
  not interpret markup, links or commands in it.
- The extension does not change any reference wire field, command name or
  accepted value.

## 6. What remains unimplemented

- [PENDING] A live desktop frame of the new notice and dialog. The server, CLI
  and focused GUI tests are recorded; the live window capture is not.
- [PENDING] Replica forwarding of MOTD writes. Replica reads use the stored
  metadata; a write on a replica is outside the current forwarded subset and
  must be made on the commit server.
- [PENDING] Rich text, per-user notices, expiry and a history of previous
  messages. The current record is one plain-text notice with one writer and one
  update time.

None of these may be described as available.

## 7. Conditions for revisiting

Reopen this decision if any of the following becomes true:

1. The shared protocol gains a notice field or command, in which case the
   ForceCraft command must remain a compatible alias rather than a second
   meaning for the same name.
2. Deployments need a per-user or per-workspace notice. That requires a
   separate scoping rule and a separate authorization model.
3. The desktop needs a notice that changes while a session is open. That
   requires a refresh policy and a visible distinction between a cached notice
   and a newly read one.
4. The body limit or the plain-text rule is too small for a real operator
   message. Raising either limit requires a measured display cap and a test for
   the oversized path.

## 8. Consequences

- The Help action, dashboard entry and Notification Center entry become real
  read surfaces instead of permanent disabled placeholders.
- Operators have a small, local way to greet or warn users at the next session
  without adding a service or a network destination.
- A user who does not want the notice in the current session can dismiss it.
  The next session may show it again, which is the intended reminder behavior.
- The reference command surface is unchanged; a client that does not know the
  extension simply never calls it.
