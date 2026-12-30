# Public-release clean-room checklist

Status: release gate. Use this before publishing a tarball, package or public
repository snapshot. It extends `docs/clean-room.md` with the checks that only
matter at release time: shipped prose, assets, notices, binary contents and the
review record.

If any item fails, stop the release. Fix the tree or document why the item is a
compatibility-only exception in the release issue. Do not ship first and audit
later.

## 1. Freeze and scope

- [ ] The release commit is named and the working tree is clean.
- [ ] The release includes only the intended binaries, scripts, docs and
      assets; no experiment, local target tree or abandoned branch is bundled.
- [ ] Every behaviour change since the last release has a merged PR and an
      issue reference.
- [ ] No secret, token, private key, customer path or local credential is in
      the commit, evidence or release notes.

## 2. Prose and compatibility

- [ ] `scripts/check-original-prose.sh` passes.
- [ ] `scripts/check-evidence-index.sh` passes: every numbered
      `docs/gui-parity/evidence/EV-010/` file has a unique, contiguous number
      and is named by the evidence index.
- [ ] New help text, manuals, dialogs, tooltips and long literals were written
      for ForceCraft, not copied from the reference.
- [ ] Parity runs compare fields and syntax with comment/help blocks stripped;
      no copied prose was restored to make a diff pass.
- [ ] Every compatibility-only string is short and functional: a command, field
      name, accepted value, syntax token or parsed status line.
- [ ] `docs/agents/original-prose.md` and the remediation notes still describe
      the current tree.

## 3. Assets and notices

- [ ] `NOTICE` is present, current and included in the release.
- [ ] `ASSETS.md` lists every image, icon, logo, screenshot, font and stylesheet
      that ships, with an origin or licence.
- [ ] No vendor icon, logo, screenshot, theme, cursor, translation or other
      visual asset is present.
- [ ] Generated images have their editable source next to them where practical.
- [ ] The matching Corresponding Source is published at the release version as
      `forcecraft-<version>-source.tar.gz` and the release notes link to it and
      to the released commit. The project is AGPL-3.0-only; see
      `docs/licensing.md` and
      [`decisions/0004-source-distribution.md`](decisions/0004-source-distribution.md)
      for the distribution, visibility and network-service obligations.
- [ ] Third-party dependency licences are compatible with the project licence.
      Run the repeatable audit against the locked graph:

      scripts/audit-third-party.sh

      It prints the direct dependencies and fails on a copyleft-only or
      undeclared licence. MPL-2.0 and embedded-font licences are review items;
      `docs/third-party.md` records why they are compatible and what notice the
      release must carry.
- [ ] The release material includes the MPL-2.0 and font notices described in
      `docs/third-party.md` when the GUI binary ships. Both release archives
      carry the project text as `THIRD-PARTY-NOTICES.md`; it identifies the
      MPL-covered crates, the embedded fonts and their licences, and points at
      the upstream crate distributions.
- [ ] Both release archives also carry the third-party index as
      `THIRD-PARTY.md` (the release copy of `docs/third-party.md`).
- [ ] Both release archives carry the generated `THIRD-PARTY-LICENSES.txt`: the
      deterministic index of resolved registry packages and the full licence
      texts. It is generated from the locked graph with
      `scripts/generate-third-party-notices.py`, verified with `--check`, and
      published beside the Linux tarball as well. A package without a shipped
      licence file uses the canonical fallback under
      `third-party/licence-texts/`; `--check` fails if any declared licence has
      neither source.

## 4. Build and package contents

- [ ] Release binaries are built from the frozen commit:

      cargo build --release -p forcecraft --bins
      cargo build --release -p forcecraft-gui
      cargo build --release -p forcecraft -p forcecraft-client -p forcecraft-gui   # Windows runner

- [ ] The packaged tarball contains the expected binaries, installer/runbook
      material, the SBOM, `NOTICE`, `ASSETS.md`, the licence and the release
      notes. The layout is flat and fixed:

      ```
      forcecraft-linux-x86_64.tar.gz (17 flat entries)
      ├── forcecraft                 server
      ├── forcecraft-proxy           proxy
      ├── forcecraft-broker          broker
      ├── fcc                        command-line client
      ├── forcecraft-gui             desktop client
      ├── install-server-linux.sh    server installer
      ├── install-client-linux.sh    single client (GUI + CLI) installer
      ├── forcecraft.svg             original scalable icon
      ├── INSTALLATION_INSTRUCTIONS.md
      ├── USER-GUIDE.md              client install, state locations, cleanup
      ├── forcecraft-sbom.cdx.json   CycloneDX SBOM (also published beside)
      ├── NOTICE
      ├── LICENSE                    project licence text
      ├── ASSETS.md
      ├── THIRD-PARTY.md             release copy of docs/third-party.md
      ├── THIRD-PARTY-NOTICES.md     MPL-2.0 and embedded-font notices
      └── THIRD-PARTY-LICENSES.txt   generated dependency licence texts
      ```

      `scripts/check-release-tarball.sh forcecraft-linux-x86_64.tar.gz` verifies
      the exact 17-entry flat layout, every required entry, the key notice
      content, the original `forcecraft.svg` bytes, the client installer's MIME
      set, `--mime`, `--default` and `--uninstall` options, and the absence of
      non-release or nested paths. The packaging job runs it before the archive
      is uploaded. The archive is flat: the client installer is run from the
      directory the user unpacks, as described in
      [`os-integration.md`](os-integration.md).
- [ ] The Windows x86_64 release archive has 1:1 binary, SBOM and notice parity
      with the Linux tarball: the same five release-built executables as
      Windows x86_64 PE binaries, the platform-specific Windows installer
      scripts, the flat installation and checklist documents, the SBOM and the
      complete notice set. Each platform ships exactly two installer scripts
      (server and clients). The layout is flat and fixed at 17 entries:

      ```
      forcecraft-windows-x86_64.zip (17 flat entries)
      ├── forcecraft.exe                 server (Windows x86_64 PE)
      ├── forcecraft-proxy.exe           proxy (Windows x86_64 PE)
      ├── forcecraft-broker.exe          broker (Windows x86_64 PE)
      ├── fcc.exe                        command-line client (Windows x86_64 PE)
      ├── forcecraft-gui.exe             desktop client (Windows x86_64 PE)
      ├── install-server-windows.ps1     single native service installer
      ├── install-user-windows.ps1       single per-user CLI and desktop client installer
      ├── INSTALLATION_INSTRUCTIONS.md   release copy of Server/INSTALLATION_INSTRUCTIONS.md
      ├── WINDOWS-SERVICE-SMOKE.md       release copy of docs/windows-service-smoke.md
      ├── USER-GUIDE.md                  short client install, settings and cleanup guide
      ├── forcecraft-sbom.cdx.json       CycloneDX SBOM
      ├── NOTICE
      ├── LICENSE                        project licence text
      ├── ASSETS.md
      ├── THIRD-PARTY.md                 release copy of docs/third-party.md
      ├── THIRD-PARTY-NOTICES.md         MPL-2.0 and embedded-font notices
      └── THIRD-PARTY-LICENSES.txt       generated dependency licence texts
      ```

      `scripts/package-release-windows.ps1` stages this flat layout and writes
      the deterministic zip together with its checksum file. It requires the
      release build of all five executables, the generated SBOM and
      `THIRD-PARTY-LICENSES.txt`, asserts PE x86_64 headers for every binary,
      and rejects non-PE inputs. The Windows archive carries only those 16
      entries: no desktop registration helper, elevated-prompt wrapper,
      separate icon file, registry
      fragment, nested path, build output, cache, editor file or key material.
      The three parity binaries (`forcecraft-proxy.exe`,
      `forcecraft-broker.exe` and `forcecraft-gui.exe`) are release-built,
      PE-checked and string-scanned, but their runtime behaviour on Windows is
      not live-smoke tested; only the `forcecraft.exe`/`fcc.exe` service path
      and the `install-user-windows.ps1` user install/uninstall path are
      live-smoke tested. Windows desktop association and the single-instance
      listener remain unsupported; the Linux tarball remains the only artifact
      with desktop registration.
- [ ] `scripts/check-release-windows-zip.ps1 forcecraft-windows-x86_64.zip`
      verifies every required entry and its content, the checksum file format
      and digest, the PE headers and x86_64 machine type of all five binaries,
      the PowerShell parser result and expected options in the service and user
      installers (including CLI, Start Menu, embedded icon, `-WhatIf` and user
      Path markers), the flat document references, the
      SBOM structure and the notice markers, and rejects forbidden or
      unexpected entries. The throwaway-archive tests in
      `scripts/tests/test-release-windows-zip.ps1` cover acceptance, missing
      and forbidden entries, bad checksums, non-PE binaries for every
      executable, broken installer syntax and deterministic packaging output.
      The Windows CI workflow scans all five binaries, runs both the tests and
      the gate, and then extracts the archive and live-smokes the packaged
      service and the user installer.
- [ ] The matching source drop is built from the same commit with
      `git archive --format=tar.gz --prefix=forcecraft-<version>/ HEAD` and is
      published beside the binary tarball. It contains the tracked tree —
      `LICENSE`, `NOTICE`, `Cargo.toml`, `Cargo.lock`, `Server/`, `Client/`,
      `Gui/` and `docs/` — and no `target/`, `.git/` or untracked local file.
      `scripts/check-source-archive.sh forcecraft-<version>-source.tar.gz`
      verifies the layout, and the packaging job runs it before upload.
- [ ] The archive contains no prebuilt `.desktop` file, MIME definition, icon
      theme entry, registry fragment or automatic association hook. It does
      carry `install-client-linux.sh` as the single, opt-in per-user client
      install step: the user runs it from the unpacked directory to install
      `fcc` and `forcecraft-gui`, advertise the supported text/code/config
      types and PNG, install the original `forcecraft.svg` and write
      `Icon=forcecraft`; `--mime` narrows the advertised set and `--default`
      claims only types with no existing handler. Unpacking alone still
      registers no OS association. See [`os-integration.md`](os-integration.md).
- [ ] The Linux client installer syntax, behaviour and packaged path checks
      pass (`scripts/tests/test-install-client-linux.sh` and
      `scripts/tests/test-release-tarball-desktop.sh`). Both check every
      registered type, refusal reasons, `--mime`, `--default`, uninstall and
      icon ownership; the installer's syntax is checked before the tests in
      the parity job.
- [ ] The tarball contains no `target/`, cache, editor backup, local settings,
      test certificate, private key or vendor binary.
- [ ] `forcecraft-sbom.cdx.json` was generated from the frozen lockfile with
      `scripts/generate-sbom.sh`, parses as JSON, names a positive number of
      packages and is byte-identical on a second run
      (`scripts/generate-sbom.sh --check`). It ships inside both the Linux
      tarball and the Windows archive and is published beside the Linux tarball.
- [ ] The installers still stage everything their packages promise; a clean
      Linux install and first start were checked, and the Windows service smoke
      runs from the unpacked Windows archive in CI.
- [ ] A checksum accompanies every published archive and matches the uploaded
      bytes. The release publishes `forcecraft-linux-x86_64.tar.gz.sha256`
      beside the tarball, `forcecraft-windows-x86_64.zip.sha256` beside the
      Windows archive and `forcecraft-<version>-source.tar.gz.sha256` beside the
      source archive; verify them as described in section 5.

## 5. Checksums and optional signing

Every published archive — the Linux binary tarball, the Windows binary archive
and the source drop — ships beside a SHA-256 checksum file. The packaging jobs
write each pair in the same directory and the release publishes both, so the
file name in the checksum line matches the name the download saves.

### 5a. Naming

| Artifact | File name |
|---|---|
| Portable Linux tarball | `forcecraft-linux-x86_64.tar.gz` |
| Linux SHA-256 checksum | `forcecraft-linux-x86_64.tar.gz.sha256` |
| Windows x86_64 release archive | `forcecraft-windows-x86_64.zip` |
| Windows SHA-256 checksum | `forcecraft-windows-x86_64.zip.sha256` |
| Source archive | `forcecraft-<version>-source.tar.gz` |
| Source SHA-256 checksum | `forcecraft-<version>-source.tar.gz.sha256` |
| CycloneDX SBOM | `forcecraft-sbom.cdx.json` |
| Generated licence texts | `THIRD-PARTY-LICENSES.txt` |
| Optional detached signatures | `forcecraft-linux-x86_64.tar.gz.sha256.asc`, `forcecraft-<version>-source.tar.gz.sha256.asc` |

Each checksum file is a standard `sha256sum` line: digest, two spaces and the
archive name. `sha256sum -c` accepts it with no extra options. The optional
signatures are detached and cover the Linux and source checksum files only, so
one signature protects both the digest and the archive name for each of those
archives. The Windows checksum file is published without a detached signature
(checksum-only) unless signing coverage is explicitly extended to it; do not
expect `forcecraft-windows-x86_64.zip.sha256.asc` in a release.

### 5b. Verification

Download each archive and its checksum into the same directory, then run:

    sha256sum -c forcecraft-linux-x86_64.tar.gz.sha256
    sha256sum -c forcecraft-windows-x86_64.zip.sha256
    sha256sum -c forcecraft-<version>-source.tar.gz.sha256

The commands print `forcecraft-linux-x86_64.tar.gz: OK`,
`forcecraft-windows-x86_64.zip: OK` and
`forcecraft-<version>-source.tar.gz: OK`. On Windows without `sha256sum`,
compare the published Windows digest with
`Get-FileHash .\forcecraft-windows-x86_64.zip -Algorithm SHA256`. Any other
result means the download is incomplete or altered; delete it and fetch it
again before unpacking. When a signature is published for a Linux or source
checksum, check it too:

    gpg --verify forcecraft-linux-x86_64.tar.gz.sha256.asc \
      forcecraft-linux-x86_64.tar.gz.sha256
    gpg --verify forcecraft-<version>-source.tar.gz.sha256.asc \
      forcecraft-<version>-source.tar.gz.sha256

The Windows archive has no `.asc` file; verifying its checksum does not
authenticate the publisher, only the bytes against the published digest.

A good signature only proves that the key which made it signed the checksum.
Compare the signing key fingerprint with the value published in the release
notes or project documentation, obtained through a separate channel. Import the
release public key first if it is not in the local keyring.

A Linux or source checksum without a `.asc` file is a normal checksum-only
release; the absent signature is not a verification failure by itself, only a
missing optional assurance. The Windows checksum never has a `.asc` file under
the current policy.

### 5c. Optional signing and key handling

Signing is opt-in. The default build publishes the checksum and no signature.
The complete key lifecycle — generation, offline backup, public-key
distribution, rotation with an overlap window, revocation, verification of
archives signed by an older key and emergency response — is in
[`release-signing.md`](release-signing.md). The summary below is the release
gate; the runbook is authoritative for the procedure.

Enabling it is a deliberate repository setting, not a per-release step:

1. Create a dedicated release key or signing subkey. Do not use a personal key.
   An unprotected key is simplest for CI because no passphrase prompt can be
   answered on the runner; protect it with an offline backup instead.
2. Export the public key and record its fingerprint for publication.
3. Store the ASCII-armored private key as the repository secret
   `FORCECRAFT_SIGNING_KEY`. Do not paste it into an issue, commit, workflow
   file or release note.
4. The release job imports the key into the ephemeral runner keyring, signs
   both `forcecraft-linux-x86_64.tar.gz.sha256` and
   `forcecraft-<version>-source.tar.gz.sha256`, verifies each signature locally
   and publishes the `.asc` files beside the other assets. The keyring and the
   secret are discarded with the runner. The Windows archive checksum is not
   signed by this step and remains checksum-only until signing coverage is
   extended and documented.

Key handling rules:

- Never commit a private key, exported keyring, passphrase or key backup.
- Keep the only online copy in the repository secret and the only other copy in
  an offline backup owned by the release manager.
- Publish the public key and fingerprint separately from the artifacts, for
  example in the release notes, so consumers can check the signer.
- Rotate by publishing the new public key and fingerprint, releasing once with
  the new secret, then removing the old secret. Retire a key immediately if it
  may have leaked; do not keep signing with it.
- If the secret is unset, the workflow skips signing and publishes only the
  checksum. Do not add a placeholder key or a fake signature to make the step
  always produce an `.asc`.

The release checklist below records whether the checksum was verified and
whether a signature was published.

## 6. Binary string scan

Run the scanner on every binary that ships:

    scripts/scan-release-strings.sh \
      target/release/forcecraft \
      target/release/forcecraft-proxy \
      target/release/forcecraft-broker \
      target/release/fcc \
      target/release/forcecraft-gui

On the Windows runner the same five shipped executables are scanned with the
`.exe` suffix under `target/release`. With no paths it scans the default release
binaries that exist under
`target/release`. A clean run prints `clean`. A nonzero run prints each marker;
review every hit. Rebuild the release binaries from the frozen commit before
scanning: a stale binary from an earlier tree can still contain prose that the
current source no longer has. A hit is acceptable only when it is a short
functional compatibility token or a nominative trademark reference required by
`NOTICE`.
Expressive vendor prose, marketing text and copied notices are not acceptable.

The detection names are nominative and exist only to find accidental copies.
They do not grant any licence or endorsement.

## 7. Review evidence

- [ ] The release PR links the prose, asset and binary-scan results.
- [ ] Review comments identify any intentional compatibility string and why it
      is functional.
- [ ] Numbered evidence under `docs/gui-parity/evidence/EV-010/` covers the
      behaviour claimed in the release notes, is listed in that directory's
      `README.md` and passes `scripts/check-evidence-index.sh`.
- [ ] The release notes are original ForceCraft prose and describe only what
      the build actually does.
- [ ] A second reviewer signed the checklist; security-sensitive changes also
      carry the threat note required by the orchestration rules.

## 8. Sign-off

Release numbers are rolling: the build workflow derives `<series>` from the
server manifest and increments the patch number only when the head commit
differs from the latest release tag. A rerun on the same commit keeps its
number and refreshes that release in place.

Record the release version, commit, reviewer, date and any accepted exception:

| Field | Value |
|---|---|
| Version | `0.2.0` |
| Commit | `2e421b3dace9d8f913f8653da66b3e7ed1eea710` |
| Reviewer | DonnieAlex (maintainer) |
| Date | 2026-12-07 |
| Accepted exceptions | Checksum-only release: no `FORCECRAFT_SIGNING_KEY` is configured, so no `.asc` asset exists. Single reviewer; no independent second reviewer was available. Store+lazy metadata remains opt-in. |
| Prose check | Pass (`scripts/check-original-prose.sh`) |
| Asset review | v0.2.0 notes list every asset with size and SHA-256; six assets present |
| Binary scan | Pass (release workflow binary scan) |
| Tarball inspection | Pass; 14 entries (`scripts/check-release-tarball.sh`) |
| Third-party licence texts | 477 registry packages, 246 unique texts, 823,200 bytes; tarball gate passes |
| Source archive | 1090 entries; `scripts/check-source-archive.sh` passes; SHA-256 `b7937ceaafd8f7d2d1b06326f296b4e160599db964f041eb63bf630accbca2e3` |
| SBOM | CycloneDX 1.5, 369,839 bytes |
| Checksum (binary and source) | Binary `6bb465735f5158368c9a30f20c0de8799d5210dac1752220522cbc1824e3bdd5`; source `b7937ceaafd8f7d2d1b06326f296b4e160599db964f041eb63bf630accbca2e3` |
| Signature (optional) | None: checksum-only release |
| Signing key fingerprint | Not applicable: no release key is configured |

The counts above record the 0.2.0 sign-off, when the tarball had 14 entries. The
consolidated release stages the two Linux installers and the original
`forcecraft.svg` icon (17 entries) and also
publishes the flat Windows archive `forcecraft-windows-x86_64.zip` (17 entries,
carrying the same five release binaries, SBOM and notice set as the Linux
archive, plus two platform-specific Windows installers) and its
checksum-only `.sha256` file; the sign-off row must record the counts
and checksums from the artifacts built for that release. The notice generator
now includes canonical fallback texts for crates that ship no licence file: as
of 2026-12-08 it reports 477 registry packages, 250 unique texts and 838,050
bytes. Regenerate the artifact for the next release and record the then-current
counts in that sign-off.

## 9. Where the policy lives

- `docs/clean-room.md` — the standing clean-room and compatibility policy.
- `docs/agents/original-prose.md` — the prose rules and review notes.
- `NOTICE` — trademark and clean-room notice.
- `ASSETS.md` — asset provenance.
- `docs/third-party.md` — dependency licences, notices and release actions.
- `docs/decisions/0006-licence-text-fallback.md` — canonical fallback texts for
  crates that ship no licence file.
- `scripts/check-original-prose.sh` — source prose gate.
- `scripts/check-evidence-index.sh` — numbered GUI evidence index gate.
- `scripts/audit-third-party.sh` — locked dependency licence audit.
- `scripts/check-release-tarball.sh` — required file, notice, original icon,
  client installer MIME options and path inspection for a packaged release
  tarball.
- `scripts/check-release-windows-zip.ps1` — required entries, PE headers,
  installer syntax/markers, SBOM, notices, checksum and forbidden-entry
  inspection for the published Windows archive.
- `scripts/package-release-windows.ps1` — flat Windows archive staging and
  deterministic zip/checksum creation.
- `scripts/tests/test-release-windows-zip.ps1` — throwaway-archive cases for
  the Windows gate and deterministic packaging.
- `scripts/tests/test-release-tarball-desktop.sh` — throwaway-archive check for
  the consolidated Linux package and packaged client installer path.
- `scripts/check-source-archive.sh` — required tree and forbidden-path
  inspection for the AGPL source archive.
- `scripts/generate-third-party-notices.py` — deterministic dependency index and
  licence texts from the locked graph.
- `scripts/generate-sbom.sh` — deterministic CycloneDX SBOM from the locked
  graph.
- `scripts/scan-release-strings.sh` — shipped-binary marker scan.
- `.github/workflows/build.yaml` — Linux package, Windows package job, checksum
  generation and optional signing step for the Linux/source checksums; the
  release comment block names the opt-in secret.
- `.github/workflows/windows.yaml` — Windows release packaging, archive gate,
  binary scan, checksum and packaged service smoke on `windows-latest`.
- [`release-signing.md`](release-signing.md) — full release-key runbook:
  creation, storage, publication, rotation, revocation, old-signature
  verification and incident response.
