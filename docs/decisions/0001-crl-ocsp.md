# Decision 0001 — Certificate revocation stays on the local CRL

Status: accepted, 2026-12-04. Issue: #231. Supersedes no earlier record.

## 1. Question

ForceCraft checks an operator-supplied CRL file for client certificates on the
server and for upstream peers on the proxy and broker. Should it also fetch a
CRL from the distribution point named inside a certificate, and should it
implement OCSP?

## 2. What exists today

`Server/src/tls_revocation.rs` loads a local file named by
`FORCECRAFT_TLS_CLIENT_CRL` or `FORCECRAFT_SSL_CRL` (and `--ssl-crl` on the
proxy and broker). For each peer it:

- parses the file as an RFC 5280 v2 list with `rustls-webpki`;
- requires the CRL issuer to equal the peer certificate issuer;
- requires `thisUpdate` to be in the past (300 s skew) and `nextUpdate` to be in
  the future;
- rejects a leaf whose serial appears in the list;
- reloads the file when its size or modification time changes, at most every
  five seconds, and keeps the last good list when a replacement is malformed or
  unreadable.

The check runs after the normal chain or pin validation and can only add a
rejection. A listed serial is rejected even when the optional/offline override
is active. The CRL is a trust input like the CA bundle: its signature is not
independently verified, and the operator is responsible for authenticating the
file it installs.

Short-lived certificates are documented as the routine turnover control, with
the local CRL as the emergency control for the window between a compromise and
the next expiry.

## 3. Options

### A. Keep the local CRL only (chosen)

Complexity: already built and tested; no new dependency, no new I/O path, no
new configuration surface.

Failure modes: a missing, unreadable, malformed, wrong-issuer or stale CRL
fails closed unless the explicit override is set. A deleted file keeps the last
list until it expires. The operator can still forget to refresh the file, and
revocation is only as fast as file distribution.

Offline operation: works with no network at all, which matches loopback and
air-gapped deployments.

Privacy: the server contacts nothing. A certificate serial is never sent to the
CA or to a network observer during the handshake.

### B. Fetch the CRL distribution point from the certificate

Complexity: significant. It needs extension parsing for
`CRLDistributionPoints`, an HTTP client (the tree deliberately has none in the
server or client TLS path), URL policy, redirect policy, a response size cap, a
handshake-independent timeout, a cache with background refresh, a per-issuer
cache key, and a way to bound concurrent fetches. Today the CRL signature is
not verified, so a fetched list could be forged by anyone who can answer for
the URL; signature verification with the issuing CA key would have to be added
first. The cache, refresh and negative-result rules also need their own test
fixtures.

Failure modes: the distribution point is attacker-influenced data taken from a
certificate the server is still validating. A hostile or broken URL could stall
a handshake, amplify requests, or answer with a forged empty list that
suppresses a real revocation. A network partition turns every new handshake
into a decision point, so the operator needs a stale-while-error and an
offline rule that are themselves fail-closed. Blocking a TLS handshake on
network I/O is a denial-of-service surface.

Offline operation: poor by default. Every deployment needs a defined fallback,
and the fallback either reopens the stale-list problem or refuses connections
during a partition.

Privacy: the fetch tells the CA (and anyone on the path) which client
certificates the server is validating, from which address, and when. That is a
new outbound signal for a server that otherwise never calls out during a
handshake.

### C. Implement OCSP request and response validation

Complexity: higher than a CRL fetch. It needs an OCSP request encoder, response
parser and signature validation against the issuer or a delegated responder, a
nonce or freshness policy, a cache keyed by certificate and responder, a
bounded HTTP client, and a stapling path for the client verifier. rustls passes
a stapled response to the verifier, but the verifiers configured here do not
validate it, so stapling support would still require the parser and signature
checks above.

Failure modes: same handshake-stall and denial-of-service surface as a CRL
fetch, plus responder outages and "unknown" status semantics. A soft-fail
default silently disables revocation; a hard-fail default couples every
connection to a third party. Forged or replayed responses are possible without
strict signature and freshness checks.

Offline operation: worse than a CRL. An OCSP responder is a live third party;
there is no useful offline mode without a cached response, which then has the
same staleness problem as a CRL file.

Privacy: the strongest leak of the three options. Each validation discloses a
specific certificate serial to the CA's responder, and responder operators can
correlate validation with client activity and server address.

### D. OCSP stapling only

Complexity: the responder request still has to happen somewhere, and the
server or proxy would have to obtain, cache and staple a response for the
certificate it presents. The parsing and signature work from option C remains.

Failure modes: the stapling party needs network access and a refresh policy;
a missing staple is indistinguishable from a deliberately withheld one unless
the verifier hard-fails, which then reintroduces the outage coupling.

Offline operation: no better than C for the stapling party.

Privacy: the responder sees the stapling party rather than every client, which
is an improvement, but the server still calls out.

## 4. Decision

ForceCraft keeps the local CRL as its only certificate-revocation source for
this scope. It does not read or follow the CRL distribution point in a
certificate, and it does not implement OCSP requests, cached responses or
stapling. Documentation and operator guidance must not claim either.

The reasons are, in order:

1. A fetched list cannot be trusted until CRL signature verification exists, and
   adding that verification is a prerequisite, not a detail.
2. Blocking a TLS handshake on network I/O creates a denial-of-service and
   availability coupling that the current offline-capable model avoids.
3. The local CRL already covers the operational need (emergency invalidation
   inside a short lifetime) without outbound traffic or a new privacy leak.
4. Any implementation would need a local fixture and negative tests before the
   project could describe it as supported; a documented decision is cheaper and
   more honest than an untested network path.

## 5. Fail-closed rules that remain in force

- Chain or pin validation always runs first. Revocation can only add a
  rejection.
- When a CRL path is configured, absent, unreadable, malformed, wrong-issuer
  and stale material rejects the connection or stops startup.
- The optional overrides (`FORCECRAFT_TLS_CLIENT_CRL_OPTIONAL`,
  `FORCECRAFT_SSL_CRL_OPTIONAL`, `--ssl-crl-optional`) are the only way to
  continue with unusable material. They warn and never accept a serial that a
  usable list names.
- A positive revocation match wins over freshness and over the optional
  override.
- A deleted or replaced file is not a way to disable checking: the last good
  list stays enforced until it expires.
- With no CRL configured, there is no revocation check. That is a documented
  configuration choice, not a silent pass: the operator either configures a
  local file or accepts that revocation is out of scope for that listener.
- Short-lived rotation does not bypass the CRL, and the CRL cannot revive an
  expired certificate.

## 6. What remains unimplemented

- [PENDING] Following `CRLDistributionPoints` or any other certificate URL.
- [PENDING] OCSP request, response validation, caching and stapling.
- [PENDING] Independent CRL signature verification with the issuing CA key.
- [PENDING] Certificate Transparency checks.
- [PENDING] Automatic CRL refresh or distribution. The operator supplies and
  replaces the file; the process only reloads it.

None of these may be described as available until a slice adds the code, a
local test fixture, negative tests for unreachable, forged and stale input, and
evidence that names the tests.

## 7. Conditions for revisiting

Reopen this decision only if all of the following hold:

1. CRL or OCSP signature verification is implemented and tested first.
2. Network work is opt-in, uses a bounded client with explicit timeouts and a
   response size cap, and never blocks a handshake on a synchronous fetch.
3. A local test server can produce valid, forged, stale and unreachable
   responses, so the negative paths run without the public network.
4. The design states its offline and partition behaviour explicitly, including
   whether a cached list is used and when it stops being trusted.
5. The privacy cost is documented for operators, including what the responder
   or distribution point learns.

## 8. Consequences

- Revocation remains an operator task: publish, copy, replace. The runbooks say
  so and give the commands.
- Offline and air-gapped deployments keep working with no outbound calls.
- The server, proxy and broker keep no new network dependency and no new
  credential-serial disclosure.
- Emergency revocation is bounded by how fast the operator can replace the
  file, not by an immediate responder answer. Short lifetimes remain the
  routine control that makes that window small.
