# GUI cap semantics

Status: active · compiled 2026-12-10 for batch 11 (#596).

One table for the bounds that can change what the user sees. “Stops at” means
the client keeps the first N records; “reports” means an explicit notice or
status names the bound. A cap never silently drops a row, a body or an error.
The source of truth for a number is the named constant in `Gui/src/main.rs`;
this table is the human-readable alignment of the same values and the visible
text that describes them.

| Surface | Constant / bound | At or over the bound | Visible text / check |
|---|---|---|---|
| Shelf conflict preview | `SHELF_PREVIEW_MAX_ROWS` = 32 paths, `SHELF_PREVIEW_PATH_MAX_CHARS` = 512 per path | Keeps the first 32 paths and reports how many were omitted; reads only cached open/have/Files rows | `SHELF_PREVIEW_NOTE`; `client_correctness_tests::shelf_preview_reports_revision_mismatch_and_stays_bounded` |
| Find Text result rows | `FIND_TEXT_DEFAULT_MAX` = 500, `FIND_MAX_RESULTS` = 5,000 | Keeps the first rows and shows a more-results state | `FIND_TEXT_CAP_NOTE`; `find_text_tests::the_cap_keeps_the_first_rows_and_reports_more_results` |
| Find Text line and text volume | `FIND_TEXT_LINE_MAX_CHARS` = 4,096, `FIND_TEXT_TOTAL_MAX_BYTES` = 1 MiB | Clips the line prefix and keeps the first 1 MiB of match text | `find_text_text_cap_note()` formats the numbers from the constants; `find_text_tests::match_text_is_bounded_per_line_and_in_total` |
| Preview / diff payload | `FORCECRAFT_GUI_PREVIEW_MAX_MB` = 1–256, default 8 MiB | Refuses the body before loading and names the configured limit | `preview_limit_tests::preview_payload_boundary_is_inclusive_and_larger_payloads_are_refused` |
| Preview rendered text | `PREVIEW_MAX_LINES` = 5,000, `PREVIEW_MAX_CHARS` = 200,000 | Keeps a bounded prefix and reports truncation | `Preview truncated at … lines / … characters.` |
| Thumbnail cache | `THUMB_CAPS` = 256 entries / 64 MiB / 48 MP; `THUMB_MAX_SIDE` = 8,192 px | Evicts by last use, protected frame stays; refuses a source above the side or pixel limit | `thumbnail_tests::the_shipped_caps_match_the_documented_bounds` |
| Folder diff listing | `FOLDER_DIFF_MAX_RESULTS` = 2,000 paths | Stops at 2,000 and marks the result incomplete | `folder_diff_tests::folder_cap_classifies_two_thousand_entries_and_marks_the_overflow` |
| Folder diff cross-root probe | `FOLDER_DIFF_MAX_PROBES` = 32 pairs, `FOLDER_DIFF_PROBE_MAX_BYTES` = 1 MiB per side | Probes the first 32 pairs; the rest stay revision-only with a count notice | `folder_diff_tests::probe_queue_is_bounded_and_rows_beyond_it_stay_revision_only` |
| Image diff source | `IMAGE_DIFF_MAX_PIXELS` = 16 MP | Refuses before decoding and names the limit | `image_diff_tests::pixel_cap_and_format_refusals_are_explicit` |
| File/folder history | `HISTORY_MAX_LIMIT` = 5,000, `HISTORY_MAX_ROWS` = 5,000 | Requests at most 5,000 and reports stopped rows | `History is limited to … revisions` |
| Revision graph | `REVGRAPH_MAX_NODES` = 5,000 | Keeps the first 5,000 nodes and states the node limit in the canvas | `revgraph_tests::empty_canvas_distinguishes_loading_errors_and_filters` |
| Time-lapse | `TLV_MAX_REVISIONS` = 200, `TLV_MAX_BYTES` = 32 MiB, `TLV_MAX_REV_BYTES` = 8 MiB | Stops at 200 revisions or the content limit and says which bound applied | `timelapse_tests::missing_content_message_distinguishes_limit_and_loading` |
| Auto-resolve | `RESOLVE_AUTO_LIMIT` = 100 files, `RESOLVE_MAX_EDIT_BYTES` = 2 MiB | Sends the user to the Interactive page or refuses the merged editor with the byte bound | `resolve_state_tests::preview_lines_map_to_records_and_keep_every_skipped_revision` |
| Custom tools / Open With | 64 entries each; `TOOL_IMPORT_MAX_BYTES` = 2 MiB | Keeps the first 64, refuses an oversized import with the field cap | `context_menu_tests::custom_tools_are_appended_filtered_and_individually_removable` |
| HTML document | `HTML_MAX_BYTES` = 256 KiB, `HTML_MAX_LINES` = 5,000 | Refuses a larger file and names the KiB or line limit | `html_tests::document_limits_are_inclusive_at_the_documented_boundary` |
| Message of the Day | `MOTD_MAX_BYTES` = 8 KiB, `MOTD_MAX_LINES` = 200 | Keeps a bounded prefix and marks the text truncated | `motd_tests::motd_text_and_empty_state_are_bounded` |
| Command log / notifications | `ACTIVITY_LIMIT` = 100, `ERROR_LIMIT` = 100, `NOTIFICATION_LIMIT` = 60, `NOTIFICATION_STORE_LIMIT` = 80 | Oldest entries age out; a cleared error stays reviewable until acknowledged | `activity_cancel_tests::cancel_clears_queue_and_refresh_keeps_errors_reviewable` |

The cap text is checked against the constants in focused tests where a label is
user-visible. `find_text_text_cap_note()` was changed in this batch to format
the per-line and total-volume numbers from their constants instead of copying
the literals into prose, so a bound change cannot leave a stale refusal. Bounds
that are internal only (queue depth, retry windows, cache stamp limits) are not
part of this table because the user sees no cap message for them.
