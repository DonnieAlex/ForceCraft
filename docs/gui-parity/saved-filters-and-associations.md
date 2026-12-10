# Saved-filter naming and association boundaries

Status: active · compiled 2026-12-10 for batch 13 (#598).

This note answers two questions that a settings fixture alone cannot: what a
valid saved-filter name is, and which view or connection a saved record belongs
to. It describes the ForceCraft implementation at this head; no product
behavior changed in this documentation lane. The live checks behind it are
EV-010 1418 (tab keys), 1419 (association menu state), 1420 (per-profile
notifications) and 1421 (a saved job view with a status filter).

## Saved view filters

A named filter lives under `ui.filters.<tab>.<name>` and the last applied name
under `ui.filters.<tab>.last`. `<tab>` is the stable view key from
[`ui-state-keys.md`](ui-state-keys.md), so a Pending filter is not a Submitted
filter and a filter saved on History is not reused by Workspaces. Only the
fields in that view's vocabulary are restored; an unknown field is dropped by
the per-view clamp rather than silently changing the row set.

Name rules, enforced both when saving and when loading:

- non-empty after trimming, with no leading or trailing whitespace;
- at most 80 characters, with no control characters;
- case-insensitive duplicates are rejected, so one name selects one record;
- at most 50 named filters per view; the UI refuses the next save with the
  visible cap reason.

The key's name component escapes every byte except ASCII letters, digits,
`-`, `_` and `.` as `%XX`. The reserved suffix `last` is itself escaped to
`%6Cast`, so a filter named `last` cannot collide with the marker. Malformed
percent escapes, control characters and invalid UTF-8 decode to nothing and
the record is skipped. The filter value uses the same compact row encoding as
the live filter bar, with `\`, `|` and newline escaped inside values. A
missing or unknown `last` marker leaves the view unfiltered.

Limits observed in earlier live runs: saving, renaming, deleting and reapplying
a named Pending filter survive a kill/relaunch (278-287); the filter builder
either filters rows or states that it is ignored (174-180); the capped name
and malformed-key paths are covered by the focused settings tests. This lane
loaded a fixture rather than clicking through the builder.

## Saved job views and their connections

A job view is a named query under
`ui.jobviews.v1.<conn>.view.<name>` with an optional column bundle at
`ui.jobviews.v1.<conn>.cols.<name>`. The connection component is
`server|user|client`, with each component escaped the same way as a filter
name but also allowing `/`, `\` and `:`. The separators are literal `|`.
A view saved for one endpoint, user and client triple is therefore not read
for another, and switching profiles cannot borrow another server's query.
`ui.jobviews.version` gates the whole store: a future incompatible schema is
ignored rather than half-applied.

The live 1421 fixture used the single condition `status|is|open` with the
`last` marker; the frame showed `user-jobs -m 2000 -e status=open`, two open
rows and the closed row excluded. A saved view may carry its own column order,
widths and visibility; without a valid bundle the global Jobs layout stays as
the fallback, and sort order is still per tab. The Pending bridge stores
`ui.jobviews.v1.<conn>.pending=<name>|<changes>` and attaches the named rows
only to the listed pending changelists; it does not mutate jobs or changes on
the server.

Job-view names use the same 80-character, no-control, no-surrounding-space
rule and the same `%XX` key escaping, with a 30-view cap and a 12-row,
256-character-per-value bound. Duplicate, empty and malformed records are
skipped in sorted key order, so a hand-edited settings file cannot make the
outcome depend on map iteration order.

## Association boundaries

- **File associations are per user and opt-in.** The shipped helper registers
  a user-level desktop entry for the current user; it does not write system
  directories, claim every MIME type or install a third-party handler. Linux X11 is
  the exercised path; Windows and macOS have no registration fragment in this
  build (P2-12, 558-567 and 789-798).
- **File-menu association controls are explicit.** The 1419 frame shows
  "Manage Associations..." enabled and "Register File Associations With th..."
  greyed and clipped at the default width. The reason for a disabled
  association action is carried by the refusal matrix, not by a hidden tooltip
  on a disabled widget.
- **Open With choices are per extension.** `ui.openwith.v1.<ext>` remembers one
  launcher and argument template for a lower-case, bounded extension, with
  each value escaped independently. `ui.openwith.default_ext` and
  `ui.openwith.default_on_open` decide whether Open or double-click uses it;
  nothing is registered with the desktop for those choices.
- **Notification state is per profile.** `ui.notifications.v1.<profile>` keeps
  dismissed and read ids under the escaped server/user/client profile, so a
  dismissal in one connection does not hide a notice in another (488-497 and
  1420).
- **No persisted association or filter is authoritative.** All four families
  above are presentation state in the local settings file. The server owns
  every depot, job, changelist, stream and workspace record; saving a filter
  or associating an extension sends no command and changes no server data.
