# GUI refusal-text coverage matrix

Status: active · compiled 2026-12-10 for batch 11 (#596).

A disabled control must say why it is disabled. In this toolkit a disabled
widget does not report hover, so a tooltip alone leaves the reason unreachable;
the shell draws stable reasons as ordinary text and supplies short disabled
hover text only as a second channel for dynamic buttons. This matrix maps each
disabled family to the text the user can actually see and to the test that
holds it in place.

| Surface / control | State | Visible reason | Backing check |
|---|---|---|---|
| Preferences → Connections: IP-specific tickets | Always off | `Unavailable: the client core stores one ticket per server and user; it has no IP-specific ticket mode.` | `client_correctness_tests::disabled_controls_carry_a_visible_reason_and_cap_labels_match_constants` |
| Preferences → Connections: automatic updates | Off without a service | `PREF_UPDATE_REASON`, drawn as text under the row | `update_policy_tests::disabled_update_controls_carry_a_visible_reason` |
| Preferences → Connections: usage data | Off without an endpoint | `PREF_ANALYTICS_REASON`, drawn as text under the row | `update_policy_tests::disabled_update_controls_carry_a_visible_reason` |
| Preferences → Shortcuts: Save shortcuts | Off while the draft has an overlap | One line per duplicate/unsupported/reserved chord, plus a disabled hover hint | `client_correctness_tests::duplicate_and_reserved_shortcuts_are_visible_and_block_dispatch` |
| Preferences → Drag and Drop: diff two dropped files | Always off | `Unavailable: file-on-file drag needs a drag source, and these views use click-only hit testing.` | `client_correctness_tests::disabled_controls_carry_a_visible_reason_and_cap_labels_match_constants` |
| Preferences → Drag and Drop: move files onto a changelist | Always off | `Unavailable: moving open files onto a changelist would need internal drag routing; use the Change menu.` | same test as above |
| Preferences → Drag and Drop: directory integration | Always off | `Unavailable: directory-to-directory integration is not routed through drag; use Integrate.` | same test as above |
| Unshelve: overwrite workspace files | Always off, required behaviour | `Required: the core restores the shelf over the workspace file; choose a target and review the file list.` | same test as above |
| Unshelve: Unshelve button | Off without a loaded shelf or selected file | `Choose a loaded shelf and select at least one file to restore.` on the disabled control | `shelf_workflow_tests::unshelve_rule_and_failure_keep_the_shelf_contents` |
| Toolbar and menu commands | Off when a precondition is missing | Each entry appends busy, no selection, untracked, already open or not-connected text; entries stay out of the Tab order | `a11y_tests::disabled_toolbar_commands_explain_the_missing_precondition` |
| Context-menu entries | Off when unsupported for the object | `MenuNode::reason` is drawn in the popup and never yields an action | `context_menu_tests::unsupported_items_keep_a_reason_and_never_yield_a_click_action` |
| Search Service / Code Review menus | Always off | `FIND_SERVICE_UNAVAILABLE` / `REVIEW_SERVICE_UNAVAILABLE`, with the local search path named | `search_boundary_tests::hosted_search_and_review_services_stay_disabled_with_the_decision_reason` |
| DVCS init / clone / fetch and review actions | Always off | Decision 0008 boundary text in Repos and the action menus | `secondary_view_tests::opening_an_unsupported_row_reports_its_reason_without_a_command` |
| HTML scripting, remote links and external frames | Rejected in the sandbox | Specific refusal for each skipped construct | `html_tests::script_and_remote_references_are_stripped` |
| Language and charset controls | Off / UTF-8 only | Decision 0009 text on the Display page and in status messages | `localisation_tests::language_selector_reason_names_the_missing_catalogue` |
| Workspace archive actions | Off for an archived row | Owner/super or archived-state reason | `unloaded_surface_tests::workspace_unload_entry_is_disabled_for_an_archived_workspace` |

Dynamic buttons that become enabled after a selection are checked against a
precondition function; the matching reason is attached in the same expression
that decides `enabled`, so a state change cannot leave a silent control. The
stable rows in this table are generated from `pref_refusal_rows()` and the
adjacent reason constants in `Gui/src/main.rs`; the test module rejects an
empty or reason-less row.

The cap-bound refusals are documented separately in
[`cap-semantics.md`](cap-semantics.md), because their numbers and overflow
behaviour need one authoritative table.
