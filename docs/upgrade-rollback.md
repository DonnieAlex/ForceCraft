# Server upgrade and rollback runbook

Use this for a planned binary or configuration upgrade on a ForceCraft server
host. It assumes the install layout from
[`Server/INSTALLATION_INSTRUCTIONS.md`](../Server/INSTALLATION_INSTRUCTIONS.md):
the binary at `/usr/local/bin/forcecraft`, the service account `forcecraft`, the
state root `/var/lib/forcecraft`, and the configuration directory
`/etc/forcecraft`. Adjust the paths when the install used different values.

A downgrade is not a normal operation. A newer server may upgrade
`metadata.db` on first start; an older binary must not open that database. To
roll back a schema change, restore the old data and the old binary together.

The desktop client does not check for updates and sends no usage data. It has
no hosted update or analytics endpoint, so an upgrade starts here, with a
release you selected and verified, not with an in-application prompt. The
recorded policy and its fail-closed rules are in
[`decisions/0002-update-analytics.md`](decisions/0002-update-analytics.md).

Retention, verification and pruning rules for checkpoints, rollback copies and
bundles are in [`backup-retention.md`](backup-retention.md).

Exercise the procedure on a disposable layout before a live window:

```sh
scripts/upgrade-drill.sh --timeout 60
```

The drill seeds a throwaway install, checkpoints and verifies a backup bundle,
replaces a staged binary and environment, starts and checks the data, then
restores the saved binary, environment and root and checks that post-upgrade
writes are gone. It runs the installer only with `--dry-run` and never touches
systemd, service accounts, `/etc`, `/var` or `/usr`. Without `--new-binary` the
replacement is a copy of the same build, so the run proves the procedure and
rollback pairing, not a metadata-schema upgrade. A recorded smoke run is in
[`gui-parity/evidence/EV-010/137-upgrade-drill.txt`](gui-parity/evidence/EV-010/137-upgrade-drill.txt).

## 1. Before the upgrade window

- [ ] Read the release notes and the linked issues; identify schema, protocol,
      configuration and on-disk changes.
- [ ] Record the current binary version and checksum:

      /usr/local/bin/forcecraft --version
      sha256sum /usr/local/bin/forcecraft

- [ ] Take a fresh checkpoint and build a backup bundle:

      fcc -u admin -p ssl:p4.example.com:1666 admin checkpoint
      scripts/backup-server.sh --root /var/lib/forcecraft \
        --dest /root/forcecraft-bundle-$(date +%F) \
        --checkpoint checkpoint.N

- [ ] Verify the bundle and do not continue on a failure:

      scripts/verify-backup.sh /root/forcecraft-bundle-$(date +%F)

- [ ] Copy the current binary, unit file and configuration aside:

      sudo cp -a /usr/local/bin/forcecraft /root/forcecraft.bin.before-upgrade
      sudo cp -a /etc/systemd/system/forcecraft.service /root/ 2>/dev/null || true
      sudo cp -a /etc/forcecraft /root/forcecraft-config.before-upgrade

- [ ] Confirm free space for the new binary, the bundle and a rollback copy of
      the state root.
- [ ] Announce the maintenance window; stop writers and clients that hold open
      files if the release notes require it.
- [ ] For a replica or edge topology, upgrade the commit/master first, then the
      edges, unless the release notes say otherwise.

## 2. Stop the service

```sh
sudo systemctl stop forcecraft
sudo systemctl status forcecraft --no-pager
```

For a manual install, stop the process with the same signal the unit uses and
confirm the port is closed.

Do not delete the live root. The rollback copy below is the safety net.

## 3. Save the rollback state

```sh
sudo cp -a /var/lib/forcecraft /var/lib/forcecraft.before-upgrade
```

Use a copy on separate storage when the host has room. Keep the bundle from
step 1 as well: the copy proves the exact pre-upgrade root, while the bundle is
the portable recovery artifact.

## 4. Install the new release

1. Stage the new binary outside the service path and verify the release
   download before extracting it:

   ```sh
   sha256sum -c forcecraft-linux-x86_64.tar.gz.sha256
   tar -xzf forcecraft-linux-x86_64.tar.gz
   ```

   A `.asc` beside the checksum is an optional detached signature; verify it as
   described in [`release-clean-room.md`](release-clean-room.md) when present.
   Compare the signing fingerprint with the value published for that release,
   not with a keyserver lookup. When a release crosses a key rotation, or an
   older archive is being re-verified, use the procedure in
   [`release-signing.md`](release-signing.md).
2. Stop the service if it is still running.
3. Replace the binary atomically:

   ```sh
   sudo install -m 0755 forcecraft /usr/local/bin/forcecraft
   ```

4. Re-run the installer only when the release changes the unit, service
   account, directories or environment defaults:

   ```sh
   sudo scripts/install-server-linux.sh --bind 0.0.0.0 --superuser admin
   ```

   The installer preserves existing environment values unless `--force` is
   passed. Review any warning about a changed bind, port or data directory.
5. Keep `/etc/forcecraft` and `/var/lib/forcecraft` ownership and private modes:

   ```sh
   sudo chown -R forcecraft:forcecraft /var/lib/forcecraft
   sudo chmod 700 /var/lib/forcecraft
   sudo chmod 600 /var/lib/forcecraft/metadata.db /var/lib/forcecraft/blobs.manifest
   ```

6. On an SELinux host with a custom data directory:

   ```sh
   sudo restorecon -Rv /var/lib/forcecraft
   ```

## 5. Start and verify

```sh
sudo systemctl daemon-reload
sudo systemctl start forcecraft
sudo systemctl status forcecraft --no-pager
sudo journalctl -u forcecraft -n 200 --no-pager
```

Check the journal for a schema upgrade, a metadata load failure, a TLS error or
a replication warning before declaring success.

From a client:

```sh
p4 -p ssl:p4.example.com:1666 -u admin info
p4 -p ssl:p4.example.com:1666 -u admin files //depot/...
p4 -p ssl:p4.example.com:1666 -u admin fstat //depot/<known-file>
p4 -p ssl:p4.example.com:1666 -u admin print //depot/<known-file>
```

Then verify:

- [ ] `info`, `files` and `fstat` return the expected server and head data.
- [ ] `print` bytes match a known checksum.
- [ ] A test workspace can sync and submit one change.
- [ ] Users, groups, protections, depots and streams are present.
- [ ] `fcc admin verifyblobs` reports zero missing/corrupt blobs.
- [ ] Replication peers reconnect and catch up, if configured.
- [ ] TLS clients trust the certificate; rotated certificates need re-trust.
      For scheduled leaf renewal, overlap and the client CA-file/map changes,
      see [`short-lived-certs.md`](short-lived-certs.md).

If any check fails, stop and use the rollback in section 6 instead of repairing
the live root in place.

## 6. Rollback

Use this when the new binary fails to start, fails verification, or changes
behavior that cannot wait for a fix.

1. Stop the service:

   ```sh
   sudo systemctl stop forcecraft
   ```

2. Restore the previous binary:

   ```sh
   sudo install -m 0755 /root/forcecraft.bin.before-upgrade /usr/local/bin/forcecraft
   ```

3. Restore the configuration if it changed:

   ```sh
   sudo rm -rf /etc/forcecraft
   sudo cp -a /root/forcecraft-config.before-upgrade /etc/forcecraft
   ```

4. Move the failed root aside and restore the pre-upgrade root:

   ```sh
   sudo mv /var/lib/forcecraft /var/lib/forcecraft.failed-upgrade
   sudo cp -a /var/lib/forcecraft.before-upgrade /var/lib/forcecraft
   sudo chown -R forcecraft:forcecraft /var/lib/forcecraft
   sudo chmod 700 /var/lib/forcecraft
   sudo restorecon -Rv /var/lib/forcecraft 2>/dev/null || true
   ```

5. Start and repeat the verification in section 5.

Keep the failed root until the cause is understood. Do not run an older binary
against a database that the newer binary already upgraded; restore both the
binary and the data as a pair.

## 7. Windows service notes

Use the elevated PowerShell installer with `-WhatIf` first. Stop the service
before replacing the executable, keep a copy of the old executable and the
state directory, and restore both together on rollback. The service name is
`ForceCraft`; use `Restart-Service ForceCraft` and the Windows event log in
place of systemd.

## 8. Replicas and edges

- Upgrade the commit/master first, then replicas and edges, unless the release
  notes define a different order.
- Keep the replication secret and CA files in place across the upgrade.
- If the release notes require the legacy replication flag during a rolling
  upgrade, set `FORCECRAFT_REPL_ALLOW_LEGACY=1` only for the transition and
  remove it once every peer is upgraded.
- Verify that a replica can read and that an edge can pull/push after the
  upgrade.

## 9. Post-upgrade cleanup

- Keep the pre-upgrade bundle and rollback root until the next successful
  upgrade and verification, and for at least 14 days afterwards. Follow the
  pruning proof in [`backup-retention.md`](backup-retention.md) before removing
  either one.
- Remove the staged binary and temporary logs.
- Record the version, commit, checksum and verification result in the change
  record.
- Update the client and GUI on admin workstations when the protocol or trust
  material changed.
