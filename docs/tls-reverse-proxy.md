# TLS, DNS and reverse-proxy cookbook

This guide takes a ForceCraft server from a plain loopback service to a
TLS-protected endpoint reachable over the network. It covers two layouts:

1. **TLS terminates on the proxy** (simplest single server).
2. **TLS passes through the proxy with SNI routing** (several servers behind
   one address).

Certificate revocation uses a configured local CRL file (see section 4.1).
Distribution points named in certificates are not fetched, and OCSP is not
implemented: ForceCraft never contacts an OCSP responder. The recorded scope
decision is [`decisions/0001-crl-ocsp.md`](decisions/0001-crl-ocsp.md).

## 1. Prerequisites

- A DNS name that resolves to the proxy, for example `p4.example.com`.
- A certificate whose subject/SAN contains that name.
- A host firewall that exposes only the proxy port.
- The server bound to loopback (`127.0.0.1`) when a local proxy forwards to it.
- The reference `p4` client and/or `fcc` for verification.

For a new certificate without a public CA, create a small local CA and a
server certificate:

```sh
mkdir -p tls && cd tls
openssl req -x509 -newkey rsa:4096 -days 3650 -nodes \
  -keyout ca.key -out ca.pem -subj "/CN=ForceCraft Test CA"
openssl req -newkey rsa:4096 -nodes \
  -keyout server.key -out server.csr -subj "/CN=p4.example.com"
printf 'subjectAltName=DNS:p4.example.com\n' > server.ext
openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial \
  -days 825 -out server.pem -extfile server.ext
chmod 600 server.key
```

Install the server certificate and key with the installer. It copies them into
the configuration directory and writes the service environment:

```sh
sudo scripts/install-server-linux.sh \
  --bind 127.0.0.1 \
  --superuser admin \
  --ssl-cert /path/tls/server.pem \
  --ssl-key /path/tls/server.key \
  --data-dir /var/lib/forcecraft \
  --port 1666
```

The server listens on `127.0.0.1:1666` with TLS. Without a proxy, clients use
`ssl:p4.example.com:1666`.

## 2. Layout A — proxy terminates TLS

The proxy owns the certificate and forwards **plain TCP** to the loopback
server. This is the least moving parts for one server.

Install the server without `--ssl-cert`/`--ssl-key` and keep it on loopback:

```sh
sudo scripts/install-server-linux.sh \
  --bind 127.0.0.1 --port 1666 --superuser admin
```

nginx (`/etc/nginx/nginx.conf`, `stream` block):

```nginx
stream {
    server {
        listen 1666 ssl;
        ssl_certificate     /etc/nginx/tls/server.pem;
        ssl_certificate_key /etc/nginx/tls/server.key;
        ssl_protocols       TLSv1.2 TLSv1.3;

        proxy_pass 127.0.0.1:1666;
        proxy_timeout 1h;
    }
}
```

Validate and reload:

```sh
sudo nginx -t
sudo systemctl reload nginx
```

Clients connect with `ssl:p4.example.com:1666`. The proxy terminates TLS; the
loopback hop is plain TCP and never leaves the host.

## 3. Layout B — TLS passthrough with SNI

Use this when one address fronts several ForceCraft servers, each with its own
certificate. The proxy reads the SNI name and forwards the encrypted stream.

Server A (certificate for `a.example.com`) and server B (certificate for
`b.example.com`) each bind loopback with `--ssl-cert`/`--ssl-key`.

nginx with `ssl_preread`:

```nginx
stream {
    map $ssl_preread_server_name $backend {
        a.example.com 127.0.0.1:1666;
        b.example.com 127.0.0.1:1667;
        default       127.0.0.1:1666;
    }

    server {
        listen 1666;
        ssl_preread on;
        proxy_pass $backend;
        proxy_timeout 1h;
    }
}
```

The certificates stay on the servers; the proxy never sees plaintext. Clients
must use the SNI name that matches the certificate.

## 4. Trust the certificate

With the reference client, trust the certificate once per client machine:

```sh
p4 -p ssl:p4.example.com:1666 trust -y
p4 -p ssl:p4.example.com:1666 -u admin info
```

If the certificate is signed by a private CA, the reference client uses its own
trust import. For `fcc` and the GUI, the default is still fingerprint pinning:
run `fcc trust -y` once and later connections require that exact certificate.
Use `--insecure` only for a disposable test.

`fcc` also has an explicit CA-chain mode. Point it at a PEM bundle of the
trusted CA certificates:

```sh
fcc --ca-file /etc/forcecraft/client-ca.pem \
  -p ssl:p4.example.com:1666 -u admin info
```

The same path can come from `FORCECRAFT_CA_FILE` (or a `FORCECRAFT_CA_FILE`
line in the settings file). This mode validates the normal X.509 chain and the
host name/SAN against those anchors and is mutually exclusive with
`--insecure`. It never consults the pin store: a leaf signed by the wrong CA,
or one whose SAN does not match the connection name, is rejected even when its
fingerprint has a stored pin. An absent, unreadable or empty CA file fails
closed before the handshake, and the error names the file without printing
certificate or key bytes. The GUI exposes the TLS/trust state in the connection
dialog and System Info.

## 4.1 Certificate revocation with a CRL

ForceCraft can check a local certificate revocation list (CRL) for incoming
client certificates and for upstream certificates used by the proxy and broker.
The file is read from the host; nothing is fetched over the network. OCSP is
not implemented, so do not configure or claim OCSP.

Create the CRL with the same CA that signs the peer certificates:

```sh
# With an OpenSSL CA database: publish the current list.
openssl ca -batch -config ca.cnf -gencrl -out revocations.crl.pem
```

Server-side client certificates:

```sh
FORCECRAFT_TLS_CLIENT_CA=/etc/forcecraft/client-ca.pem
FORCECRAFT_TLS_CLIENT_CRL=/etc/forcecraft/client-revocations.crl.pem
```

Broker-side client certificates use the same CA and mapping formats:

```sh
forcecraft-broker -c /etc/forcecraft/broker.cfg \
  --ssl-cert /etc/forcecraft/broker.pem \
  --ssl-key /etc/forcecraft/broker-key.pem \
  --ssl-client-ca /etc/forcecraft/client-ca.pem \
  --ssl-client-cert-map /etc/forcecraft/client-users.txt
```

A broker with a client CA requires a valid certificate before it reads the
protocol handshake; a mapped fingerprint binds the connection to the named user
and an unmapped certificate uses the broker's normal ticket relay.

Proxy or broker upstream certificates:

```sh
--ssl-ca /etc/forcecraft/upstream-ca.pem \
--ssl-crl /etc/forcecraft/upstream-revocations.crl.pem
```

The same paths can come from `FORCECRAFT_SSL_CRL` for the proxy and broker. The
CRL must name the same issuer as the peer certificate, must have a current
`thisUpdate` and a `nextUpdate` in the future, and must parse as an RFC 5280 v2
list. A serial listed in the CRL is rejected even when the optional override is
active.

Fail-closed is the default: an absent, unreadable, malformed, wrong-issuer or
stale CRL rejects the connection. For an offline host or a recovery window, set
the explicit override:

```sh
FORCECRAFT_TLS_CLIENT_CRL_OPTIONAL=1   # client-certificate map
FORCECRAFT_SSL_CRL_OPTIONAL=1          # proxy/broker upstream
# or --ssl-crl-optional on the proxy/broker command line
```

The override logs a warning at startup and repeats a deduplicated warning when
a check is skipped. It only permits a peer whose certificate is not listed by a
usable CRL; it does not turn a listed serial into an accepted one. Remove the
override once a fresh CRL is installed.

The CRL file is re-read at most every five seconds when its mtime or size
changes. A malformed replacement keeps the previous list, which remains
enforced until it expires. A deleted file is not a way to disable checks: the
last list stays in force until `nextUpdate`, then the connection fails closed.

The certificate's `CRLDistributionPoints` extension is not read. ForceCraft
does not download a list from a URL in the peer certificate, and it does not
send an OCSP request or accept a cached OCSP response. The reasons are recorded
in [`decisions/0001-crl-ocsp.md`](decisions/0001-crl-ocsp.md):

- a fetched list would be attacker-influenced input from a certificate the
  server is still validating, and the current check does not verify the CRL
  signature, so a forged empty list could suppress a real revocation;
- a synchronous fetch would let a slow or hostile distribution point stall a
  TLS handshake, which is a denial-of-service surface the local-file path does
  not have;
- OCSP discloses a certificate serial to the CA's responder on every check,
  while the local file leaks nothing;
- the local file keeps loopback, air-gapped and offline deployments working
  with no outbound call.

Reopening the decision requires CRL/OCSP signature verification first, an
opt-in bounded client that never blocks the handshake, and local fixtures for
valid, forged, stale and unreachable responses. Until then, treat "local CRL
only" as the supported design.

## 4.2 Protocol versions and client compatibility

Direct ForceCraft listeners negotiate TLS 1.2 in this release line. The proxy
and broker accept `ssl:` endpoints with a certificate and key, and reject a
TLS 1.3-only peer during the handshake; there is no flag that selects a
protocol version, and a TLS 1.3-only listener is refused rather than silently
downgraded. The scope decision and the conditions for reopening it are recorded
in [`decisions/0012-tls13-scope.md`](decisions/0012-tls13-scope.md).

Clients that must offer TLS 1.3 should connect to an external TLS terminator
that accepts TLS 1.3 and forwards plain TCP to a loopback listener (layout A in
section 2). Keep the ForceCraft listener bound to loopback in that layout and
restrict the terminator's port with the host firewall. A terminator that
presents its own certificate also changes which fingerprint or CA the client
must trust; update the client trust store accordingly.

Protocol negotiation does not change identity handling. The proxy and broker
relay each client authentication challenge to the client that sent it, and the
broker uses a configured service ticket only for its own access probe. TLS
1.2-only peers therefore keep the same ticket and certificate behavior as any
other accepted connection. Local CRL checks, certificate rotation and the
fail-closed overrides described above are unchanged.

## 5. Rotate the certificate and key

ForceCraft reads the certificate and key once at startup. There is no live
reload: stopping and starting the server is the supported rotation action.
For short-lived leaves, the dual-trust overlap window, client certificate
renewal and failure cases, see [`short-lived-certs.md`](short-lived-certs.md).

1. Write the new certificate chain and key to the configured paths. To move to
   new paths, update the service environment
   (`FORCECRAFT_SSL_CERT`/`FORCECRAFT_SSL_KEY`; the installer exposes these as
   `--ssl-cert`/`--ssl-key`).
2. Keep the key private (`chmod 600`, owner-only). The server warns at startup
   when group or other bits are set.
3. Restart the server process. A restart is required; sending a signal other
   than a normal stop/start does not reload the files.
4. Accept new connections. Connections that were already open keep the
   certificate and key they negotiated at their handshake; they are not
   upgraded or closed by the rotation.
5. Re-trust on every client if the certificate fingerprint changed. A client
   that pinned the old fingerprint will reject the new certificate until an
   operator accepts it again. A client in CA-chain mode instead needs the new
   chain to reach a configured anchor and match the connection name; it does
   not use the pin store.

On a layout-A proxy, rotate the proxy's certificate and reload the proxy
instead; the loopback server stays plain TCP. On a layout-B proxy the
certificates live on the servers, so restart each server and leave the
passthrough proxy running.

A restart is also the only supported way to recover from a bad certificate
path: the server refuses to start when the certificate or key is missing or
cannot be parsed, and the startup error names the file without printing its
contents.

A bounded, opt-in live check is available as `scripts/check-tls-rotation.sh`.
It needs a built server binary and `openssl`, starts the server twice with a
rotated in-place certificate, and compares the served fingerprints. It is not
part of the default test suite.

## 6. Verify

On the proxy host:

```sh
ss -ltnp | grep 1666
openssl s_client -connect p4.example.com:1666 -servername p4.example.com </dev/null
```

On a client:

```sh
p4 -p ssl:p4.example.com:1666 -u admin info
fcc -p ssl:p4.example.com:1666 -u admin info
```

Confirm:

- the certificate chain and SAN match the name;
- the server is not listening on a public interface when a proxy fronts it;
- only the proxy port is reachable from the client network;
- the selected view/workspace works after the TLS change.

## 7. Troubleshooting

| Symptom | Check |
|---|---|
| `connect: Connection refused` | `ss -ltnp` on the proxy and server; firewall; bind address |
| certificate name mismatch | SAN must contain the exact DNS name; use `-servername` |
| client rejects the chain | install the CA or trust the fingerprint once |
| handshake succeeds, commands hang | proxy timeout, SNI map, backend port |
| proxy works locally, not remotely | DNS, host firewall, only loopback bound |
| multiple servers route to one | passthrough + `ssl_preread`, not TLS termination |
| certificate rotated, old tickets fail | restart/reload the proxy and re-trust if the key changed |
| client certificate rejected after issuance | check the CRL issuer, `thisUpdate`/`nextUpdate`, and whether the serial is listed |

## 8. Hardening notes

- Keep the server on `127.0.0.1` when the proxy is on the same host.
- Use `--bind 0.0.0.0` only when the server itself must be reachable, and then
  restrict the port with the host firewall.
- Protect private keys (`chmod 600`, root ownership); the installer warns on
  group/world-readable keys.
- Set `FORCECRAFT_SUPERUSER` before exposing the service at security 0.
- Revocation checks use a local CRL only. The certificate distribution point is
  not fetched and OCSP is not implemented; do not claim either. Keep the CRL
  file fresh and readable by the service account. The decision and its
  fail-closed rules are in
  [`decisions/0001-crl-ocsp.md`](decisions/0001-crl-ocsp.md).
- The scheduled parity/build jobs do not test a real proxy; run this cookbook
  on the target network as part of the round-2 bare-metal test.
