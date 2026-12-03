# Streams from the start — plan

Issue: #21. Status: `[PENDING]` plan; implementation follows the ladder below.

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
- What is missing is the guided creation path: the first mainline stream, a
  depot and stream created together, parent/child defaults, a workspace whose
  view is generated from the stream, and a GUI surface for the same flow.
- A fresh workspace can still be pointed at a stream, but the operator has to
  create and edit each spec manually and choose a valid stream path.

## 3. Workstreams

| ID | Workstream | Rough effort | Depends |
|---|---|---:|---|
| S1 | Stream depot + first mainline stream creation | 3–5 d | — |
| S2 | Parent/child stream creation and validation | 2–4 d | S1 |
| S3 | Stream-aware workspace defaults and client view | 2–4 d | S1 |
| S4 | Populate/import an existing local tree | 3–5 d | S1, S2 |
| S5 | GUI stream creation/edit flow | 3–5 d | S1–S3 |
| S6 | CLI/GUI parity and evidence | 2–3 d | S1–S5 |
| S7 | Operator runbook and troubleshooting | 1–2 d | S1–S5 |
| S8 | Fresh-server acceptance | 1–2 d | S1–S7 |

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

- A workspace created for a stream receives a generated view, not a hand-edited
  `//depot/...` view.
- Switching or reopening the workspace keeps the stream association.
- A non-stream workspace keeps the existing manual mapping behavior.

### S4 — populate/import

- Populate a new stream from an existing depot path or a local tree through the
  supported populate/import mechanics.
- Report progress/errors without partial success.
- Keep the first submitted change and stream history consistent.

### S5 — GUI

- Provide a stream creation/edit surface that mirrors S1–S3.
- Show the generated stream path and workspace view before saving.
- Do not fake unsupported stream operations; disable with a reason.

### S6 — parity and evidence

- CLI and GUI create the same depot/stream/workspace and submit the first file.
- Numbered evidence covers the fresh-server flow, a child stream and populate.
- Parity cases are added without changing existing wire messages.

### S7 — runbook

- Document the fresh-server stream setup, parent/child naming, populate and
  common validation errors.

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
