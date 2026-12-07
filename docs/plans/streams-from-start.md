# Streams from the start — plan

Issue: #21. Status: `[FIXED]` plan; S1–S8 are implemented, gated and recorded
in evidence (last refreshed 2026-12-07).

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
  saves (S3), depot/local-tree populate (S4), the GUI stream surface (S5),
  CLI/GUI creation parity (S6), the operator runbook (S7) and the fresh-server
  acceptance gate (S8, evidence EV-010 641–650) are implemented and gated.
- A stream workspace receives a generated view. The client reads the stream
  specification with `stream -o`, renders its `share`/`import`/`exclude` paths
  into `View:`, and sends the result through `client -i`; the operator does not
  hand-write the `Stream:` field or the view in the normal flow. A missing or
  malformed stream association aborts the save before the server stores a
  workspace, and `switch` updates the stored association so the next save
  regenerates the view.

## 3. Workstreams

| ID | Workstream | Rough effort | Depends | Status |
|---|---|---:|---|---|
| S1 | Stream depot + first mainline stream creation | 3–5 d | — | `[FIXED]` |
| S2 | Parent/child stream creation and validation | 2–4 d | S1 | `[FIXED]` |
| S3 | Stream-aware workspace defaults and client view | 2–4 d | S1 | `[FIXED]` |
| S4 | Populate/import an existing local tree | 3–5 d | S1, S2 | `[FIXED]` |
| S5 | GUI stream creation/edit flow | 3–5 d | S1–S3 | `[FIXED]` |
| S6 | CLI/GUI parity and evidence | 2–3 d | S1–S5 | `[FIXED]` |
| S7 | Operator runbook and troubleshooting | 1–2 d | S1–S5 | `[FIXED]` |
| S8 | Fresh-server acceptance | 1–2 d | S1–S7 | `[FIXED]` |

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

Status: `[FIXED]` (issue #162, evidence EV-010 610–614).

- Populate a new stream from an existing depot path or a local tree through the
  supported populate/import mechanics.
- Report progress/errors without partial success.
- Keep the first submitted change and stream history consistent.

The server's `user-populate` handler accepts the depot-path form, a branch
view, and the stream form (`-S stream`, optional `-P parent`, `-r` reverse,
`-n` preview, `-m max`, `-f` for deleted sources, `-d` description). It builds
the complete branch plan before touching metadata, rejects an existing target
path or an unauthorized plan, and reports the file count and the submitted
change. Archive bodies are published before the metadata commit; if any target
cannot be written, every body already published for that plan is removed and
no file or change record is stored. A concurrent writer is re-checked under the
write lock and gets the same all-or-nothing treatment.

A local tree is imported through the existing workspace mechanics: map the
workspace to the stream, place the tree under the workspace root, `add` the
files and `submit`. Tests exercise both that flow and the depot-path flow
against a real stream depot, plus a missing source, a target collision and an
archive-write failure. The live check recorded in EV-010 610–613 created a
stream depot and mainline, imported two local files, previewed and populated a
child, and confirmed that a missing source and a target collision left the
change list and archive tree unchanged.

### S5 — GUI

Status: `[FIXED]` (issue #272, evidence EV-010 378–387).

- Provide a stream creation/edit surface that mirrors S1–S3.
- Show the generated stream path and workspace view before saving.
- Do not fake unsupported stream operations; disable with a reason.

### S6 — parity and evidence

Status: `[FIXED]` (issue #164, evidence EV-010 600–607). The full fresh-server
acceptance gate is S8 (below).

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
- Keep S8 acceptance details with the gate result below; the gate passes (S8).

### S8 — acceptance

Status: `[FIXED]` (issue #166, evidence EV-010 641–650).

- A disposable server starts empty; the operator creates a stream depot,
  mainline and child, maps a workspace, submits one file and reads it back.
- The same flow works from the client and the GUI.

The acceptance run created the depot and mainline, a development child, a
stream-aware workspace and a first submit, then populated a release child from
the mainline, unloaded and reloaded a stream, deleted the leaves and refused a
parent delete. The first pass exposed that `stream -d` removed a parent while
child streams still named it; the delete handler now checks active and unloaded
children and refuses with the parent and child named, leaving the stream list
and change counter unchanged (commit `c8e6e52`, test
`stream_delete_refuses_a_parent_with_children`). The desktop Streams tab read
the same live stream list; GUI creation and CLI/GUI parity remain covered by
S5 and S6.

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
- Populate can partially copy a tree. S4 publishes archive bodies before the
  metadata commit and rolls them back on failure, so a failed copy leaves no
  stream that looks complete.
- The GUI must not claim stream copy/merge support that the server does not
  provide.

## 8. Follow-up ladder

The implementation issues will be opened from S1–S8 as separate small tasks so
the `main.rs` and GUI hotspots stay single-writer. This plan is the dependency
map; the issue ladder is created when the stream work is scheduled.
