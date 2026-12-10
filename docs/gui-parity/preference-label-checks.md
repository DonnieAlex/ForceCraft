# Preference and label checks

Status: active · compiled 2026-12-10 for batch 13 (#598).

The Display and Fonts pages were opened on a live workspace through the
capture-only dialog/page hooks, and the System palette was sampled from an
isolated platform signal. The frames are
[`evidence/EV-010/preferences-display.png`](evidence/EV-010/preferences-display.png),
[`preferences-fonts.png`](evidence/EV-010/preferences-fonts.png) and the pair
`theme-system-light.png` / `theme-system-dark.png`. Environment and commands
are in EV-010 1417; the per-check notes are in 1424 and 1425. No preference
value was change-driven by a pointer or written by this lane.

## System theme change

`ui.display.theme=system` was loaded from the isolated settings fixture. One
launch with `GTK_THEME=Adwaita:light` in the caller environment produced the
light palette; a second launch with `GTK_THEME=Adwaita:dark` produced the dark
palette. The two frames differ in about 1.16 million of 1.6 million pixels,
so the sampled choice changed the whole surface rather than one widget. The
Display page states the rule: "Changes apply immediately. System follows the
desktop preference when it can be detected (GTK_THEME, COLORFGBG, the macOS
appearance or the Windows app-theme registry value); otherwise it uses Dark."
Earlier live checks 588-597 and 676-685 cover the one-process combo change,
the GNOME signal and the relaunch of an explicit Light choice.

Limit: the isolated signal was present before launch, not changed while the
window was open; a desktop with none of the named signals is indistinguishable
from the Dark fallback. Native macOS and Windows detection paths are
compile-time code, not exercised here.

## Font and icon preference labels

Display page labels observed in the frame:

- "Show item count on tabs for the detail sections" — the item-count toggle;
- "Application icon size" with "Match the display scale", "Custom size",
  "Custom factor" and 1.00 in the factor field;
- the icon note: "Icons are vectors, so the display scale already sizes them.
  Automatic keeps that size; Custom multiplies every toolbar, tab and tree
  icon. Changes apply to the next frame without a restart.";
- "Application color scheme" with Dark selected in a fresh fixture.

Fonts page labels observed in the frame:

- "Application font" with Font family, Font style and Size, then "Used by
  menus, tabs, dialogs, tables and other interface text. Changes apply
  immediately and persist for the next launch.";
- "File content font" with "Used by previews, diffs, time-lapse source and
  other file text. A fixed-width face keeps columns aligned.";
- "Log font" with "Used by the command log and its filter. Changes apply
  immediately.";
- "Show fixed sized fonts only" and "Restore Defaults".

The corresponding keys are `ui.display.icon_mode`, `ui.display.icon_scale`,
`ui.display.item_count` and `ui.fonts.application.*`, `ui.fonts.content.*`,
`ui.fonts.log.*` (see [`ui-state-keys.md`](ui-state-keys.md)). The full
function of the icon modes, font pickers and count toggle was already verified
live in 588-597, 676-685 and 763-766; this pass checks that the labels shown
at this head name the same controls and do not promise a missing service.

## Language and encoding labels

The Display page shows a disabled combo labelled "Language used for
application menus, labels and dialogs: English", followed by "Only English is
bundled: this build ships no translation catalogues, so the language selector
is disabled and no other language is pretended." Under Encoding it shows a
disabled "Set encoding for all new connections to unicode servers:" combo set
to "Unicode (UTF-8)" and the note that the client core is fixed to UTF-8
(wire charset 1), that `-C0`/`-C1` and `P4CHARSET` values naming UTF-8 are
accepted while non-UTF-8 values are refused as errors, and that no
per-connection conversion is available. The earlier 538-547 records verify
that non-ASCII server text still renders and that the date format applies
across views and exports.

Limit: no translation catalogue, language switch or per-connection charset
conversion exists, so those items stay explicitly unavailable rather than
being marked done. The visible labels are the honest boundary, not a promise
of future conversion. Only Linux X11/Xwayland was exercised for the previews
and palette detection.
