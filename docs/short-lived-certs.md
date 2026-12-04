# Short-lived certificate rotation

Status: operator runbook. This is an operating pattern built from the TLS and
mutual-TLS controls ForceCraft already has. It is not an automated issuer, a
certificate agent or a live certificate reload. The certificate authority,
scheduler and renewal tooling stay outside ForceCraft.

Use this page when you want routine credential expiry to carry most of the
revocation burden, instead of publishing and distributing a fresh CRL for every
ordinary certificate change. The local CRL path and its limits are described in
[`tls-reverse-proxy.md`](tls-reverse-proxy.md) section 4.1 and
[`server-security.md`](server-security.md); OCSP is not implemented, and neither
is a fetch of the certificate's CRL distribution point. The scope decision is
[`decisions/0001-crl-ocsp.md`](decisions/0001-crl-ocsp.md).

## 1. What short-lived rotation does and does not do

A short-lived certificate reduces the time a leaked private key or a
wrongly-issued certificate can be used. Renewal is planned, so no operator has
to notice a compromise before the credential becomes useless.

It does **not** provide instant revocation. Until the leaf expires, a
certificate that is still inside its validity window is accepted if its chain,
name and mapping are valid. Use the CRL path when a credential must stop working
before its scheduled expiry. The two controls compose:

- short lifetimes handle routine turnover and forgotten devices;
- the local CRL handles emergency invalidation inside a lifetime;
- neither one is OCSP, and ForceCraft never contacts an OCSP responder.

ForceCraft does not issue certificates, watch a certificate file, or renew
anything. A new leaf takes effect only after the process or connection that
uses it is restarted or reopened. That boundary is the whole reason this page
spends most of its space on ordering, overlap and trust refresh.

## 2. Certificate roles and a starting cadence

Pick lifetimes that are long enough to survive weekends, holidays, clock skew
and a delayed deployment, and short enough that an unnoticed credential is not
useful for months. The ranges below are examples, not enforced defaults.

| Material | Example lifetime | Renew when | Overlap |
|---|---|---|---|
| Server leaf (`FORCECRAFT_SSL_CERT`) | 30–90 days | one third of life remains, or 7 days | Keep the old and new issuer trusted while clients move |
| Proxy/broker listener leaf | 30–90 days | 7 days remaining | Same as the server leaf |
| Client authentication leaf | 24 hours – 7 days | 25% of life remains | At least one full renewal cycle plus clock skew |
| Issuing CA | 1–3 years | 90 days remaining | Publish both anchors for 30–90 days |
| Fingerprint-to-user map entry | Leaf lifetime + one renewal | With each new leaf | Remove after the old leaf expires |

Smaller deployments can use longer values. What matters is that renewal is
automatic or calendared, and that the overlap window is longer than the worst
case in which a client is offline or a rollout is delayed.

Track at least these dates per credential: issued, expires, trust installed,
trust removed. A certificate that expires while its replacement is still
waiting for a trust update is an outage caused by ordering, not by crypto.

## 3. The overlap window and what "dual certificate" means

ForceCraft listeners load one leaf certificate and one private key. The server,
proxy and broker do not serve two leaf certificates from the same listener and
do not hot-swap the leaf. A "dual certificate" window therefore means **dual
trust and dual mapping**, not two leaves on one socket:

1. The new issuing CA is added to every trust bundle that must accept the new
   leaf, and the old CA stays until the overlap ends.
2. The new leaf fingerprint is added to the fingerprint-to-user map for mutual
   TLS, and the old fingerprint stays until the old leaf expires.
3. Only then is the new leaf installed and the listener restarted.

This ordering lets old and new clients coexist. A client that still has the old
CA can validate the old leaf; a client that already has the new CA can validate
the new leaf. A mutual-TLS peer whose fingerprint is mapped to a user keeps
that identity across the change instead of falling back to a ticket.

Choose the overlap as the larger of:

- one quarter of the leaf lifetime,
- one full renewal cycle,
- the longest expected client offline period plus the rollout duration,
- one hour, to absorb clock skew and a slow deployment.

For a seven-day client certificate, a one-day overlap is a reasonable floor.
For a 24-hour certificate, 25% is six hours; use at least that, and preferably
several hours more, so an overnight client can still connect. For a CA
replacement, 30–90 days is common because every client and server trust bundle
must change.

Do not start the overlap by removing the old trust. Removing first turns a
routine renewal into an outage for every peer that has not refreshed yet.

## 4. Trust refresh

There are four trust inputs in a typical deployment. Refresh them in the order
below, before the leaf they must accept is installed.

### 4.1 Clients validating the server

`fcc` has two server-trust modes:

- **Pin mode (default).** The SHA-256 fingerprint of the server leaf is stored
  in the trust store (`fcc trust -l` lists it). Every new server leaf needs a
  new pin. A client that has not accepted the new fingerprint rejects the
  handshake with a fingerprint-changed message.
- **CA mode.** `--ca-file PATH` or `FORCECRAFT_CA_FILE=PATH` validates the
  normal X.509 chain and the host name/SAN against PEM anchors. It never reads
  the pin store. A renewal signed by an already-trusted CA needs no client
  change; a new CA needs the new anchor in the bundle before cutover.

Use CA mode when you want short-lived server certificates to rotate without
touching every client trust store. Use pin mode only when the operational cost
of re-trusting is acceptable, or when the client cannot carry a CA bundle.

The GUI uses the client's pin behaviour for its connection profile. It exposes
TLS/trust state in the connection dialog and System Info, but it does not add a
CA-file picker in the current tree. Plan GUI re-trust as part of the rollout.

### 4.2 The server's client CA bundle

`FORCECRAFT_TLS_CLIENT_CA` points at one PEM file. It may contain more than one
CA certificate; the server loads every certificate in the file as an anchor at
startup. Add the new client-issuing CA to that bundle and restart the server
before issuing leaves from it. A client certificate signed by an anchor that is
not in the bundle fails the handshake, even if its fingerprint is in the map.

The bundle is read once during server startup. Editing it does not affect a
running process. To move to a different bundle path, change the environment and
restart as well.

### 4.3 The mutual-TLS fingerprint map

`FORCECRAFT_TLS_CLIENT_CERT_MAP` maps a SHA-256 DER fingerprint to a user name.
Fingerprints may contain colons and are case-insensitive; each non-comment line
is `<fingerprint> <user>`. The map is meaningful only together with a client CA.

The map is re-read for **new connections** when its mtime or size changes, at
most every five seconds. A malformed or empty replacement keeps the previous
map and logs an error. An established connection keeps the identity it derived
when its first frame was read; a map reload does not rebind a live session.

Add the new fingerprint before the client starts using the new certificate. If
the leaf chains to the configured CA but its fingerprint is absent, the server
does not reject it: it falls back to the normal ticket path. That is safe for
availability, but it means a missing map entry silently stops binding the
connection to the mapped user. Treat a missing entry as a rollout defect, not
as a harmless warning. Removing a line retires the binding but does not stop
that certificate from using the ticket path; use the CRL to end access before
the leaf expires.

### 4.4 Proxy and broker trust

The proxy and broker share the listener and upstream model:

- listener certificate and key: `--ssl-cert`/`--ssl-key`, with
  `FORCECRAFT_SSL_CERT`/`FORCECRAFT_SSL_KEY` as defaults;
- upstream CA: `--ssl-ca` or `FORCECRAFT_SSL_CA`;
- upstream CRL: `--ssl-crl` or `FORCECRAFT_SSL_CRL`.

The broker additionally supports inbound mutual TLS:

- inbound client CA: `--ssl-client-ca` or `FORCECRAFT_TLS_CLIENT_CA`; the broker
  also accepts `ssl-client-ca` in its configuration file;
- inbound fingerprint map: `--ssl-client-cert-map` or
  `FORCECRAFT_TLS_CLIENT_CERT_MAP`, also available as `ssl-client-cert-map`.

The listener certificate, key and inbound client CA (broker only) are loaded
when the process starts. The broker's inbound map reload follows the same
five-second, new-connection-only behaviour as the server. A broker without a
configured client CA does not request a client certificate at all. A broker with
a client CA requires a valid certificate before it reads the protocol handshake;
an unmapped certificate still uses the ticket relay.

When TLS terminates on the proxy, rotate the proxy listener leaf and reload or
restart the proxy; the loopback server can stay plain TCP. When TLS passes
through with SNI routing, rotate the certificate on each server and restart
those servers; the passthrough proxy does not own the leaf.

### 4.5 Client certificate files

`fcc` and the GUI read `FORCECRAFT_TLS_CLIENT_CERT` and
`FORCECRAFT_TLS_CLIENT_KEY` when they open a TLS connection. Both variables must
be set together. The client private key should be owner-only (`0600`); the
client warns when group or other bits are set.

That read is per connection, not a live watcher. A one-shot `fcc` command reads
the files on its next invocation. A GUI session that keeps a connection open
continues to present the certificate it used at the handshake; disconnect and
reconnect, or restart the GUI, to present a replacement. A command that is
already running keeps its existing TLS session until it finishes or the
connection closes.

## 5. Deploying a server leaf renewal

The server reads the chain and key once in `run_server`; there is no signal
handler, file watcher or SIGHUP reload. A restart is the supported action.

1. Issue the new leaf and key and confirm the chain and SAN:

   ```sh
   openssl x509 -in new-server.pem -noout -subject -issuer -dates \
     -ext subjectAltName -fingerprint -sha256
   ```

2. If the issuer changed, install the new anchor in every client trust bundle
   and in any upstream CA bundle that validates this server. If the issuer did
   not change and clients use CA mode, no client change is needed. Pin-mode
   clients still need the new fingerprint after cutover.
3. Install the new chain and key at the configured paths, or point
   `FORCECRAFT_SSL_CERT`/`FORCECRAFT_SSL_KEY` at new paths and restart. Keep the
   key owner-only:

   ```sh
   install -m 644 new-server.pem /etc/forcecraft/ssl-cert.pem
   install -m 600 new-server.key /etc/forcecraft/ssl-key.pem
   ```

4. Restart the service:

   ```sh
   sudo systemctl restart forcecraft
   ```

   A restart closes existing connections. New connections see the new leaf;
   connections that were already open keep the certificate they negotiated and
   are not upgraded or closed by the rotation itself.
5. Verify with `openssl s_client`, then re-trust pin-mode clients whose
   fingerprint changed. Do not disable verification to make the check pass.

A bad chain or key prevents startup. Keep the previous pair until the new one
has been verified so you can roll back by restoring the files and restarting.
The startup error names the file and the failure; it does not print PEM bodies
or private-key bytes.

A bounded live check exists as `scripts/check-tls-rotation.sh`. It needs a built
server binary and `openssl`, starts a throwaway server twice with a rotated
in-place certificate, and compares the served fingerprints. It is opt-in and
not part of the default test suite.

## 6. Deploying a client certificate renewal

1. Issue one certificate per user and device. Do not share a private key across
   devices; a shared key makes the fingerprint map useless as an identity.
2. Compute the leaf fingerprint in the same form the map uses:

   ```sh
   openssl x509 -in new-client.pem -noout -fingerprint -sha256
   ```

3. Add a line with that fingerprint and the user name to the map file. Keep the
   old line until the old leaf expires and the overlap ends.
4. Wait for the map reload, or restart the server/broker if you prefer a known
   point. Reload applies to new connections only.
5. Deliver the new certificate and key to the device, then have the client
   reconnect. The old certificate continues to work until it expires or is
   listed by a CRL.
6. Remove the old map line after the old leaf expires plus clock skew. Removing
   a fingerprint retires the binding, but it does not itself block a ticket
   login: an unmapped certificate that still chains to the CA uses the ticket
   path. Use the CRL for early revocation.

If a device is lost before its short lifetime ends, add its serial to the CRL
(for the server's client-certificate path) rather than waiting for expiry. The
CRL is the emergency control; the short lifetime is the routine control.

## 7. Failure cases and what to check

| Symptom | Likely cause | Action |
|---|---|---|
| `certificate has expired` / handshake failure after a quiet period | Renewal ran late or the client kept an expired leaf | Issue again, install, reconnect; shorten the renewal lead time |
| `certificate is not yet valid` | Clock skew between issuer and peer | Fix NTP on the issuer, server, proxy and clients; keep a small overlap |
| Chain rejected although the leaf is new | New issuing CA is not in the peer's trust bundle | Add the anchor first, distribute it, then cut over |
| `CA chain validation failed ... against <file>` | Wrong anchor file, wrong SAN, or incomplete chain | Check the file, the SAN and the configured connection name |
| Pin-mode client rejects the new server leaf | Fingerprint changed and the client still has the old pin | Re-trust the new fingerprint, or move the client to CA mode |
| CA file missing, empty or unreadable | Bad path or partial deployment | Fail closed is intentional; restore the bundle and retry |
| Mutual-TLS client is accepted but not bound to its user | New fingerprint is missing from the map, so ticket fallback applies | Add the fingerprint line and reconnect |
| Map edit appears ignored | Reload is rate limited to five seconds and applies to new connections only | Wait, then open a new connection; restart if the path changed |
| Map reload logs an error | Replacement file is malformed or empty | Fix the file; the previous map stays in force meanwhile |
| Client certificate rejected only when a CRL is configured | CRL is stale, wrong-issuer, malformed, or lists the serial | Refresh the CRL; check issuer and `thisUpdate`/`nextUpdate`; confirm the serial |
| Server refuses to start after installing a new leaf | Missing, malformed or mismatched certificate/key | Restore the previous pair, start, and re-check the new material |
| Old and new clients cannot connect at the same time | Trust refresh happened after the leaf cutover | Roll back the leaf, refresh trust, then cut over again |

The optional CRL overrides are recovery aids, not part of a normal rotation.
`FORCECRAFT_TLS_CLIENT_CRL_OPTIONAL=1` and
`FORCECRAFT_SSL_CRL_OPTIONAL=1` (or `--ssl-crl-optional`) allow an unlisted peer
when the CRL cannot be used, but a serial that a usable CRL names is still
rejected. Remove the override once fresh material is installed.

## 8. Relationship to CRL and OCSP

| Control | What ForceCraft does | What it does not do |
|---|---|---|
| Short-lived leaf | Accepts a valid chain/name until expiry; renewal is operator-driven | No issuer, no scheduler, no automatic renewal, no live leaf reload |
| Local CRL | Reads an operator-supplied file for server client certificates and proxy/broker upstream peers; applies `thisUpdate`/`nextUpdate` and issuer checks | No network fetch, no distribution-point download, no signature verification, no OCSP, no certificate-transparency check |
| OCSP | Nothing | No responder request, no cached response, no stapling |

The practical combination is:

- use short lifetimes for normal turnover so an unused credential disappears;
- keep a local CRL for the window between a compromise and the next expiry;
- keep the CRL file fresh and readable, and remove the optional override after
  an incident;
- do not describe this deployment as OCSP-protected.

The CRL is a local file because a network distribution point or an OCSP
responder would add a handshake-blocking dependency and disclose certificate
serials to a third party. Section 4.1 of
[`tls-reverse-proxy.md`](tls-reverse-proxy.md) lists the failure modes; the
decision record is [`decisions/0001-crl-ocsp.md`](decisions/0001-crl-ocsp.md).

A short-lived certificate does not bypass the CRL. If a serial is listed by a
usable CRL, the connection is rejected even when the leaf is otherwise fresh.
Conversely, a CRL cannot make an expired certificate valid.

## 9. Operator checklist

Before issuing:

- [ ] The renewal owner and calendar exist; the next expiry is recorded.
- [ ] The new CA, if any, is published and installed in every trust bundle
      before the leaf cutover.
- [ ] Mutual-TLS fingerprints are added to the map before the client switches.
- [ ] The overlap window is longer than the rollout and the offline period.
- [ ] Client keys will be delivered owner-only and never placed in a repository,
      issue, log or chat message.

At cutover:

- [ ] Install the new leaf and key; keep the previous pair for rollback.
- [ ] Restart the server/proxy/broker that owns the leaf.
- [ ] Reconnect clients; remember that open sessions keep the old certificate.
- [ ] Re-trust pin-mode clients, or confirm the CA bundle covers the new leaf.
- [ ] Verify the served fingerprint, dates and name.
- [ ] Confirm a mutual-TLS user still maps to the expected account.

After the overlap:

- [ ] Remove the retired CA anchor from client and server bundles.
- [ ] Remove the retired fingerprint from the map.
- [ ] Keep the old public certificate for audit, but remove the old private key
      from online storage.
- [ ] Record the new fingerprint and the retirement date.

## 10. Where the related behaviour lives

- [`tls-reverse-proxy.md`](tls-reverse-proxy.md) — layouts, local CA creation,
  trust modes, CRL configuration and the restart-based rotation procedure.
- [`server-security.md`](server-security.md) — mutual-TLS mapping, audit,
  certificate rotation and the full list of revocation limits.
- [`decisions/0001-crl-ocsp.md`](decisions/0001-crl-ocsp.md) — why revocation
  stays on a local file and what a future network implementation must prove.
- [`upgrade-rollback.md`](upgrade-rollback.md) — upgrade, checkpoint, rollback
  and post-upgrade TLS verification.
- [`gui-parity/evidence/EV-010/130-crl-revocation.txt`](gui-parity/evidence/EV-010/130-crl-revocation.txt)
  — local CRL behaviour and its residual limits.
- [`gui-parity/evidence/EV-010/132-client-ca-chain.txt`](gui-parity/evidence/EV-010/132-client-ca-chain.txt)
  — client CA-chain mode and the absence of CRL/OCSP fetches in that mode.
- [`gui-parity/evidence/EV-010/98-audit-rotation-cert-reload.txt`](gui-parity/evidence/EV-010/98-audit-rotation-cert-reload.txt)
  — certificate-map reload semantics and the explicit absence of a
  short-lived-certificate workflow in the server itself.
