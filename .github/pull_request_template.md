Closes #

## Goal


## Non-goals / scope

- 

## Files owned

- 

## Dependencies

- Depends on:
- Blocks:

## Verification

- Targeted local checks (agent):
- CI: individual PR checks are **not** run. The orchestrator includes this PR
  in the next build round and dispatches the build on the round branch.
- Round result (orchestrator):
  - `build run --ref round/<date>`:
  - `cargo test --workspace` / release bins / GUI:
  - client parity / server parity:

## Evidence

- `docs/gui-parity/evidence/EV-010/...`

## Risks / residuals

- 

## Review checklist

- [ ] Diff stays inside `owns`; no off-limits edits.
- [ ] No roadmap/status document edits (`docs/plans/*`,
      `docs/gui-parity-roadmap.md`, `docs/server-usability-roadmap.md`,
      `docs/gui-parity/*`, `PARITY.md`). A stale claim is reported in `READY`
      for the orchestrator's batched refresh.
- [ ] No secrets, vendor code or copied assets.
- [ ] Failure paths and compatibility considered.
- [ ] Full gate recorded above.
