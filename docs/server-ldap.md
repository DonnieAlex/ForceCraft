# Optional LDAP simple-bind authentication

Status: implemented, opt-in, disabled unless configured

ForceCraft can delegate password authentication to one LDAP directory. Local
passwords and tickets remain the default: when no `FORCECRAFT_LDAP_*` variable
is set, the login path is unchanged.

## Configuration

All settings are environment variables. `FORCECRAFT_LDAP_URL` is the switch;
setting it (or any other LDAP variable) without the rest is a configuration
error, not a silent return to local passwords.

| Variable | Required | Meaning |
|---|---|---|
| `FORCECRAFT_LDAP_URL` | yes | `ldap://host[:port]` or `ldaps://host[:port]`. Default ports are 389 and 636. |
| `FORCECRAFT_LDAP_BIND_DN` | yes | Service account used once to search for the user entry. |
| `FORCECRAFT_LDAP_BIND_PASSWORD` | yes | Service-account password. It is never logged. |
| `FORCECRAFT_LDAP_BASE_DN` | yes | Search base, such as `dc=example,dc=com`. |
| `FORCECRAFT_LDAP_USER_FILTER` | yes | Exactly one equality filter with one `{user}` placeholder, such as `(uid={user})` or `(sAMAccountName={user})`. The value is escaped per RFC 4515. |
| `FORCECRAFT_LDAP_USER_ATTRIBUTE` | no | Attribute that must equal the requested account name. Defaults to the filter attribute. |
| `FORCECRAFT_LDAP_GROUP_ATTRIBUTE` | no | Attribute on the user entry holding group names or group DNs, commonly `memberOf`. |
| `FORCECRAFT_LDAP_TIMEOUT_SECS` | no | Connect, read and write timeout, default 10, capped at 60. |
| `FORCECRAFT_LDAP_CA` | for `ldaps://` | PEM file with the private CA or directory certificate. There is no system-root fallback. |
| `FORCECRAFT_LDAP_ALLOW_PLAINTEXT` | no | `1` permits cleartext `ldap://` to a non-loopback host. Loopback is allowed without it. |

Example:

```sh
export FORCECRAFT_LDAP_URL=ldaps://ldap.example.com
export FORCECRAFT_LDAP_CA=/etc/forcecraft/directory-ca.pem
export FORCECRAFT_LDAP_BIND_DN='cn=forcecraft,ou=services,dc=example,dc=com'
export FORCECRAFT_LDAP_BIND_PASSWORD=...           # keep out of shell history
export FORCECRAFT_LDAP_BASE_DN='ou=people,dc=example,dc=com'
export FORCECRAFT_LDAP_USER_FILTER='(uid={user})'
export FORCECRAFT_LDAP_USER_ATTRIBUTE=uid
export FORCECRAFT_LDAP_GROUP_ATTRIBUTE=memberOf
```

Run the server with `security=1` or higher before exposing the port. LDAP
authentication does not change protections; a successful bind only establishes
the user's identity.

## Login flow

1. The server binds the service account over a new connection.
2. It searches `FORCECRAFT_LDAP_BASE_DN` once with the configured equality
   filter and requests the user attribute and, when configured, the group
   attribute. The search must return exactly one entry.
3. It opens a second connection and performs a simple bind as that entry's DN
   with the password the client sent.
4. Only a successful user bind issues a ForceCraft ticket. The ticket flow
   after the prompt is unchanged, apart from the local MFA gate described in
   [`server-mfa.md`](server-mfa.md): a user with a confirmed local TOTP record
   must also answer the MFA prompt before a ticket is issued.

The directory is the only password authority while it is configured. A
directory denial, an expired or disabled account, an empty password, an
ambiguous search, a malformed response, a timeout, a TLS failure or an
unreachable host all fail the login. The client receives the same generic
`Password invalid.` message; the reason is written to the server log without
the password or ticket. There is no fallback to a stored local password and an
empty password never reaches the network.

Local tickets already issued remain valid until their normal expiry, and
`user-logout` is unchanged. Setting a local password with `p4 passwd` while
LDAP is configured is stored but cannot authenticate; it takes effect only
after the LDAP variables are removed.

## Group mapping

When `FORCECRAFT_LDAP_GROUP_ATTRIBUTE` is set, each value is converted to a
ForceCraft group name:

- a DN uses its first RDN value, so `CN=developers,OU=groups,DC=example,DC=com`
  becomes `developers`;
- a plain value is used as-is, trimmed;
- escaped separators in the first RDN are unescaped;
- empty and control-character values are ignored;
- duplicates are collapsed.

A successful bind creates a missing group and adds the user to `Users:` without
changing existing members, `Owners:` or `Subgroups:`. Because protections match
the group name exactly, a directory group becomes an authorization group as
soon as a protection line names it:

```text
write group developers * //depot/dev/...
```

What is not mapped:

- Membership is additive. Removing the user from a directory group does not
  remove an existing ForceCraft membership; an administrator must edit the
  group.
- Nested directory groups are not expanded. Only values on the user entry are
  read.
- Group objects are not searched. Group attributes stored on group entries
  (rather than on the user) are not read.
- Group names with whitespace are created as-is, but protection lines split on
  whitespace, so such a group cannot be referenced until it is renamed.
- Owners, subgroups, descriptions and the reference group-level LDAP fields are
  not synchronized.
- The initial group state is local to this server; there is no periodic
  reconciliation or directory polling.

## Protocols and scope

This is a simple-bind authenticator, not a SASL stack. `ldap://` and `ldaps://`
are supported. StartTLS, SASL binds, referrals, paged results, client
certificate authentication to the directory, password changes back to the
directory, directory-issued MFA and multiple directory URLs are out of scope. A
locally enrolled ForceCraft TOTP record still gates ticket issuance after a
successful bind; it is not a directory MFA integration. A password change in
ForceCraft is local and does not update the directory.

## Test coverage

`Server/src/ldap.rs` tests run against an in-process LDAP responder bound to a
loopback port; no hosted service or credential is used. The tests cover a
successful search-and-bind with group mapping, a wrong password, several
directory result codes for expired/disabled accounts, an ambiguous search, an
unreachable directory, a malformed response, malformed configuration, filter
escaping, DN-to-group conversion and the empty-password short circuit. A server
test also drives `dm-Login` with LDAP pointed at a closed port to prove that a
valid local password is not accepted as a fallback.

```sh
cargo test -p forcecraft ldap
cargo test -p forcecraft --bin forcecraft
```
