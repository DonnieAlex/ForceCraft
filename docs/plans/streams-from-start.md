# Streams from the start — plan

Issue: #21. Status: `[PENDING]` plan; S1–S3 and S5–S7 are `[FIXED]`, and S4
and S8 remain `[PENDING]`.

## 1. Goal

A fresh server can create a stream depot, a mainline stream, a child stream, a
workspace mapped to it, and the first submitted change without hand-editing
specifications. The existing stream storage, import/populate semantics and
merge/copy validation stay in place; this plan covers the creation workflow and
the first-use defaults, not a stream-storage rewrite.

## 2. Current state

- Stream depots and stream specs are stored and edited; `stream -o`/`-i`/`-d`,
  `streams`, `switch` and stream-generated client views exist.
- Import/populate validation exists for stream paths.
- Stream depots and mainlines (S1), child streams (S2), stream-aware workspace
  saves (S3), the GUI stream surface (S5) and CLI/GUI creation parity (S6) are
  implemented.
- What remains is the populate/import follow-up (S4) and the fresh-server
  acceptance gate (S8). The operator runbook is S7.
- A fresh workspace can be pointed at a stream from the client; the operator
  supplies the `Stream:` field and the client writes the generated view.

## 3. Workstreams

| ID | Workstream | Rough effort | Depends | Status |
|---|---|---:|---|---|
| S1 | Stream depot + first mainline stream creation | 3–5 d | — | `[FIXED]` |
| S2 | Parent/child stream creation and validation | 2–4 d | S1 | `[FIXED]` |
| S3 | Stream-aware workspace defaults and client view | 2–4 d | S1 | `[FIXED]` |
| S4 | Populate/import an existing local tree | 3–5 d | S1, S2 | `[PENDING]` |
| S5 | GUI stream creation/edit flow | 3–5 d | S1–S3 | `[FIXED]` |
| S6 | CLI/GUI parity and evidence | 2–3 d | S1–S5 | `[FIXED]` |
| S7 | Operator runbook and troubleshooting | 1–2 d | S1–S5 | `[FIXED]` |
| S8 | Fresh-server acceptance | 1–2 d | S1–S7 | `[PENDING]` |

### S1 — depot and mainline

- Create a stream depot and its mainline stream as one operation, or provide a
  guided two-step flow with a safe retry.
- Validate the depot name, stream name, depth, parent field and depot path.
- Default the mainline path to `//<depot>/main` and the workspace view to that
  stream.
- Keep manual `depot -i` and `stream -i` behavior unchanged.

### S2 — parent/child

- Create a child stream from a parent with a validated path and depth.
- Reject parent/depth/path mismatches with a clear reason.
- Support copy/merge validation against the same parent rules already used by
  the stream engine.

### S3 — workspace defaults

Status: `[FIXED]` (issue #161, evidence EV-010 598–599).

- A workspace created for a stream receives a generated view, not a hand-edited
  `//depot/...` view.
- Switching or reopening the workspace keeps the stream association.
- A non-stream workspace keeps the existing manual mapping behavior.

The client reads the existing stream specification with `stream -o`, renders
the `share`/`import`/`exclude` paths into `View:`, and sends the resulting
`client -i` form. A missing or malformed `Stream:` aborts the save before the
server stores a workspace. `switch` continues to update the stored association;
the next save regenerates the view from that stream.

### S4 — populate/import

- Populate a new stream from an existing depot path or a local tree through the
  supported populate/import mechanics.
- Report progress/errors without partial success.
- Keep the first submitted change and stream history consistent.

### S5 — GUI

Status: `[FIXED]` (issue #272, evidence EV-010 378–387).

- Provide a stream creation/edit surface that mirrors S1–S3.
- Show the generated stream path and workspace view before saving.
- Do not fake unsupported stream operations; disable with a reason.

### S6 — parity and evidence

Status: `[FIXED]` (issue #164, evidence EV-010 600–607). The full fresh-server
acceptance gate remains S8.

- CLI and GUI create the same depot/stream/workspace and submit the first file.
- Numbered evidence covers the fresh-server flow, a child stream and populate.
- Parity cases are added without changing existing wire messages.

The two creation surfaces were compared on one disposable stream depot. The
terminal client used `stream -o -t development -P <parent> <target>` and sent
the server template back unchanged; the desktop client loaded a candidate
template and applied the same Parent/Type presets before saving. Their read-back
specs matched in parent, type, description, owner, options, parent view, path
rules and depth; only the operator-chosen stream name and its derived short
`Name` differed. The edit, populate, unload/reload and leaf-delete paths were
also exercised from both clients.

The desktop child candidate was one level too deep (`<parent>/newstream`), which
the server rejects whenever parent and child must share the depot depth. It now
comes from the shared `forcecraft_client::stream::child_candidate` helper, and
a new stream's short `Name` follows its `Stream` path through
`forcecraft_client::stream::short_name`. The focused parity tests are
`gui_child_template_renders_the_same_identity_as_the_cli_template` and
`proposed_child_target_keeps_the_parent_depth` in the GUI crate, plus the shared
helper tests in the client crate. No wire message or field changed.

### S7 — runbook

Status: `[FIXED]` (issue #165). The operator procedure is
[`../streams-runbook.md`](../streams-runbook.md).

- Document the fresh-server stream setup, parent/child naming, populate and
  common validation errors.
- Cover permissions, backup/restore and upgrade checks for a stream server.
- Keep S4 populate details marked `[PENDING]` until that workstream is gated.

### S8 — acceptance

- A disposable server starts empty; the operator creates a stream depot,
  mainline and child, maps a workspace, submits one file and reads it back.
- The same flow works from the client and the GUI.

## 4. Ownership and hotspots

- `Server/src/main.rs` — S1/S2/S4 handlers and tests; one writer at a time.
- `Client/src/session.rs` / CLI — S3/S6.
- `Gui/src/main.rs` — S5/S6.
- Docs — S7.
- The metadata store interface is off-limits; stream creation uses the existing
  depot/stream records.

## 5. Dependencies and release order

1. S1 lands first; it defines the default path and names.
2. S2 and S3 can run beside each other after S1, but the `main.rs` hotspot is
   single-writer.
3. S4 needs S1/S2; S5 needs S1–S3; S6/S7 follow; S8 is the gate.

## 6. Acceptance checks

- A fresh root has no manual spec editing in the happy path.
- Invalid depot/stream/parent/depth/path combinations fail before mutation.
- Existing manual spec flows and non-stream workspaces are unchanged.
- The first submit and a read-back succeed from CLI and GUI.
- Stream evidence is numbered and linked from the GUI parity board.

## 7. Risks

- Stream path semantics are easy to get subtly wrong; validate once in a shared
  helper rather than in each handler.
- Populate can partially copy a tree; the failure path must not leave a stream
  that looks complete.
- The GUI must not claim stream copy/merge support that the server does not
  provide.

## 8. Follow-up ladder

The implementation issues will be opened from S1–S8 as separate small tasks so
the `main.rs` and GUI hotspots stay single-writer. This plan is the dependency
map; the issue ladder is created when the stream work is scheduled.
