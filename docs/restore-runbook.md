# Server restore runbook

Use this when a server host is lost or a checkpoint must be rolled back. It
assumes a backup bundle created by the repository's backup path
(`metadata.db`, `blobs/`, `blobs.manifest`) and the matching configuration.

How long to keep checkpoints, rollback copies and bundles, and what must be
proven before pruning, is defined in
[`backup-retention.md`](backup-retention.md). Read it before deleting any
recovery copy.

## 1. Before touching the host

- Stop writes; put the service in maintenance or stop it.
- Confirm the bundle is complete and readable:

```sh
scripts/verify-backup.sh /path/to/backup-bundle
```

Do not continue on a nonzero exit. A missing or corrupt blob is a failed
backup, not a partial restore.

- Record the current version and the target version. A newer server may upgrade
  the schema on first start; a downgrade is not supported.
- Confirm free space for the database plus the blob store.
- Keep the current data and configuration directories as a rollback copy.

## 2. Stop the service

```sh
sudo systemctl stop forcecraft
```

Do not delete the current root yet.

## 3. Rollback copy

```sh
sudo cp -a /var/lib/forcecraft /var/lib/forcecraft.before-restore
sudo cp -a /etc/forcecraft /etc/forcecraft.before-restore
```

Adjust the paths when `--data-dir`/`--config-dir` were customized.

## 4. Restore

Restore the bundle into the configured data root. Preserve ownership and
private modes:

```sh
sudo rm -rf /var/lib/forcecraft/*
sudo cp -a /path/to/backup-bundle/. /var/lib/forcecraft/
sudo chown -R forcecraft:forcecraft /var/lib/forcecraft
sudo chmod 700 /var/lib/forcecraft
```

The environment file and TLS material live in the configuration directory;
restore them from the same backup or recreate them from the runbook. Do not
copy a private key to a world-readable location.

On an SELinux host with a custom data directory:

```sh
sudo restorecon -Rv /var/lib/forcecraft
```

Check the journal for AVC denials after the first start.

## 5. Start and verify

```sh
sudo systemctl start forcecraft
sudo systemctl status forcecraft --no-pager
sudo journalctl -u forcecraft -n 100 --no-pager
```

From a client:

```sh
p4 -p ssl:p4.example.com:1666 -u admin info
p4 -p ssl:p4.example.com:1666 -u admin files //depot/...
p4 -p ssl:p4.example.com:1666 -u admin have
p4 -p ssl:p4.example.com:1666 -u admin fstat //depot/<known-file>
p4 -p ssl:p4.example.com:1666 -u admin print //depot/<known-file>
```

Then check:

- `files` and `fstat` show the expected head revisions;
- `print` bytes match a known checksum;
- a test workspace can sync and submit;
- the protection table, users, groups and depots are present;
- replication/edge peers reconnect and catch up.

## 6. Failure and rollback

If verification fails:

1. stop the service;
2. move the failed root aside;
3. restore the `.before-restore` copy with the same ownership/modes;
4. start and verify again;
5. do not run `init` or schema changes against the failed copy.

If the bundle itself fails `verify-backup.sh`, restore from an older verified
bundle; do not try to repair individual blobs by hand.

## 7. Retention

Keep the rollback root and the verified bundle until the restored service has
passed section 5 and for at least 14 days afterwards. The full schedule, the
minimum number of verified copies, the off-host requirement and the pruning
proof are in [`backup-retention.md`](backup-retention.md). Do not prune the only
verified bundle, and do not remove a live checkpoint until the bundle it
produced is verified and stored off-host.

## 8. Notes

- CRL/OCSP is not implemented (#14); TLS revocation is not checked.
- A restore is not a backup test: run the M8 restore drill periodically
  (`scripts/restore-drill.sh`). For an opt-in round gate use
  `scripts/restore-drill-gate.sh --timeout 240`; it bounds the whole run and
  prints an explicit skip when binaries or a sandbox are unavailable.
  `--require` turns a skip into a failure.
- Keep at least one copy of the backup and the rollback root on separate
  storage until the next successful verify.
