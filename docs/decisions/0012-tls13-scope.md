# 0012 — TLS 1.3 stays out of scope for this batch

Status: active. Recorded 2026-12-10.

## Observed surface

The shipped compatibility surface contains TLS 1.3 literals. The ForceCraft
implementation currently builds its inbound listeners with a TLS 1.2-only
configuration and opens upstream TLS connections with the same version set.
No configuration switch selects a protocol version, and no TLS 1.3-only peer
has been exercised against a running instance.

## Options considered

1. Enable TLS 1.3 on inbound listeners in this batch.
2. Keep TLS 1.2 as the negotiated protocol and document the boundary.
3. Add a TLS 1.3-only mode or a version-selection flag.

## Decision

Option 2. TLS 1.2 is the supported protocol for direct ForceCraft TLS
connections in this release line. The proxy and broker keep their existing
handshake configuration, their certificate and CRL checks, and their explicit
refusal of `ssl:` endpoints without a certificate and key. There is no
version-selection flag: a request for a TLS 1.3-only listener is refused, not
silently downgraded. A peer that offers only TLS 1.3 fails the handshake with a
TLS error naming the connection; it is not treated as an authorization failure.

Option 1 would change the negotiated protocol for every existing deployment
and needs a client-version matrix before it can be claimed. Option 3 adds a
configuration surface that cannot be verified here and would weaken the
TLS 1.2 compatibility that existing clients depend on.

## Compatibility and operations

- Reference clients that offer TLS 1.2 keep working with no configuration
  change. Clients that require TLS 1.3 terminate at an external TLS endpoint
  and reach the ForceCraft listener over a protected loopback hop; the
  termination layouts are described in
  [`../tls-reverse-proxy.md`](../tls-reverse-proxy.md).
- Certificate rotation, local CRL revocation and the fail-closed rules are
  unchanged. The CRL override continues to permit only an unlisted peer when
  the list cannot be used; it never changes protocol negotiation.
- Credential handling stays pass-through. The proxy and broker relay client
  authentication challenges to the client that supplied them, never answer a
  client challenge with a service ticket, and use a service ticket only for a
  broker-originated access probe. Enabling or refusing a TLS version does not
  synthesize, cache or forward a ticket beyond those paths.
- The audit and command-policy decisions are made from the relayed command
  frame, not from TLS metadata, so this decision leaves routing and audit
  output unchanged.

## Reopening

Reopen this record when there is a TLS 1.3-only client matrix, a version pin or
negotiation-floor setting with negative tests, and evidence that CRL and
client-certificate checks behave identically under both protocol versions.
Until then, do not advertise TLS 1.3 support for a direct listener.
