# Decision 0007 — macOS is unsupported

Status: accepted, 2026-12-08. Issue: #481. Supersedes no earlier record.
Unchanged by the 2026-12-13 scope change: macOS stays unsupported.

> Status update 2026-12-29: the macOS decision below is unchanged. The Windows
> server+CLI release build and native service install smoke were verified from
> source in GitHub Actions run 52569376538, and the release now also publishes
> the flat Windows server+CLI+installer archive
> `forcecraft-windows-x86_64.zip` (checksum-only, no GUI or desktop
> association), validated from its unpacked files in CI. References below to
> Windows as build groundwork and to the Linux tarball as the only published
> archive record the 2026-12-08 context of this decision.

## 1. Question

ForceCraft publishes one release artifact for Linux x86_64. Windows has build
groundwork, and the source contains a few conditional branches for macOS. Does
the project support macOS, and what would have to exist before it could? The
answer must keep the README, the installer guide, the desktop-client notes and
the website drafts from suggesting a capability that is not shipped.

## 2. What exists today

- No macOS artifact, archive, package, application bundle, installer, service
  definition, document type or release download. At the time of this decision
  the only published archive was `forcecraft-linux-x86_64.tar.gz`; the Windows
  server+CLI archive added later is recorded in the status update above and is
  not a macOS artifact.
- No macOS build host, signing identity, notarization step, packaging job or CI
  runner. No maintainer has recorded a macOS build or a macOS acceptance run.
- A small number of conditional source branches exist for keyring selection,
  appearance detection and the Unix socket path. They are unmaintained
  fallbacks. No test compiles or exercises them on macOS, and they are not
  evidence of support.
- The platform statement is already consistent in the main documents: Linux
  x86_64 is supported, Windows is build groundwork only, and macOS is
  unsupported. The website drafts say the same.
- The two website draft branches are frozen. Their platform note already reads
  that Linux is the supported target, Windows has groundwork only, and macOS is
  not supported, so this decision records no site correction and does not edit
  either branch.

## 3. Decision

macOS is **not supported** for the 0.2.x line and is not a planned target.

No macOS binary, package, installer, download link, platform badge, CI job,
service file or document association will be published or implied. The platform
statement stays:

> Linux x86_64 is the supported platform. Windows is build groundwork only.
> macOS is not supported.

The reasons are cumulative:

1. **No build path.** There is no maintained macOS host or toolchain record, so
   no release binary can be produced or reproduced.
2. **No trust path.** A macOS build needs a signing identity and a notarization
   step before users can open it without bypassing platform protections. The
   project has neither, and its release signing is currently checksum-only.
3. **No packaging path.** An application bundle, disk image or package, its
   version metadata, its install and removal steps, and its provenance rows do
   not exist.
4. **Desktop assumptions are Linux-shaped.** The single-instance socket, the
   runtime directory, the desktop entry, the opener and the menu conventions
   were designed and tested for Linux. Treating the shared Unix branch as macOS
   behaviour would be a guess.
5. **No test or response capacity.** Supporting a platform means building it,
   testing it on every release, answering platform-specific reports and
   maintaining its documentation. None of that capacity is recorded.
6. **An unsupported claim costs more than silence.** Publishing a build that
   cannot be verified would mislead users and make the support table false.

## 4. Prerequisites for future support

A future decision may reverse this record only when all of the following are
named and evidenced:

1. **Build host.** A maintainer-controlled macOS machine or virtual host, its
   architecture, the exact OS and toolchain versions, and a repeatable release
   build command.
2. **Signing and notarization.** A platform code-signing certificate, the
   hardened-runtime settings, the notarization submission and stapling steps,
   the verification command, and how the result fits the existing checksum and
   signature policy.
3. **Packaging.** An application bundle and a disk image or installer package,
   a bundle identifier and version metadata, per-architecture or universal
   artifacts, install and uninstall behaviour, and asset provenance.
4. **Service integration.** A service definition for the platform's service
   manager, including paths, permissions, logging, restart policy and removal,
   if the server is to run as a background service.
5. **GUI backend assumptions.** The windowing and event backend, file and folder
   dialogs, Open With and Show In, menu-bar conventions, single-instance and
   focus behaviour, document types, high-DPI scaling, accessibility and
   case-sensitive filesystem handling.
6. **CI and tests.** A macOS runner or self-hosted host that builds, tests and
   packages on every round, with artifact verification and a live launch-path
   and server round-trip recorded as evidence.
7. **Release and documentation.** Updated platform table, README, security
   policy, installation guide, desktop-client notes, release notes, download
   assets and website copy. The public statement changes only after the artifact
   exists and is verified.
8. **Ownership.** A named maintainer accountable for macOS builds, security
   reports and release upkeep.

## 5. Rejected options

- **Add macOS support now.** Rejected: none of the section 4 prerequisites
  exists.
- **Publish an unsigned or unnotarized experimental build.** Rejected: users
  cannot verify it, and the platform will block or warn on it. An experimental
  label would not make the support table honest.
- **Describe the shared Unix branches as macOS support.** Rejected: compiled
  conditional code is not a tested capability.
- **Remove the conditional branches to avoid confusion.** Rejected: they are
  harmless, small and may reduce future work. This decision changes wording, not
  code.
- **Promote Windows to a second supported target at the same time.** Rejected:
  Windows has build groundwork only and remains outside the supported set.
- **Mention macOS in installer or download copy as "coming soon".** Rejected: a
  roadmap hint on a release page reads as a commitment the project has not
  made.

## 6. Wording rules

Use the three-part sentence from section 3 wherever platform scope is stated.
Do not write "cross-platform", "all platforms", "Windows, macOS and Linux", or
list macOS beside a download. Do not describe the Unix socket, the runtime
directory, the desktop entry or the GTK theme detection as macOS features. Do
not add macOS install steps to the server guide or the cross-machine test.

## 7. What remains open

- [PENDING] No macOS artifact, signing identity, packaging step or CI job.
- [PENDING] The conditional macOS source paths remain untested and are not a
  support claim.
- [PENDING] The frozen website drafts already state that macOS is unsupported;
  no correction was needed and neither branch was edited.
- [PENDING] Two roadmap documents still list "macOS support" among remaining
  items. That wording is a backlog phrase, not a commitment; the next roadmap
  refresh should point it at this record.
- [PENDING] Release signing is checksum-only by policy (the signing key is
  optional and none is configured); a macOS build would need its own signed and
  notarized path.

## 8. Conditions for revisiting

Reopen this decision when a maintainer commits a build host, a signing and
notarization path, packaging, CI and a named owner, and records the evidence
required by section 4. Until then the supported platform remains Linux x86_64,
Windows remains build groundwork only, and macOS remains unsupported.
