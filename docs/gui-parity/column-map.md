# GUI per-view column map

Status: active · compiled 2026-12-10 for batch 13 (#598).

This map names the columns each primary view can draw, the stable id used in
the saved layout and the value source. It was compiled from live rows on a
disposable server, not from a static schema dump: the twelve primary frames
and four optional-column frames are published as
[`evidence/EV-010/column-map-primary.png`](evidence/EV-010/column-map-primary.png)
and [`column-map-optional.png`](evidence/EV-010/column-map-optional.png), with
the capture commands in EV-010 1417 and the per-surface notes in 1418-1423.
Earlier full-size live frames remain the authority for rows not repeated in
this pass (318-327, 849-858, 1217-1226, 1368-1369 and 1372-1373).

`Default` means the column is on in a fresh layout. `Optional` means it is
off by default so existing layouts do not reflow; a user can enable it in the
header chooser. `Unavailable` means the reply has no data for it, so the
column is visible with a reason but never invents a value. Widths are in
pixels and the flex column absorbs the remaining pane width.

| View (tab / label) | Stable key | Live row used in this pass | Columns (id — label — state; source) |
|---|---|---|---|
| Files / Files in Folder | `files` | `hello.txt` #2/2, 52 bytes, TXT; `main.rs` #1/1; `readme.md` #1/1 | `file` File default; `revision` Revision default; `date_modified` Date Modified default; `size` Size default; `ext` Ext. default; `filetype` FileType default; `depot_location` Depot Location default; `have_revision` Have Revision default; `revision_status` Revision Status default; `pending_action` Pending Action default; `latest_changelist` Latest Changelist default; `local_path` Local Path default; `checked_out_by` Checked Out By default; `locked` Locked default. Revision is the listing revision; have/revision status and pending action come from `user-opened`/have rows; Date Modified and Size describe the mapped workspace file and stay empty when it is absent. |
| Pending / Pending Changelists | `pending` | default change, user `accept`, 1 file, client `accept-ws`, no shelf | `change` Change default; `user` User default; `description` Description default (flex); `files` Files default; `client` Client optional; `stream` Stream optional; `jobs` Jobs optional; `shelved` Shelved optional. The optional values are filled from the existing change, client and shelf replies; blank cells are not guessed. |
| Submitted / Submitted Changelists | `submitted` | change 2, 10/12/2026, `accept`, "Seed second revision", client `accept-ws` | `change` Change default; `date_submitted` Date Submitted default; `submitted_by` Submitted By default; `description` Description default (flex); `client` Client default; `stream` Stream optional; `jobs` Jobs optional; `shelved` Shelved unavailable with the reason "Submitted changes are not shelves; the changes reply carries no shelf state for them." |
| History / History | `history` | `//depot/src/hello.txt` #1 and #2 in the Log read-back | List mode: `change` Change default; `date_submitted` Date default; `submitted_by` User default; `client` Client default; `description` Description default (flex); `files` Files default. The per-file layout uses its own `historyfile` setting and its live column set is Revision, Changelist, Date Submitted, Submitted By, FileType, Action and Description (468-477). |
| Workspaces / Workspaces | `workspaces` | `accept-ws`, 10/12/2026, owner `accept` | `workspace` Workspace default; `date_accessed` Date accessed default; `owner` Owner default; `host` Host default (flex); `root` Root default; `stream` Stream optional; `options` Options optional. Stream and Options fill only after the `user-client -o` spec reply. |
| Streams / Streams | `streams` | `//streams/main` mainline and `//streams/tasklet` task | `stream` Stream default; `stream_root` Stream Root default; `parent` Parent default; `type` Type default; `description` Description default (flex); `owner` Owner optional; `date` Date optional; `options` Options optional. The optional three come from `user-streams --meta`; an empty token renders as unknown (1368-1369). |
| Branch Mappings / Branches | `branches` | `BR-1`, 10/12/2026 | `branch_mapping` Branch Mapping default (clipped to "Branch Ma..." in the 1600 px frame); `date_accessed` Date accessed default; `owner` Owner default (flex). |
| Labels / Labels | `labels` | `LAB-1`, 10/12/2026 | `label` Label default; `date_accessed` Date accessed default; `owner` Owner default (flex). |
| Jobs / Jobs | `jobs` | `JOB-001`, open, `accept`, "Screenshot seed job" | `job` Job default; `status` Status default; `date` Date default; `user` User default; `description` Description default (flex). A saved job view may install its own column order/width/visibility over this schema (1372-1373 and 1421); sort stays per tab. |
| Groups / Groups | `groups` | `accept-group`, owner `accept` | `group` Group default; `owners` Owners default; `users` Users default; `subgroups` Subgroups default; `description` Description default (flex). Owners/users/subgroups are filled from the group specs after the name listing. |
| Stream Graph / Stream Graph | `streamgraph` | no table; nodes labelled mainline/task in 448-457 | No table columns. The view has a picker, a text/name filter, zoom and node details. |
| Dashboard | not a tab | widget counts from the current session | No table columns. The dashboard is a widget surface; its counts are refreshed from the active view and named commands. |

The remaining tab keys — `remotes`, `repos`, `gitrefs` and `html` — have their
own schemas in the source and were not part of the live primary set. Repos,
Git References and Remote Mappings keep their documented unsupported states;
no fake rows are drawn for them.

Layout keys use the form
`ui.view.<tab>.columns=<id>:<width>:<visible>;...`, stored in display order;
unknown ids are dropped and schema additions are appended with defaults. The
legacy positional `ui.view.<tab>.cols` and numeric sort values are read and
migrated on the next save. The full key map, including saved-filter and
connection-scoped job-view keys, is in [`ui-state-keys.md`](ui-state-keys.md).
