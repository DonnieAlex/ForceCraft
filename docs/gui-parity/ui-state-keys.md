# GUI state-key map

Status: active · compiled 2026-12-10 for batch 13 (#598).

The desktop keeps presentation state in one flat, versioned `key=value` file.
It never stores authoritative server data there: depots, revisions, jobs,
streams, workspaces and pending changes come from commands on each refresh.
This document maps the UI surfaces to their keys and names the boundaries that
were checked against live frames in EV-010 1417-1423. The source anchor is the
UI-state encoding block in `Gui/src/main.rs`; the persistence trap is covered
by 155-158, and the kill/relaunch checks by 166-169 and 298-303.

## Shell and navigation

| Surface | Key | Encoding / behaviour |
|---|---|---|
| Inner window size | `ui.window_w`, `ui.window_h` | integer pixels, best-effort restore |
| Splitters | `ui.left_width`, `ui.bottom_height` | floating-point pixels with bounds |
| Open tabs | `ui.tabs` | comma-separated stable tab keys in display order; unknown keys are dropped |
| Selected tab | `ui.current_tab` | one stable key, validated on load and clamped to the open set |
| Torn-off windows | `ui.torn`, `ui.torn.<tab>.size` | comma-separated tearable tab keys and per-child inner size |
| Active view refresh | `ui.refresh.interval` | seconds, `0` off; fixture used `1` for delayed listing captures |
| Notification read state | `ui.notifications.v1.<profile>` | `d=...;r=...` per connection profile, profile `%`-escaped |

Live check: the 1418 frame loaded eleven tab keys and selected `pending`;
the observed labels are Files in Folder, Pending Changelists, Submitted
Changelists, History, Workspaces, Streams, Branch Mappings, Labels, Jobs,
Groups and Stream Graph.

## Per-view table state

| Surface | Key | Encoding / behaviour |
|---|---|---|
| Columns | `ui.view.<tab>.columns` | `id:width:visible;...` in display order; `1` visible, `0` hidden |
| History per-file columns | `ui.view.historyfile.columns` | same encoding, used by the file history layout |
| Legacy widths | `ui.view.<tab>.cols`, `ui.view.historyfile.cols` | positional floats, load-only and migrated on next save |
| Sort | `ui.view.<tab>.sort`, `ui.view.historyfile.sort` | `id:1` ascending, `id:0` descending; new schema ids are reconciled |
| Details pane | `ui.view.<tab>.details` | `1` expanded; height is fixed, not a splitter |
| Filter editor | `ui.view.<tab>.filter` | `expanded;flags;ws;ctx;rows` with escaped values |
| History query | `ui.history.limit`, `ui.history.filters` | row cap and the from/to/user/change editor values |

`docs/gui-parity/column-map.md` lists every stable id and the live row that
occupied it. The optional-column capture enabled Client, Stream, Jobs and
Shelved on Pending, Stream/Jobs on Submitted, Stream/Options on Workspaces and
Owner/Date/Options on Streams; the live headers confirmed the map.

## Named filters and saved job views

Saved filters are **per view on this installation**. The key names the tab,
then the `%`-escaped filter name; the value is the same encoding as the view's
live filter row. A malformed record is skipped, a name collision keeps the
first sorted key, and `last` marks the filter applied at startup.

| Surface | Key | Encoding / behaviour |
|---|---|---|
| Schema | `ui.filters.version` | `1`; an incompatible value makes saved filters be ignored |
| Named filter | `ui.filters.<tab>.<name>` | `<name>` is `%`-escaped; value is `field:op:value;...` with `\`, `|` and newline escaping |
| Last applied | `ui.filters.<tab>.last` | one decoded name; unknown names fall back to no filter |
| Job-view schema | `ui.jobviews.version` | `1`; incompatible values are ignored with a Log note |
| Named job view | `ui.jobviews.v1.<conn>.view.<name>` | `field|operator|value` rows, at most 12 rows of 256 characters each |
| Job-view columns | `ui.jobviews.v1.<conn>.cols.<name>` | same column encoding as a view; absent or malformed layout falls back to the global Jobs layout |
| Last job view | `ui.jobviews.v1.<conn>.last` | one decoded name applied on startup |
| Pending bridge | `ui.jobviews.v1.<conn>.pending` | `<name>|<changes>`; the view's rows are attached to the named pending changes |

`<conn>` is the opaque, percent-encoded server/user/client triple. A view
saved on one connection is not read on another, and a malformed or empty
marker is dropped rather than applied. The 1421 fixture used
`ui.jobviews.v1.@SERVER@|@USER@|@CLIENT@.view.Open%20Jobs=status|is|open`
and its `.last` marker; the live frame showed the query
`user-jobs -m 2000 -e status=open` with two open rows and the closed row
excluded. Saved-filter naming, escaping and association boundaries are
explained with examples in
[`saved-filters-and-associations.md`](saved-filters-and-associations.md).

## Preferences, tools and dialog geometry

| Surface | Key family | Notes |
|---|---|---|
| Date and time | `ui.display.date_format`, `time_format`, `seconds`, `timezone` | applied to every view, details pane, tooltip and export; invalid persisted values fall back to OS default, 24-hour and Server |
| Palette and icons | `ui.display.theme`, `icon_mode`, `icon_scale`, `item_count` | `light|dark|system`; `automatic|custom` with a bounded 0.5-2.0 factor; count toggle on detail tabs |
| Fonts | `ui.fonts.application.*`, `ui.fonts.content.*`, `ui.fonts.log.*` | family/style/size for the three pickers; changes apply immediately |
| Shortcuts | `ui.shortcut.<command>` | saved chord; a colliding, reserved or unsupported chord is refused and not dispatched |
| Bookmarks and Go To | `ui.bookmarks.v1`, `ui.goto.*` | encoded bookmark list and dialog geometry |
| Find File | `ui.find.query`, `scope`, `scope_mode`, `exclude`, `max`, `columns`, `sort`, `asc` | local search only; `max` bounds the server listing |
| Revision graph / time-lapse / diff | `ui.revgraph.*`, `ui.tlv.*`, `ui.diff.*` | window geometry, filters, bounds and modes |
| Print / export | `ui.print.*`, `ui.export.*` | field selection and destination; no external service |
| Tools / HTML / Help | `ui.custom_tools`, `ui.tools.*`, `ui.openwith.v1.<ext>`, `ui.html.*`, `ui.help.*` | additive encoded lists, per-extension launcher and sandboxed local HTML source |

The settings file is written with load-merge-write, so an unknown key
survives an unrelated save. Values are small self-describing strings; a
missing, malformed or out-of-bounds value falls back to the built-in default
rather than aborting startup. No key stores a password, ticket, server
capability or authoritative record. Connection profiles hold server, user,
client, cwd and the insecure flag; credentials stay with the client ticket
store.
