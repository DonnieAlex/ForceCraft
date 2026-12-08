# Decision 0002 — No update check and no analytics by default

Status: accepted, 2026-12-06. Issue: #305. Supersedes no earlier record.

## 1. Question

Should the ForceCraft GUI ask a hosted service whether a newer version exists,
and should it collect or send usage data? If either is allowed, which endpoint
receives the request, what is disclosed, and what happens when no endpoint is
configured?

## 2. What exists today

`Gui/src/main.rs` has two checkboxes on Preferences → Connections:
"Automatically check for updates" and a usage-data opt-in. They are local UI
state only. Neither value is written to the settings store, and no command,
timer or connection path reads them. The update default was `true`, but that
was a checkbox value, not a network action.

The update entry in the Help menu and the update notice in the notification
centre call `note_update_placeholder`. That path opens the dashboard, writes a
local note and adds a dismissible notification. It does not resolve a host,
open a socket, compare versions or trust any reply. Help → What's New renders
release notes compiled into the build; `help_release_feed` returns `None` and
has no URL fallback. The Help menu disables online help and support because the
client core exposes no command for them. Message of the Day now uses the
ForceCraft-specific `motd` command recorded in decision 0011; this record does
not change that path.

There is no analytics module, queue, identifier, beacon or consent store. The
GUI depends on `eframe`, `egui_extras` and `forcecraft-client`; no update or
analytics client is part of that graph. The server exposes no version-cap or
release-feed endpoint, and the upgrade runbook is operator-driven.

## 3. Options

### A. No update check and no analytics (chosen)

Complexity: none beyond keeping the local placeholder and the disabled controls
honest.

Failure modes: users learn about a release through the project's normal release
channel, not from the application. A deployment that wants an update reminder
must watch releases itself. There is no version cap, no adoption metric and no
crash or usage telemetry.

Offline operation: complete. Loopback and air-gapped installations behave the
same as connected ones.

Privacy: no new outbound signal, no installation identifier, no version,
platform, locale, user or timing disclosure, and no third-party dependency.

### B. Opt-in update check against a configurable endpoint

Complexity: an HTTP client, URL and redirect policy, TLS validation, response
size cap, connect and read timeouts, version comparison, cache and refresh
policy, and an explicit disabled/unset state. A server-side version cap adds
another trust and configuration surface.

Failure modes: a compromised or typo-squatted endpoint can answer with a hostile
version or suppress a real one. A startup or timer check adds a network
dependency and a visible delay. A default host turns an opt-in into a silent
beacon unless the endpoint is unset by default and the check is user-initiated.

Offline operation: poor unless the check is disabled or fails open with an
explicit local reason.

Privacy: the endpoint learns an address, a version, a platform and a request
time, even when no identifier is attached. Those fields are correlatable enough
to be a tracking signal.

### C. Opt-in usage analytics

Complexity: an endpoint, a consent surface, a local queue with retry and a
retention rule, a schema for events, and a decision about identifiers,
aggregation and deletion. The privacy notice and operator guidance are part of
the work, not an afterword.

Failure modes: a bug that sends while the toggle is off is a policy violation,
not a cosmetic defect. A queue that survives a crash can send data the user
thought was discarded. Proxy and collector logs retain more than the application
intends. An identifier, however random, links events across time.

Offline operation: the queue either grows or drops; neither is free.

Privacy: this is the largest disclosure of the options. Even aggregated events
reveal feature use, version spread and deployment size.

### D. Both

The costs and failure modes of B and C add together, plus a shared consent model
and a shared error path. There is no project need that justifies that surface
today.

## 4. Decision

ForceCraft performs **no update check and no analytics collection or reporting**
in this scope. The GUI does not contact a hosted update or analytics service,
sends no beacon at startup, connect time or on a timer, installs no identifier,
and has no default endpoint.

The update action remains a local placeholder and What's New remains notes
shipped with the build. The two preference controls are disabled with explicit
reasons and default to off; they must not imply that a service exists. The
parity item that asks for an update backend stays blocked by this decision, not
by an unfinished implementation.

No hosted service, credential or endpoint is invented by this record.

## 5. Rules that remain in force

- The only outbound traffic is the server connection the user configures, plus
  an OS-level open that the user explicitly asks for from Help or a link.
  Update and analytics are not part of that traffic.
- The update action never claims a version, an "up to date" result or an
  available release. It states that no update service is configured and that no
  server was contacted.
- The usage-data control never collects, stores for sending or transmits usage
  data. Its disabled state is the policy, not a missing backend that silently
  drops data.
- Release notes are local, non-authoritative and versioned with the package.
  They are not fetched.
- Upgrades are operator-driven: verify the signed or checksummed release and
  follow `docs/upgrade-rollback.md`. The application does not orchestrate a
  download or an in-place update.
- A future update or analytics path must fail closed when its endpoint is
  unset, blank or invalid. There is no fallback host, no compiled-in default and
  no "try the project site" behaviour.
- Enabling either feature later is an explicit opt-in, off by default, with a
  user-visible reason when it is off. A server or administrator version cap, if
  one is added, can only narrow behaviour, never enable a network call the user
  did not choose.

## 6. What remains unimplemented

- [PENDING] Update check, version comparison, release feed and notification of
  an available release.
- [PENDING] Server or administrator version cap and a disabled-check policy.
- [PENDING] Usage-data consent, collection, queue, aggregation and reporting.

None of these may be described as available. A future slice must add the code,
an unset/off test, a local fixture that does not use the public network, and
documentation of what the endpoint learns before the feature can be called
supported.

## 7. Conditions for revisiting

Reopen this decision only if all of the following hold:

1. The endpoint is explicit configuration with no default host, and an unset,
   blank or invalid value disables the feature instead of selecting another
   destination.
2. The feature is off by default, user-initiated and testable in the disabled,
   unset and enabled states. A startup or background check is not the default.
3. The client is bounded: explicit connect and read timeouts, a response size
   cap, a redirect policy, TLS validation and no blocking of the UI thread.
4. The privacy section names exactly what is sent and what the receiver can
   infer, and no identifier is added without a separate decision.
5. A local test server produces valid, unreachable, malformed and oversized
   responses so the negative paths run without the public network.
6. Release and upgrade documentation states how a user or operator disables the
   feature and what still works while it is off.

## 8. Consequences

- Offline and air-gapped installations keep working with no update delay and no
  outbound call.
- There is no usage metric to guide prioritisation; feedback comes from issues,
  operator reports and release adoption observed outside the application.
- There is no privacy leak, no consent ambiguity and no new third-party
  dependency.
- Users upgrade deliberately through the release channel, and the application
  never downloads or installs code on its own.
