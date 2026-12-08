# Server-side multi-factor authentication

Status: implemented, opt-in per account, disabled until enrollment is confirmed

ForceCraft can require a time-based one-time password (TOTP, RFC 6238 with the
RFC 4226 HMAC-SHA-1 construction) in addition to the account password. MFA is a
per-user setting: a user with no MFA record logs in exactly as before, and no
environment variable or server-wide switch changes that path.

The feature is deliberately small. It protects the password and ticket login
flow; it is not a general identity-provider integration, a WebAuthn stack or a
replacement for TLS. Directory-issued MFA remains out of scope for the optional
LDAP authenticator.

## Enrollment

Enrollment is a two-step command driven by the authenticated user:

```sh
fcc mfa enroll                 # print a secret, an otpauth URI and recovery codes
fcc mfa confirm 123456         # prove a current code; MFA becomes active
fcc mfa status                 # show enabled/pending and remaining codes
fcc mfa disable -c 123456      # remove the record; a current code is required
```

A super user may name another account with `-u USER`; a self-service call does
not need the flag. Enrolling another account requires super access. Disabling
your own account always requires a current code, including when you are a super
user; only a super user disabling a different account may omit `-c`. Enabling
MFA clears the target account's tickets, so a ticket obtained before enrollment
cannot be used afterwards; disabling it also clears the tickets. At
`security=0` the server does not authenticate the claimed user name, so run with
`security>=1` before relying on MFA for identity.

The `enroll` output is shown once. It contains:

- the base32 TOTP secret;
- a standard `otpauth://totp/...` URI for an authenticator application;
- ten recovery codes. Each recovery code works once and is stored only as a
  salted SHA-256 digest.

`confirm` accepts the current step and one adjacent step for modest clock skew.
The confirmation step becomes the replay floor, so the same code cannot be used
again for the immediately following login. An abandoned pending enrollment
does not gate login; `enroll` can be repeated until `confirm` succeeds.

## Login flow

1. The client sends `user-login`; the server prompts for the password.
2. The server verifies the password through the configured local or LDAP path.
3. If the account has an active MFA record, the server does not issue a ticket.
   It sends `client-Prompt` with `confirm="dm-Mfa"` and asks for a code.
4. The client answers with a `dm-Mfa` frame carrying the code in `data`.
5. Only an accepted TOTP or recovery code reaches the existing ticket issuance
   and `client-Crypto` proof-of-possession exchange. The challenge is bound to
   the account whose password was just accepted: a `dm-Mfa` frame naming a
   different user is refused, and the code, ticket and pending directory groups
   always belong to the stored password account.

A failed MFA answer follows the same per-user+host backoff path as a failed
password: after five failures the server applies an exponential delay before
another attempt, and a successful login clears the window. The server never
records a code, secret or recovery code in the audit log.

### Wrong, expired and replayed codes

- A code outside the current step and its two neighbours is expired.
- A code at or below the persisted last-accepted counter is a replay and is
  refused even though it validates cryptographically.
- A recovery code is removed from the record when it is accepted; a second use
  is invalid. Remaining recovery codes are reported by `fcc mfa status`.
- Password failures keep returning the existing `Password invalid.` message;
  MFA status is not disclosed before the password is accepted.

## Wire extension and clients without support

The reference protocol has no MFA field. ForceCraft uses one narrowly scoped
capability and one new prompt:

| Direction | Frame | Field | Meaning |
|---|---|---|---|
| client → server | `protocol` | `mfa=1` | the client can answer the MFA prompt |
| server → client | `protocol` | `mfa=1` | echoed only when requested |
| server → client | `client-Prompt` | `confirm="dm-Mfa"` | a code is required |
| client → server | `dm-Mfa` | `data=<code>` | the second factor |

`fcc` sends `mfa=1` in its ordinary greeting. Reference clients and older
ForceCraft clients do not, so their handshake remains unchanged. The desktop
client uses the same greeting and core session path: a `dm-Mfa` challenge opens
an in-window prompt for a 6-digit TOTP or recovery code, submits it through the
session, and offers Retry Login/Cancel on a wrong, replayed or expired answer.
The code is held in memory only; it is never written to settings or the command
log.

The server includes its password `mangle` field on `dm-Mfa` for form
compatibility, but the value is a one-time code, not a password. Clients must
send it as a plain value; the core skips password mangling for `dm-Mfa`.

If an account has MFA enabled and the client did not negotiate `mfa=1`, the
server accepts the password check but refuses the login with:

```text
MFA is required for this account, but this client did not negotiate the MFA
challenge. The login was not completed; use a client that supports MFA.
```

No ticket is issued in that path. The server never silently drops the second
factor to keep an old client working. A client that claims `mfa=1` but never
answers the prompt simply does not complete the login.

For non-interactive use, `fcc` reads the current code from
`FORCECRAFT_MFA_CODE` (or `FCCMFA`) instead of reusing a saved `-P` password.

## Storage and state

MFA records are part of the server state snapshot in `metadata.db` (and in
checkpoint/replica snapshots). Each record contains the base32 secret, the
enabled flag, the last accepted counter, the salted recovery-code hashes and the
enrollment time. The secret must remain readable by the server, so a copied
state snapshot is as sensitive as the password hashes. Restrict the state root
to the server account as described in [`server-security.md`](server-security.md).

An older snapshot has no record and therefore no MFA gate. A replica receives
the same records through the normal replication snapshot path.

## Tests

```sh
cargo test -p forcecraft mfa
cargo test -p forcecraft --bin forcecraft
```

The `mfa` module tests the published RFC 6238 SHA-1 vectors, base32 round-trips,
enrollment confirmation, wrong and expired codes, replay rejection and
single-use recovery codes. The protocol tests drive `handle_client` for
enrollment output, a complete TOTP login, a wrong password that must not reveal
MFA state, and the explicit unsupported-client refusal with no ticket issued.

## Limitations

- TOTP is the only second factor. WebAuthn, push approval, hardware tokens and
  SMS are not implemented.
- There is no server-wide "MFA required for everyone" policy and no recovery
  administrator workflow beyond a super user disabling
  another account's record. Recovery codes are the self-service fallback.
- A ticket remains a bearer credential for its normal lifetime. MFA protects
  ticket issuance; it does not make a copied ticket unusable.
- The optional LDAP simple-bind authenticator does not read directory MFA
  attributes. A locally enrolled ForceCraft TOTP gate still runs after a
  successful directory bind if the user has a local record.
- The secret is displayed once and is not re-displayed by `status`; a lost
  secret and all recovery codes require a super-user disable and re-enrollment.
