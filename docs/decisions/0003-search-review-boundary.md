# Decision 0003 — Local search by default; hosted search and review scheduled

Status: accepted 2026-12-06, superseded in part 2026-12-13. Issue: #304.
Scope change: #677. Supersedes no earlier record.

## 0. Scope change (2026-12-13)

Hosted search and review are now accepted scope. They are tracked as epic
#677 with milestones M1-M7: index service, query API, desktop integration,
review workflow, notifications and audit, operations, and the compatibility
and security gate. The epic was parked in the backlog until the maintainer
prioritised it on 2026-12-29. M1-M4 and M6 landed as narrow, opt-in local
server state plus a client/GUI contract under #677; M7 was reviewed only as a
limited local compatibility/privacy check under the testing-only caveat in
README.md, not as a production security certification.

The local surfaces stay the default until milestone M7 passes: Find File,
`fcc grep` and the History filter remain the supported search paths, and the
hosted controls stay disabled with a visible reason. Everything below records
the reasoning that produced the original boundary and stays historically
accurate.

## 1. Question

The parity board lists a search and code-review task (P2-8). The reference
client integrates an indexed search service and a code-review service with
review actions, status badges and links. Should ForceCraft add a hosted search
or review backend, or define a smaller local boundary?

The question has two parts: what the shipped client can honestly search, and
what the desktop may do when no search or review endpoint exists.

## 2. What exists today

The core can search names and paths with `user-files`: wildcard depot patterns,
`-e` to drop deleted heads and `-m` to cap the reply. The GUI's Find File view
uses that command and adds a client-side scope, substring filter, column sort
and navigation.

The core also has `user-grep`, which scans head-revision text under a filespec.
The client exposes it as `fcc grep` with `-n`, `-i`, `-v`, `-l`/`-L` and `-e`.
It is a real content search over the server's stored text, not a local index
and not a service call. A no-match reply is an empty, successful result.

History has a client-side filter over `filelog` and `changes` rows. It narrows
what the server returned; it does not search an index.

Two review-named commands exist. `user-review` lists the submitted changes in
the server's change table. `user-reviews` sends an empty reply because the
server stores no review records. Neither command opens, updates or uploads a
review, and neither contacts a service.

The GUI has no content-result view, no review action, no review endpoint, no
credential, no HTTP client, no upload path and no retry timer. The Find dialog
shows Find File only; Find Text and Search Service are disabled with reasons.
The Search menu has no review action. No outbound destination is configured
beyond the server the user chose.

## 3. Options

### A. Local search only, hosted search and review explicitly unsupported (chosen)

Complexity: none beyond keeping the disabled controls and the CLI pointer
honest.

Failure modes: a team that depends on an indexed service or a review workflow
cannot use the desktop for it. Content search stays a CLI step. There is no
review status, comment, link or badge.

Offline operation: complete. The only traffic is the configured server.

Privacy: content goes only to the configured server. Nothing is indexed or
uploaded elsewhere, and no identifier or review token is created.

### B. Hosted search index

Complexity: an ingestion pipeline, an index store, permission filtering,
schema and ranking, an endpoint and credential model, timeouts, retries and a
result view that separates local and remote hits.

Failure modes: an index can leak content across permissions, serve stale
revisions, or report a remote hit that the user cannot open. A default host
turns a search box into an exfiltration path. Offline and air-gapped
installations lose the feature.

Privacy: the index learns file content, paths, users and query terms. That is
a much larger disclosure than the current server connection.

### C. Hosted code-review service

Complexity: an endpoint, credentials, review create/update/status actions, a
content upload path, link handling and a local cache of remote state.

Failure modes: an accidental upload of pending content, a review action that
succeeds locally while the service rejects it, or a badge that claims a remote
state the client cannot verify. A wrong endpoint can receive source content.

Privacy: changelist metadata, files and reviewer identities leave the server.

### D. Both

The costs and failure modes of B and C add together, plus a shared consent,
credential and error model. Nothing in this scope justifies that surface.

## 4. Decision

ForceCraft adds **no hosted search index and no hosted code-review service** in
this scope. The GUI does not contact a search or review endpoint, has no such
endpoint compiled in, sends no content or changelist metadata to one, and
exposes no review action that could do so.

The supported local search surfaces are:

- Find File over `user-files` (the desktop view);
- `fcc grep` over `user-grep` (the CLI content search);
- the History filter over the server's `filelog` and `changes` replies.

`fcc review` remains the local submitted-change list. It is not a review
service and does not create or update a review.

The disabled Find Text tab and the disabled Search Service and Code Review
Service menu entries carry a reason and no action. They must never dispatch a
command. The parity row stays blocked by this decision, not by an unfinished
implementation of a hidden service.

No hosted service, credential or endpoint is invented by this record.

## 5. Rules that remain in force

- The only outbound traffic is the server connection the user configures. A
  search or review feature may not add a destination without a new decision.
- A disabled search or review control names the missing service and the
  supported local alternative. It does not pretend to search or review.
- `fcc grep` output is a local server reply. It is not an index result and must
  not be labelled as a service hit.
- `review` and `reviews` must not upload content, create remote state or claim
  a review status. `reviews` staying empty is the current server behaviour.
- No background indexer, queue, retry timer or content cache may be added for
  these features.
- Adding a remote hit to a local result list later requires a separate decision
  that names the endpoint, the data sent, the permission model and the offline
  behaviour.

## 6. What remains unimplemented

- [PENDING] A desktop content-result view over `user-grep`, including line
  navigation and a bounded result cap.
- [PENDING] A hosted search index, remote results with score/source and
  permission errors.
- [PENDING] Review create/add/status actions, badges, links and a configured
  endpoint.
- [PENDING] Any remote review state cache or notification path.

None of these were available on 2026-12-06. A future slice had to add the
code, a disabled/unset test, a local fixture that does not use the public
network, and documentation of what the endpoint receives before the feature
could be called supported.

Status update (2026-12-29, #677): M1-M4 and M6 are now implemented as opt-in
local-server state (`FORCECRAFT_SEARCH_INDEX=1`, `FORCECRAFT_REVIEW_SERVICE=1`)
with a client/GUI contract gated by explicit acceptance hooks. No external
endpoint, default host, background indexer or upload path exists; hosted
desktop controls remain off by default and local search remains the default.
The live checks use disposable loopback servers only. These are experimental
building blocks under the README testing-only caveat, not a production search
or review service.

## 7. Conditions for revisiting

Reopen this decision only if all of the following hold:

1. The endpoint and credential are explicit configuration with no default
   host; an unset, blank or invalid value disables the feature.
2. The feature is off by default, user-initiated and testable in the disabled,
   unset and enabled states.
3. Local search keeps working when the remote feature is off or unreachable.
4. A review action fails closed: it either completes on the service and says
   so, or reports the exact failure without claiming a local success.
5. The privacy section names exactly what content and metadata are sent and
   what the receiver can infer.
6. A local test server produces valid, unreachable, malformed and oversized
   responses so the negative paths run without the public network.

## 8. Consequences

- The desktop stays server-only and works offline against a reachable server.
- Content search is a documented CLI step (`fcc grep`) rather than a hidden or
  fake view. A desktop result view is future work, not a claimed feature.
- Review-centric teams see the local submitted-change list but cannot open or
  update a hosted review. The gap is visible and named instead of masked by a
  placeholder button.
- There is no new dependency, credential, upload path or privacy surface.
