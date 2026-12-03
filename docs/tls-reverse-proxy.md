# TLS, DNS and reverse-proxy cookbook

This guide takes a ForceCraft server from a plain loopback service to a
TLS-protected endpoint reachable over the network. It covers two layouts:

1. **TLS terminates on the proxy** (simplest single server).
2. **TLS passes through the proxy with SNI routing** (several servers behind
   one address).

CRL and OCSP validation are not implemented yet; see issue #14.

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

If the certificate is signed by a private CA, import `ca.pem` into the client
trust store or use `p4 trust` with the fingerprint. For `fcc` and the GUI, use
the same trust file or connect with `--insecure` only for a disposable test.
The GUI exposes the TLS/trust state in the connection dialog and System Info.

## 5. Rotate the certificate and key

ForceCraft reads the certificate and key once at startup. There is no live
reload: stopping and starting the server is the supported rotation action.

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
   operator accepts it again.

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

## 8. Hardening notes

- Keep the server on `127.0.0.1` when the proxy is on the same host.
- Use `--bind 0.0.0.0` only when the server itself must be reachable, and then
  restrict the port with the host firewall.
- Protect private keys (`chmod 600`, root ownership); the installer warns on
  group/world-readable keys.
- Set `FORCECRAFT_SUPERUSER` before exposing the service at security 0.
- CRL/OCSP is not implemented (#14); do not claim revocation checking.
- The scheduled parity/build jobs do not test a real proxy; run this cookbook
  on the target network as part of the round-2 bare-metal test.
