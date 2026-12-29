# Release signing key runbook

Status: release operations. This page is the full procedure for the optional
detached signature that may accompany a ForceCraft release. It covers creating
the key, storing it, publishing the public half, rotating it without a
verification gap, revoking it, verifying archives signed by an older key, and
responding to a suspected key compromise.

The signature is optional and off by default. Every release always publishes a
SHA-256 checksum for each archive; a checksum without a `.asc` file is
checksum-only, not broken, and the Windows archive checksum never has a `.asc`
file under the current policy. The packaging and release steps live in
`.github/workflows/build.yaml`; the release gate and sign-off table live in
[`release-clean-room.md`](release-clean-room.md). Read both before changing a
key.

## Current release status

`v0.2.0`, the first public release, is **checksum-only**. No
`FORCECRAFT_SIGNING_KEY` secret is configured, so the release publishes SHA-256
files and no `.asc` assets. The v0.2.0 notes and the sign-off table in
[`release-clean-room.md`](release-clean-room.md) state this explicitly. The
Windows x86_64 release archive `forcecraft-windows-x86_64.zip` publishes a SHA-256
checksum file only; the optional signature step covers the Linux tarball and
source archive checksum files, not the Windows checksum. Do not describe a
Windows archive as signed while this is the case.

This is the accepted state, not missing work. Issue #461 is closed: its
acceptance allowed either a working signature or an explicit checksum-only
release, and the project chose checksum-only. The signing key is optional and
can be added later; until a key is configured and a signed release is actually
published, do not describe a ForceCraft release as signed. When signing is
adopted, record that intent as a new open item rather than reopening #461.

## 0. Policy at a glance

- **Unsigned by default.** The release job publishes
  `forcecraft-linux-x86_64.tar.gz.sha256` for every Linux tarball,
  `forcecraft-windows-x86_64.zip.sha256` for every Windows archive and
  `forcecraft-<version>-source.tar.gz.sha256` for the source drop. It produces
  `.asc` files only for the Linux and source checksum files when the repository
  secret `FORCECRAFT_SIGNING_KEY` is set. The Windows checksum is always
  checksum-only until signing coverage is explicitly extended. A normal release
  has no `.asc`, and that is not a verification failure.
- **Checksum always.** A signature without a checksum check is incomplete. A
  checksum without a signature detects corruption but does not authenticate the
  publisher.
- **No placeholder signature.** Never commit a private key, invent a signature,
  or sign with an unverified key to make a release look complete. With the
  secret unset, the job must skip signing.
- **Publish before signing.** Publish the public key and its full fingerprint
  before the first release signed with that key. The fingerprint must be
  available through a channel separate from the release assets.
- **State the status.** Every release note says whether the release is
  checksum-only or signed, and names the fingerprint when it is signed. Section
  5a lists the required fields.

## 1. What is signed, and what trust it carries

The release job publishes these files:

| File | Purpose |
|---|---|
| `forcecraft-linux-x86_64.tar.gz` | Portable Linux release archive |
| `forcecraft-linux-x86_64.tar.gz.sha256` | Digest and archive name |
| `forcecraft-linux-x86_64.tar.gz.sha256.asc` | Optional detached signature over the Linux checksum file |
| `forcecraft-windows-x86_64.zip` | Flat Windows x86_64 release archive (five PE binaries, installer scripts, documents, SBOM and notices) |
| `forcecraft-windows-x86_64.zip.sha256` | Digest and archive name; checksum-only, no `.asc` file |
| `forcecraft-<version>-source.tar.gz` | AGPL Corresponding Source archive |
| `forcecraft-<version>-source.tar.gz.sha256` | Digest and archive name |
| `forcecraft-<version>-source.tar.gz.sha256.asc` | Optional detached signature over the source checksum file |

The Linux and source signatures cover their checksum files, not the archives
directly. That binds the digest and the archive filename together. A consumer
verifies the signature first, then checks the archive against the signed
digest:

```sh
gpg --verify forcecraft-linux-x86_64.tar.gz.sha256.asc \
  forcecraft-linux-x86_64.tar.gz.sha256
sha256sum -c forcecraft-linux-x86_64.tar.gz.sha256
```

The Windows archive has no `.asc` asset under the current signing policy.
Verify only its published checksum (or compare the digest with
`Get-FileHash .\forcecraft-windows-x86_64.zip -Algorithm SHA256` on Windows):

```sh
sha256sum -c forcecraft-windows-x86_64.zip.sha256
```

A good signature proves only that the matching key signed those bytes. It does
not prove who owns the key. The consumer must compare the signing fingerprint
with the value published through a separate channel, such as the release notes
or this repository. That out-of-band comparison is the actual trust decision.

A checksum-only release has no `.asc` file, so there is nothing to verify with
`gpg`. The whole check is the digest comparison, and a missing signature is
expected rather than a failure:

```sh
sha256sum -c forcecraft-linux-x86_64.tar.gz.sha256
sha256sum -c forcecraft-windows-x86_64.zip.sha256
```

## 2. Key model

Use one dedicated release key, separate from every personal, TLS, package or
service key. Do not reuse an existing key, and do not add encryption or
authentication usage that the release job does not need.

Two layouts work:

- **Single signing key.** One primary key with certify and sign usage. This is
  the simplest option and the examples below use it.
- **Certify-only primary plus signing subkey.** The primary key identifies the
  release identity and stays offline; a signing subkey does the work. Rotating
  the subkey keeps the published identity stable. Choose this when the project
  expects several rotations under one identity.

The release job imports the armored secret into an ephemeral `GNUPGHOME`,
signs the checksum, verifies its own output, and lets the runner discard the
keyring. The only long-lived online copy is the repository secret
`FORCECRAFT_SIGNING_KEY`. A second copy belongs in offline storage held by the
release manager.

Rules that do not bend:

- No private key, exported keyring, passphrase or revocation file in the
  repository, an issue, a pull request, a workflow log, a release asset or a
  chat message.
- Do not print the secret or enable shell tracing in a step that handles it.
- Do not add a placeholder key or a fabricated signature so the step always
  produces an `.asc`. With the secret unset, the job must skip signing.
- The signing key is not a substitute for the checksum. Publish both.

## 3. Create the key

Generate the key on a trusted machine, preferably offline, and keep the working
directory private. The commands below use an empty passphrase because the CI
runner cannot answer a prompt; the offline backup is the protection, not a
passphrase that exists only on the runner.

```sh
export GNUPGHOME="$(mktemp -d)"
chmod 700 "$GNUPGHOME"

gpg --batch --pinentry-mode loopback --passphrase '' --quick-generate-key \
  "ForceCraft Release Signing <release@forcecraft.invalid>" \
  ed25519 sign 3y
```

Adjust the user ID and lifetime to the project's policy. A short lifetime
forces a planned rotation; a long lifetime needs a calendar reminder. Record
the fingerprint immediately:

```sh
gpg --batch --with-colons --fingerprint "release@forcecraft.invalid" \
  | awk -F: '/^fpr:/ {print $10; exit}'
```

Export the public key, the armored secret, and a revocation certificate. The
revocation certificate is generated once and kept offline; it is the only way
to revoke cleanly if the secret is lost.

```sh
FPR="<fingerprint from the command above>"

gpg --armor --export "$FPR" > forcecraft-release-signing.pub.asc
gpg --armor --export-secret-keys "$FPR" > forcecraft-release-signing.key.asc
gpg --output forcecraft-revoke.asc --gen-revoke "$FPR"
```

Check the public export before publishing it:

```sh
gpg --show-keys --with-fingerprint forcecraft-release-signing.pub.asc
```

After the secret is copied into the repository secret and the offline backup,
remove the working copies. Overwrite or shred the files rather than leaving
them in a download directory. Delete the temporary `GNUPGHOME` only after the
backup has been checked.

## 4. Store the secret

1. Open the repository settings, then the Actions secrets page.
2. Create or update `FORCECRAFT_SIGNING_KEY` with the full contents of
   `forcecraft-release-signing.key.asc`, including the armor header and footer.
3. Restrict who can change repository secrets and who can dispatch a release
   workflow. A person who can edit the secret or the workflow can sign anything.
4. Store the offline copy of the secret key, the public key and the revocation
   certificate in separate controlled locations. Record the fingerprint, the
   creation date, the expiry date and the backup location in the release
   records, never the key material itself.

With the GitHub CLI and the exported armored key in the current directory:

```sh
gh secret set FORCECRAFT_SIGNING_KEY < forcecraft-release-signing.key.asc
```

The web form does the same thing. Set the secret once per key; a release does
not take a key argument.

The release job reads the secret into a step environment variable, imports it,
and signs. The key is visible to that step only; the runner and its keyring are
discarded after the job. A pull request from a fork does not receive secrets,
and the release job runs only from `master` on a schedule or manual dispatch.

If the secret is unset, the step exits before signing and the release publishes
only the checksum files (the Windows checksum is checksum-only either way).
That is the expected default state.

## 5. Publish the public key

Publish the public key and fingerprint before the first signed release, and
again before every rotation. Distribution channels, in order of preference:

1. The release notes for the first release signed with the key, including the
   full fingerprint and a link to the armored public key.
2. A stable project page or repository file that consumers can fetch without
   trusting the release assets themselves. A file in the repository is
   acceptable for the public key; the fingerprint in prose is the anchor.
3. A public keyserver, as a convenience only. Keyservers are not authoritative
   and can serve stale or third-party certifications. Never treat a keyserver
   lookup as the fingerprint check.

Publish at least the long fingerprint. Short key IDs are not a security
boundary and must not be used for comparison.

Consumers import the public key once, then verify each signed Linux or source
checksum file and compare the fingerprint printed by `gpg` with the published
value:

```sh
gpg --import forcecraft-release-signing.pub.asc
gpg --verify forcecraft-linux-x86_64.tar.gz.sha256.asc \
  forcecraft-linux-x86_64.tar.gz.sha256
gpg --fingerprint "<published fingerprint>"
```

### 5a. What the release note must contain

Every release note states the verification status plainly. A complete note
contains:

- the release version (`0.2.0` for the first public release), the date and the
  platform scope (`Linux x86_64` with the full GUI and platform-integration
  artifact; `Windows x86_64` release archive with five PE binaries, service
  path smoke-tested and desktop association unsupported);
- the published archive names, including
  `forcecraft-linux-x86_64.tar.gz`, `forcecraft-windows-x86_64.zip`,
  `forcecraft-<version>-source.tar.gz` and their `.sha256` files;
- the signing statement for each archive:
  - **Checksum-only (unsigned):** the archive has no `.asc` asset. Say so
    explicitly and give its `sha256sum -c` command. Do not imply a signature.
    The Windows archive checksum is always in this category while signing
    covers only the Linux and source checksum files.
  - **Signed:** for a Linux or source checksum, name the `.asc` asset, the
    signing key's full 40-hex fingerprint, the key user ID, and a stable link
    to the armored public key;
- the verification commands from section 1, including the fingerprint
  comparison for signed checksums;
- for a rotation: the old and new fingerprints, the cutover date, the overlap
  end date, and which releases each key signed;
- no private key, passphrase, revocation certificate, or other secret material.

Consumers should be able to decide from the release note alone whether the
download is checksum-only or signed, and which fingerprint to compare. "Signed"
without a fingerprint is not a usable statement.

## 6. Planned rotation with overlap

Rotate on a schedule, after a change of release manager, and whenever there is
any doubt about the secret. The goal is that every release has at least one
signature a consumer can tie to a published fingerprint, with no window in
which only an unpublished key is valid.

### 6a. Prepare

1. Create the new key as in section 3, on the same offline machine or a fresh
   one.
2. Export the new public key and fingerprint. Do not touch the current secret
   yet.
3. Keep the old public key available. Old releases remain verifiable only while
   consumers can obtain the old public key and its historical fingerprint.
4. Set a cutover date and an overlap end date. One or two release cycles, or
   about 90 days, is a practical overlap.

### 6b. Announce

Publish the new public key, its full fingerprint, the cutover date and the
overlap end date. State which releases are signed by the old key and which will
be signed by the new key. Put the same information in the release notes at
cutover. Consumers who automate verification need the date boundary, not just
a key.

### 6c. Cut over

1. Update `FORCECRAFT_SIGNING_KEY` to the new armored secret.
2. Dispatch the next release. The automated `.asc` is now produced with the new
   key. Verify locally that the published signature names the new fingerprint.
3. During the overlap, optionally co-sign the same checksum with the old key and
   upload the result as a second asset, for example
   `forcecraft-linux-x86_64.tar.gz.sha256.old.asc`. The release job signs once,
   so this second signature is a manual step by the release manager using the
   offline old key:

   ```sh
   gpg --batch --yes --armor --detach-sign \
     --local-user "<old fingerprint>" \
     --output forcecraft-linux-x86_64.tar.gz.sha256.old.asc \
     forcecraft-linux-x86_64.tar.gz.sha256
   ```

   Upload that file to the same release. Both signatures must verify against
   the same checksum. Do not replace the automated `.asc` with a hand-made one;
   keep the job's output as the primary signature.
4. After the overlap, stop publishing the old signature. Keep the old public
   key and fingerprint documented so archived releases can still be checked.

If a strict dual-signature overlap is not required, the minimum is: publish the
new key before cutover, switch the secret, and keep the old public key
available for the releases it signed. The release notes must make the date
boundary explicit.

### 6d. Retire the old key

Do not delete the old public key from the documentation at cutover. Mark it as
retired for new releases and state the last release it signed. Delete the old
secret from any online location that no longer needs it. If the old key is no
longer trusted at all, revoke it as in section 7 instead of merely retiring it.

## 7. Revocation

Revoke when the private key may have leaked, when the offline copy is lost in a
way that could expose it, when the key was used outside this procedure, or when
the project decides the key must not be trusted any more. Revocation is
permanent. Plan the replacement before publishing the revocation.

1. Retrieve the offline revocation certificate.
2. On the offline machine, import it into a temporary keyring that holds the
   key, then export the revoked public key:

   ```sh
   export GNUPGHOME="$(mktemp -d)"
   chmod 700 "$GNUPGHOME"
   gpg --import forcecraft-release-signing.key.asc
   gpg --import forcecraft-revoke.asc
   gpg --armor --export "<old fingerprint>" > forcecraft-release-signing-revoked.pub.asc
   ```

3. Verify that the revocation is present. In colon output the second field of
   the `pub` record is the validity; `r` means revoked:

   ```sh
   gpg --show-keys --with-colons forcecraft-release-signing-revoked.pub.asc \
     | awk -F: '/^pub:/ {print "validity=" $2}'
   ```

   The command must print `validity=r`. Any other value means the revocation
   did not import; do not publish until it does.

4. Publish the revoked public key and a short advisory: fingerprint, revocation
   date, the releases whose signatures remain historically valid, and the new
   fingerprint.
5. Remove `FORCECRAFT_SIGNING_KEY` or replace it with the new key's secret
   before the next release. Never sign a new release with a revoked key.
6. Keep the old releases and their signatures. A revoked key still proves which
   bytes it signed at the time; it just must not be trusted for anything signed
   after the revocation date.

A consumer checking an archived release may see a valid cryptographic signature
with a revocation warning. That is expected: the signature is old, the key is
now revoked. The correct conclusion is "this archive matches what the old key
signed", not "the old key is still trusted for new work".

## 8. Verify an archive signed by an older key

Use this when validating a release published before a rotation or after a
revocation. Verification has two independent parts: the signature and the
provenance of the key.

```sh
# 1. Import the public key that the release notes name for that release.
gpg --import forcecraft-release-signing-old.pub.asc

# 2. Check the signature and surface the status lines.
gpg --status-fd 1 --verify \
  forcecraft-linux-x86_64.tar.gz.sha256.asc \
  forcecraft-linux-x86_64.tar.gz.sha256 \
  | grep -E '^\[GNUPG:\] (GOODSIG|VALIDSIG|EXPKEYSIG|REVKEYSIG|BADSIG|ERRSIG|NO_PUBKEY)'

# 3. Compare the signing fingerprint with the historical published value.
gpg --fingerprint "<historical fingerprint>"

# 4. Check the archive against the checksum only after the signature is good.
sha256sum -c forcecraft-linux-x86_64.tar.gz.sha256
```

Interpretation:

| Status line | Meaning |
|---|---|
| `GOODSIG` and `VALIDSIG` | The signature is cryptographically valid. Compare the fingerprint. |
| `EXPKEYSIG` | Valid signature from an expired key. Accept only for releases signed before the expiry date. |
| `REVKEYSIG` | Valid signature from a revoked key. Accept only for releases signed before the revocation date. |
| `BADSIG` | The checksum file or signature was altered. Stop. |
| `ERRSIG` | The signature could not be checked, often a missing key or unsupported algorithm. Stop and resolve. |
| `NO_PUBKEY` | The public key is not in the keyring. Import the key named by the historical release notes; do not guess. |

Do not use a keyserver refresh to "fix" an old key automatically. Fetch the
public key from the archived release record, confirm its fingerprint against
the historical documentation, and only then import it.

## 9. Emergency response

Treat any of these as an incident: the secret appeared in a log or commit, the
offline backup is missing or copied to an untrusted host, a runner was
compromised, an unexpected release asset exists, or the signature on a current
release does not match the expected fingerprint.

1. **Stop.** Freeze releases and signing. Do not dispatch a new release until
   the scope is understood. An unsigned or checksum-only gap is safer than
   another signature from a suspect key.
2. **Contain.** Remove or replace `FORCECRAFT_SIGNING_KEY`. Revoke repository
   and workflow access that could have exposed it. If a runner or maintainer
   account was compromised, rotate those credentials too, not just the signing
   key.
3. **Revoke the key** if private material may have leaked. Follow section 7.
   If the key is merely lost but not exposed, a planned rotation may be enough;
   document why revocation was not required.
4. **Audit.** List recent release assets and their signatures. Check the
   workflow logs for unexpected runs, modified steps or secret access. Preserve
   the evidence before cleanup.
5. **Rebuild.** Rebuild affected artifacts from a known-good commit, regenerate
   the checksum, sign with the new key, and publish a new release. Do not
   re-sign unknown bytes and do not reuse a tainted artifact.
6. **Announce.** Publish the old and new fingerprints, the cutover time, which
   releases are affected and which remain valid. Tell consumers to re-verify
   downloads obtained during the incident window.
7. **Review.** Record the timeline, the root cause and the follow-up actions in
   the release records. Update this runbook if the response exposed a gap.

If the secret is lost and no compromise is suspected, releases may temporarily
publish the checksum only. Do not invent a replacement signature. Restore
signing after a new key is generated, published and stored.

## 10. Rotation checklist

- [ ] New key created offline with the expected usage and lifetime.
- [ ] Fingerprint recorded in the release records.
- [ ] Public key exported and published before cutover.
- [ ] Revocation certificate generated and stored offline, separately from the key.
- [ ] Secret key backed up offline and checked by re-importing it.
- [ ] `FORCECRAFT_SIGNING_KEY` updated only after the public key is published.
- [ ] First release signed by the new key verified locally; fingerprint matches.
- [ ] Old public key and last-signed release documented.
- [ ] Overlap signature published, or the date boundary stated in the notes.
- [ ] Old secret removed from online storage after the overlap.
- [ ] Release checklist sign-off records the new fingerprint and whether a
      signature was published.

## 11. Where the policy lives

- [`release-clean-room.md`](release-clean-room.md) — release gate, checksum
  naming and the optional signing summary.
- [`upgrade-rollback.md`](upgrade-rollback.md) — operator verification during a
  server upgrade.
- [`../Server/INSTALLATION_INSTRUCTIONS.md`](../Server/INSTALLATION_INSTRUCTIONS.md)
  — first-install download verification.
- `.github/workflows/build.yaml` — checksum generation, the opt-in signing step
  that reads `FORCECRAFT_SIGNING_KEY` for the Linux and source checksum files,
  and the Windows packaging job that publishes the checksum-only Windows
  archive and its `.sha256`.
- `scripts/check-release-windows-zip.ps1` — Windows archive and checksum gate.
- [`clean-room.md`](clean-room.md) and [`../NOTICE`](../NOTICE) — clean-room and
  redistribution policy for the release as a whole.
