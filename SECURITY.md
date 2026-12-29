# Security policy

ForceCraft is a clean-room version-control server and client for the p4 wire
protocol. This page explains which releases receive fixes, how to report a
vulnerability privately, what to expect after a report, and what is in scope.

## Supported versions

| Version | Supported |
|---|---|
| 0.2.x | **Yes.** The first public release line. |
| 0.1.x and earlier internal builds | **No.** Upgrade to 0.2.x before reporting. |

Linux x86_64 is the supported deployment target and remains the only platform
with the full desktop GUI and platform-integration artifact. The Windows x86_64
server, CLI client and native service installer are published in
`forcecraft-windows-x86_64.zip`; the archive is built, content-checked and
live-smoke tested from its unpacked files on `windows-latest` in CI, and its
checksum is published without a detached signature. The Windows desktop GUI,
desktop associations and single-instance listener remain unsupported and are
not in the archive. macOS is not supported. The platform scope is recorded in
[decision 0007](docs/decisions/0007-macos-support.md). A report about shared
code on an unsupported platform is still useful, but the maintainers may treat
support for that platform as out of scope.

Security fixes are released on the current 0.2.x line. There is no long-term
support branch and no backport promise for older releases.

## Report a vulnerability privately

Use GitHub private vulnerability reporting:

<https://github.com/DonnieAlex/ForceCraft/security/advisories/new>

That form is also reachable from the repository's **Security** tab under
**Report a vulnerability**. Do **not** open a public issue, discussion, or pull
request for an unfixed vulnerability, and do not post details in a chat channel.

If the private form is unavailable, open a minimal public issue that asks the
maintainers to enable private reporting. Do not describe the vulnerability,
affected users, or reproduction steps in that issue.

A useful report includes:

- the affected release or commit, component (server, `fcc`, GUI, proxy, broker,
  installer, or release script), and platform;
- the configuration and preconditions, including the `security` level, bind
  address, and whether TLS, a broker, or a reverse proxy is in use;
- reproduction steps or a minimal proof of concept;
- the observed impact and the attacker capability required;
- whether the issue is already public or was shared elsewhere;
- a safe way to contact you and your disclosure preference.

### No secrets in reports

Do not include passwords, tickets, private keys, tokens, session cookies, real
depot content, customer data, or unredacted logs. Redact user names, hostnames,
addresses, depot paths, and file contents. Use a small synthetic test server and
a minimal reproducer instead of a production backup or state directory.
Maintainers will never ask for a private key, a live credential, or a copy of
your production data.

If you accidentally include a secret, say so in the advisory immediately so the
maintainers can help contain it and rotate the credential.

## Response expectations

This is a volunteer project. There is no service-level agreement, paid bounty,
or guaranteed fix date. The maintainers aim to:

- acknowledge a complete private report within **5 business days**;
- complete an initial triage and severity assessment within **10 business days**;
- keep the reporter informed when the status or planned fix changes;
- coordinate disclosure, normally within **90 days** of the report or sooner
  when a fix is available, unless active exploitation requires an earlier
  advisory.

If you do not receive an acknowledgement within 10 business days, a polite
follow-up on the same advisory is appropriate. Please do not publish details to
force a response.

## Scope

In scope:

- the server: protocol handling, authentication, tickets and challenges, TLS,
  protections and authorization, replication, storage, administration, and the
  default deployment configuration;
- the `fcc` client and the `forcecraft-gui` desktop client: credential handling,
  trust and ticket storage, path confinement, and file transfer;
- `forcecraft-proxy` and `forcecraft-broker`: relay isolation, cache handling,
  policy enforcement, trigger/filter execution, and credential pass-through;
- installers, upgrade and backup scripts, release scripts, and documentation
  where inaccurate guidance would create an unsafe deployment;
- a bypass of a documented security control, even if the underlying behavior is
  listed as a known limitation.

Out of scope:

- a defect only in a third-party dependency with no ForceCraft-specific impact;
  report it upstream and tell us if a dependency update is required;
- unsupported platforms or unsupported configurations, including an
  intentionally exposed `security=0` server with no protections table;
- missing hardening that requires an already-compromised host, physical access,
  or a malicious administrator;
- denial of service that requires exposing the default loopback service directly
  to the Internet, or that stays within the documented frame, session, and
  resource limits; a bypass of an enforced limit is in scope;
- social engineering, spam, and reports produced only by a scanner without a
  demonstrated impact.

Known behavior and limits are documented in
[`docs/server-security.md`](docs/server-security.md), [`PARITY.md`](PARITY.md),
and the component READMEs. A documented limitation is not automatically a
vulnerability, but a way to bypass a control that the documentation says is
enforced is in scope.

## Research safety

Good-faith research is welcome. Test only against a server and workspace you own
or have explicit permission to use. Do not access other users' data, disrupt a
production service, or retain data beyond what is needed to demonstrate the
issue. Use a disposable local instance where possible, and give the maintainers
reasonable time to fix the issue before public disclosure.

This policy describes the maintainers' intentions; it is not legal advice or a
contract.
