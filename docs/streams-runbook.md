# Fresh-server stream operator runbook

This runbook takes an empty ForceCraft server through stream depot creation,
mainline and child stream setup, workspace association, permissions, backup,
restore and upgrade checks. It is the operator procedure for the stream plan in
[`plans/streams-from-start.md`](plans/streams-from-start.md); remaining gaps
are marked `[PENDING]`.

Status: S1–S8 `[FIXED]` for the CLI, server and GUI behavior present in this
tree. The fresh-server acceptance run is recorded in EV-010 641–650.

Examples use `fcc`, the client in this repository. Every `FCC*` environment
name has a `P4*` spelling; the server treats both clients the same on the wire.
If your site uses the official `p4` client for administration, keep the fields
and subcommands below and use that client's global options instead of `fcc`'s.
TLS trust, tickets and the service layout are covered in
[`../Server/INSTALLATION_INSTRUCTIONS.md`](../Server/INSTALLATION_INSTRUCTIONS.md);
this document starts after the server answers `info`.

## 1. Prerequisites

Before creating a stream depot on a fresh server:

- The service is running and `fcc info` returns the expected server address.
- The administrator has a working ticket and `super` access.
- The protections table is installed and ends with the super-user rule. For a
  new server, use the baseline in
  [`../Server/INSTALLATION_INSTRUCTIONS.md`](../Server/INSTALLATION_INSTRUCTIONS.md)
  section 9.
- The state root is writable by the service account and has room for the
  metadata database and the blob store.
- A backup path exists and has been tested with `scripts/verify-backup.sh`.
- DNS, TLS and the L4 proxy are already working if clients connect through a
  proxy. Stream creation does not change those settings.

Set the connection once for the examples:

```sh
export FCCPORT=ssl:p4.example.com:1666
export FCCUSER=admin
export FCCCLIENT=admin-stream-admin
fcc info
fcc protects
```

`fcc protects` must show the final `super user admin * //...` rule. If it does
not, stop and fix the protection table before creating depot or stream records.

The working directory for the examples is a scratch directory, not a live
workspace:

```sh
mkdir -p /tmp/fc-stream-admin
cd /tmp/fc-stream-admin
```

## 2. Naming and depth rules

The server validates the depot and stream records before writing either one.
These rules come from the current implementation, not from a convention:

| Item | Rule |
|---|---|
| Depot name | One path component, up to 32 characters. No slash, backslash, whitespace, control characters, or `@ # * % "`. Not `.` or `..`. |
| Stream path | `//<depot>/<name>` with 1 to 10 components below the depot. No empty component, `.`, `..`, `...`, whitespace, control characters, `@ # * % "`, or backslash. |
| Stream depth | `StreamDepth` is the number of levels below the depot. Depth 1 gives `//<depot>/main`; depth 2 gives `//<depot>/1/main`. Numeric values and `//<depot>/N` are accepted. |
| Mainline | Exactly one mainline stream per depot. It must have no parent. |
| Child | Must name a parent in the same depot and at the same depth. A `task` stream cannot have child streams. |
| Paths | At least one `share`, `isolate`, `import`, `import+`, or `exclude` line. No revision specifier (`@` or `#`) and no duplicate path. |

Stream types accepted by the server are `mainline`, `development`, `release`,
`virtual`, `task`, `sparsedev` and `sparserel`. A child does not have to use
`development`; choose the type that describes its integration role.

Pick a depth you can live with. Changing `StreamDepth` after the depot contains
streams is refused, so decide before the first save:

| Depth | Default mainline | Typical child |
|---:|---|---|
| 1 | `//proj/main` | `//proj/dev` |
| 1 | `//proj/main` | `//proj/release-1` |
| 2 | `//proj/1/main` | `//proj/1/dev` |

Most sites use depth 1. Use depth 2 only when the extra directory level is part
of the depot layout you want clients to see.

## 3. Create a stream depot and its mainline

Creating a new depot of type `stream` also creates its first mainline. Do not
create the mainline a second time as a separate save; the second mainline is
rejected.

Ask the server for a template with the depth already filled in:

```sh
fcc depot -o -t stream proj > proj.depot
cat proj.depot
```

The generated template contains:

```text
Depot:	proj

Description:
	Created by admin.

Type:	stream

StreamDepth:	//proj/1

Map:	proj/...
```

Edit the description or `StreamDepth` now if needed, then save the form:

```sh
fcc depot -i < proj.depot
fcc streams
```

A successful save prints `Depot proj saved.` The stream list should contain the
new mainline:

```text
Stream //proj/main mainline none 'main'
```

For depth 2, change `StreamDepth` to `//proj/2` (or `2`) before saving. The
server then creates `//proj/1/main` instead of `//proj/main`.

Inspect the created mainline, and edit it only through its own form:

```sh
fcc stream -o //proj/main > proj-main.stream
cat proj-main.stream
fcc stream -i < proj-main.stream
```

A mainline created with `Paths: share ...` maps the whole stream into a
workspace. Add narrower `share`, `import`, `import+` or `exclude` lines when the
stream should not expose the whole tree.

If the save fails, the server writes `Depot not saved: <reason>` or
`Stream not saved: <reason>` and leaves no depot, stream or change record. Fix
the form and retry; do not work around a validation failure by editing the
metadata root.

## 4. Create a child stream

Create a child from an existing parent with the template flags. The last
argument is the full child path; `-P` names the parent and `-t` names the type:

```sh
fcc stream -o -t development -P //proj/main //proj/dev > proj-dev.stream
cat proj-dev.stream
fcc stream -i < proj-dev.stream
fcc streams //proj/...
```

The template resolves the parent and depth for you:

```text
Stream:	//proj/dev

Owner:	admin

Name:	dev

Parent:	//proj/main

Type:	development

Description:
	Created by admin.

Options:	allsubmit unlocked toparent fromparent mergedown

ParentView:	inherit

Paths:
	share ...
```

A successful save prints `Stream //proj/dev saved.` and the list shows both
streams:

```text
Stream //proj/dev development //proj/main 'dev'
Stream //proj/main mainline none 'main'
```

Use the same shape for a release stream:

```sh
fcc stream -o -t release -P //proj/main //proj/release-1 > proj-release.stream
fcc stream -i < proj-release.stream
```

A bare parent name such as `-P main` is read relative to the child's depot. A
full path such as `-P //proj/main` is safer in scripts and runbooks. The parent
must already exist and must be in the same depot at the same depth. A child
cannot be its own parent, and a `task` stream cannot be a parent.

Changing `Paths` later is an ordinary stream spec edit. Keep the field names
and path syntax intact; only the path list changes.

## 5. Associate a workspace with a stream

A stream workspace is an ordinary workspace spec with a `Stream:` field. The
client reads the stream specification, replaces the `View:` block with the
generated mapping and sends the completed workspace form. A missing or
malformed stream name aborts the save before the server stores anything.

Create the workspace root and ask for the default form from inside it:

```sh
mkdir -p /srv/work/proj-dev
cd /srv/work/proj-dev

fcc -c proj-dev client -o > /tmp/fc-stream-admin/proj-dev.client
```

Add the association to the form:

```text
Stream:	//proj/dev
```

Leave the existing `View:` block in place if you prefer. The client replaces it
with the stream mapping when the form is saved. If the form has no `View:`, the
client inserts one after `Stream:`. Save with the same `-c` value:

```sh
fcc -c proj-dev client -i < /tmp/fc-stream-admin/proj-dev.client
fcc -c proj-dev client -o
```

The saved workspace must show both fields:

```text
Stream:	//proj/dev

View:
	//proj/dev/... //proj-dev/...
```

The `-c` value is the workspace that the server stores. The `Client:` field in
the form is not used as the storage key, so keep the command-line workspace name
and the form name consistent.

To move an existing stream workspace to another stream, use `switch` and then
save the workspace once to regenerate the view:

```sh
fcc -c proj-dev switch //proj/dev
fcc -c proj-dev client -o > /tmp/fc-stream-admin/proj-dev.client
fcc -c proj-dev client -i < /tmp/fc-stream-admin/proj-dev.client
```

`switch` stores the new association. It does not rewrite the `View:` block by
itself; the next workspace save does. The same limitation is recorded in the S3
evidence: [`gui-parity/evidence/EV-010/598-stream-workspace-view.txt`](gui-parity/evidence/EV-010/598-stream-workspace-view.txt).

Check the mapping before syncing:

```sh
fcc -c proj-dev where //proj/dev/...
```

A non-stream workspace keeps its hand-written `View:` and has no `Stream:`
field. Do not add `Stream:` to a workspace that should keep a manual mapping.

## 6. Permissions

The server checks different levels for different stream operations. The current
rules are:

| Operation | Required access |
|---|---|
| Save a new or edited depot (`depot -i`) | `super` |
| Delete a depot (`depot -d`) | `super` |
| Save a stream spec (`stream -i`) | At least `open` on some depot path |
| Delete a stream (`stream -d`) | `super` |
| Save a workspace (`client -i`) | Workspace owner or `super` |
| Change a workspace owner | `super` |
| `switch` a workspace to a stream | Owner of the stream workspace, and the stream must exist |
| Submit revisions | `write` on the target path |
| Populate a stream | `read` on the source and `write` on the target |

For initial setup, run depot and stream creation as the super user. The
`stream -i` check is weaker than the depot check, so do not grant `open` on
`//proj/...` to a broad group until you intend that group to edit stream specs.

A baseline protection table for a stream depot:

```text
Protections:
	read user * * //...
	open user developers * //proj/...
	write user developers * //proj/...
	super user admin * //...
```

Apply it as the super user and verify it:

```sh
fcc protect -i <<'EOF'
Protections:
	read user * * //...
	open user developers * //proj/...
	write user developers * //proj/...
	super user admin * //...
EOF

fcc protects
```

The final `super` line is required for depot and stream deletion, checkpointing,
protection changes and the other administrative commands. Keep broad read and
write rules above it.

If a user can create files but cannot save a stream, check the `open` level on
the depot path. If a user can read a stream workspace but cannot submit, check
`write` on the stream path, not just `read`.

## 7. First content, populate and import

The supported first-content path is a normal workspace add and submit:

```sh
cd /srv/work/proj-dev
printf 'stream seed\n' > seed.txt
fcc -c proj-dev add seed.txt
fcc -c proj-dev submit -d "seed the stream"
fcc -c proj-dev files //proj/dev/...
fcc -c proj-dev print //proj/dev/seed.txt
```

This creates the first revision in the child stream and leaves the workspace
associated with `//proj/dev`.

### Populate from existing stream content

Populate branches files from a source path into an empty target in one
change, without a workspace checkout. The source must already contain the
files; a child stream is normally filled from its parent.

```sh
# Preview only: count the files that would be branched.
fcc populate -n //proj/main/... //proj/dev/...

# Positional source and target; this form is unambiguous.
fcc populate //proj/main/... //proj/dev/...

# Stream form. -S names the stream (the source) and the target is its parent;
# -r reverses the direction so the parent fills the new child.
fcc populate -r -S //proj/dev -P //proj/main

# Branch-spec form.
fcc populate -b <branch-name>
```

`-r` reverses the stream direction, `-f` keeps deleted source revisions, `-m
<count>` limits a sparse copy and `-d <text>` sets the change description. The
command reports the branched file count and the resulting change, or a specific
error when the source is empty, the target already has files, or the caller
lacks the required access.

The server builds the whole plan before it commits metadata. It publishes each
target archive body first; if any body cannot be written, every body published
for that plan is removed and no file or change record is stored. A concurrent
writer is re-checked under the write lock with the same all-or-nothing result.
A failed populate therefore leaves the target stream unchanged rather than
looking partly complete.

Verify the result before returning the stream to users:

```sh
fcc files //proj/dev/...
fcc changes //proj/dev/...
fcc print //proj/dev/<path>
```

### Import a local tree

A local directory is imported through the normal workspace flow, not through
`populate`:

```sh
# Save or reuse a workspace associated with the target stream.
cd /srv/work/proj-dev
cp -a /srv/import/tree/. .
fcc -c proj-dev add .
fcc -c proj-dev submit -d "import the existing tree"
```

The workspace view maps the files to the stream path, and submit stores the
first revisions in that stream. The same archive-before-metadata rule applies:
a submit that cannot publish a body fails before reporting success.

### Stream view imports

An `import` line in a stream's `Paths:` is a view mapping, not a bulk content
copy. It brings another depot path into every workspace mapped to the stream:

```text
Paths:
	share ...
	import //shared/libs/... libs
```

The client renders that as `//shared/libs/... //<workspace>/libs/...`. The
validator also accepts `import+`; this runbook only verifies the read-only
`import` mapping, so test `import+` on a scratch workspace before relying on
write-through behavior. A bare `import ...` imports the stream's parent. This is
a stream spec edit, so validate it on a scratch workspace before changing a
production stream.

## 8. Backup and restore

Stream records, stream paths and the workspace associations are server
metadata. Back up `metadata.db` and `blobs/` together; do not treat a stream
spec as a separate file to copy.

Take a checkpoint as the super user:

```sh
fcc -p ssl:p4.example.com:1666 -u admin admin checkpoint
ls -l /var/lib/forcecraft/checkpoint.*
```

Build and verify a portable bundle, using the checkpoint number the server just
reported:

```sh
scripts/backup-server.sh --root /var/lib/forcecraft \
  --dest /root/fc-bundle-$(date +%F) \
  --checkpoint checkpoint.N

scripts/verify-backup.sh /root/fc-bundle-$(date +%F)
```

Do not continue after a failed verification. The retention rules and pruning
proof are in [`backup-retention.md`](backup-retention.md).

Restore with the procedure in [`restore-runbook.md`](restore-runbook.md). After
the service starts, verify the stream layer before returning it to users:

```sh
fcc -p ssl:p4.example.com:1666 -u admin streams
fcc -p ssl:p4.example.com:1666 -u admin stream -o //proj/dev
fcc -p ssl:p4.example.com:1666 -u admin -c proj-dev client -o
fcc -p ssl:p4.example.com:1666 -u admin -c proj-dev where //proj/dev/...
fcc -p ssl:p4.example.com:1666 -u admin files //proj/dev/...
```

Expected result: the stream list, parent links, `Paths:`, workspace `Stream:`
field and generated `View:` are all present. If a workspace points at a stream
that is absent from the restored metadata, the client save fails with
`Stream '//proj/dev' doesn't exist.` Recovery is to restore the bundle that
contains the stream, not to create a different stream with the same name.

`state.json` and `state.json.prev` are migration inputs after the first start.
A restored JSON-only copy can be migrated by the server, but the current
authoritative backup is `metadata.db` plus `blobs/`.

## 9. Upgrade

A stream depot and its streams live in the same metadata database as every
other server object. A binary upgrade can migrate the schema on first start; a
downgrade is not supported. Follow
[`upgrade-rollback.md`](upgrade-rollback.md) for the full procedure.

Before the window:

```sh
/usr/local/bin/forcecraft --version
sha256sum /usr/local/bin/forcecraft

fcc -p ssl:p4.example.com:1666 -u admin admin checkpoint
scripts/backup-server.sh --root /var/lib/forcecraft \
  --dest /root/fc-bundle-$(date +%F) \
  --checkpoint checkpoint.N
scripts/verify-backup.sh /root/fc-bundle-$(date +%F)
```

After the new binary starts, check the journal for a schema upgrade or metadata
load failure, then verify the stream layer:

```sh
fcc -p ssl:p4.example.com:1666 -u admin info
fcc -p ssl:p4.example.com:1666 -u admin streams
fcc -p ssl:p4.example.com:1666 -u admin stream -o //proj/dev
fcc -p ssl:p4.example.com:1666 -u admin admin verifymeta
```

Then sync and submit one test change from a stream workspace:

```sh
cd /srv/work/proj-dev
fcc -c proj-dev sync
printf 'post-upgrade\n' > post-upgrade.txt
fcc -c proj-dev add post-upgrade.txt
fcc -c proj-dev submit -d "post-upgrade stream check"
fcc -c proj-dev print //proj/dev/post-upgrade.txt
```

If the new binary fails, roll back the binary and the data as a pair. Do not
run an older binary against a database that the newer binary already upgraded.
Keep the pre-upgrade bundle and rollback root until the next successful upgrade
and for the retention period in [`backup-retention.md`](backup-retention.md).

## 10. Fresh-server acceptance sequence

Use a disposable server and a disposable root. This sequence uses plain
loopback TCP, so it does not need TLS or a proxy.

Terminal 1:

```sh
rm -rf /tmp/fc-s7-accept
mkdir -p /tmp/fc-s7-accept/root /tmp/fc-s7-accept/ws

FORCECRAFT_ROOT=/tmp/fc-s7-accept/root \
FORCECRAFT_PORT=1667 \
FORCECRAFT_BIND=127.0.0.1 \
FORCECRAFT_SUPERUSER=admin \
./target/release/forcecraft
```

Terminal 2:

```sh
export FCCPORT=127.0.0.1:1667
export FCCUSER=admin
export FCCCLIENT=proj-dev
cd /tmp/fc-s7-accept/ws

fcc info
```

Create the depot and let the server make the mainline:

```sh
fcc depot -o -t stream proj > /tmp/fc-s7-accept/proj.depot
fcc depot -i < /tmp/fc-s7-accept/proj.depot
fcc streams
```

Expected: `Stream //proj/main mainline none 'main'`.

Create the child:

```sh
fcc stream -o -t development -P //proj/main //proj/dev \
  > /tmp/fc-s7-accept/dev.stream
fcc stream -i < /tmp/fc-s7-accept/dev.stream
fcc streams //proj/...
```

Expected: `//proj/dev` with parent `//proj/main` and type `development`, plus the
mainline.

Create the workspace and associate it with the child:

```sh
fcc -c proj-dev client -o > /tmp/fc-s7-accept/proj-dev.client
printf '\nStream:\t//proj/dev\n' >> /tmp/fc-s7-accept/proj-dev.client
fcc -c proj-dev client -i < /tmp/fc-s7-accept/proj-dev.client
fcc -c proj-dev client -o
```

Expected: `Stream: //proj/dev` and `View: //proj/dev/... //proj-dev/...`.

Submit and read back one file:

```sh
printf 'fresh stream\n' > seed.txt
fcc -c proj-dev sync
fcc -c proj-dev add seed.txt
fcc -c proj-dev submit -d "fresh-server stream acceptance"
fcc -c proj-dev files //proj/dev/...
fcc -c proj-dev print //proj/dev/seed.txt
```

Expected: `seed.txt` is at revision 1 in `//proj/dev`, `print` returns
`fresh stream`, and the workspace still reports `Stream: //proj/dev`.

Populate a second child from the mainline, then verify it from a workspace
mapped to that child:

```sh
mkdir -p /tmp/fc-s7-accept/ws-main
cd /tmp/fc-s7-accept/ws-main
fcc -c proj-main client -o > /tmp/fc-s7-accept/proj-main.client
printf '\nStream:\t//proj/main\n' >> /tmp/fc-s7-accept/proj-main.client
fcc -c proj-main client -i < /tmp/fc-s7-accept/proj-main.client
printf 'mainline seed\n' > alpha.txt
fcc -c proj-main add alpha.txt
fcc -c proj-main submit -d "seed mainline"

cd /tmp/fc-s7-accept/ws
fcc stream -o -t release -P //proj/main //proj/rel \
  > /tmp/fc-s7-accept/rel.stream
fcc stream -i < /tmp/fc-s7-accept/rel.stream
fcc populate -n -r -S //proj/rel -P //proj/main
fcc populate -r -S //proj/rel -P //proj/main
```

Expected: the preview reports the source file count, the populate names a new
change, and `print //proj/rel/alpha.txt` shows the mainline revision plus the
branch revision.

Unload and reload the new child, then delete the leaves before the parent:

```sh
fcc unload -s //proj/rel
fcc unloaded -s
fcc reload -s //proj/rel
fcc streams //proj/...

fcc stream -d //proj/main
fcc stream -d //proj/rel
fcc stream -d //proj/dev
fcc stream -d //proj/main
```

Expected: unload removes `//proj/rel` from `streams`, `unloaded -s` names its
parent and type, and reload restores it. The first `stream -d //proj/main`
is refused because children still name it; after the two leaf deletes, the
mainline delete succeeds.

The acceptance passes when:

- the depot save created exactly one mainline;
- the child save kept the parent and depth;
- the workspace save replaced the hand-written view with the stream view;
- `sync`, `add`, `submit`, `files` and `print` all succeed on the child;
- a second `client -o` still shows the same `Stream:` and `View:`;
- populate previews and branches the expected file count;
- unload/reload preserves the stream record;
- a parent delete is refused while a child names it, and leaf deletes succeed.

Stop the server with Ctrl-C and remove `/tmp/fc-s7-accept`. Never use this
teardown command on a production state root.

## 11. Common failures and recovery

| Symptom | Likely cause | Recovery |
|---|---|---|
| `Depot not saved: Invalid depot name '...'` | Slash, space, wildcard, reserved punctuation, or a name over 32 characters. | Use one plain component, for example `proj`. |
| `Depot not saved: StreamDepth must be between 1 and 10.` | Depth was zero or above ten. | Set a depth from 1 to 10. Depth 1 gives `//proj/main`. |
| `Depot not saved: StreamDepth must be a number or a depot-relative path.` | The value is neither numeric nor `//depot/...`. | Use `//proj/1` or a numeric depth. |
| `Depot not saved: StreamDepth must start with //proj/.` | The path form names a different depot. | Use `//proj/1` or a numeric depth. |
| `Depot not saved: Depot Map must contain '...'.` | `Map:` is missing the recursive marker. | Use `proj/...`. |
| `Depot not saved: StreamDepth cannot change while the depot contains streams.` | Attempted depth change after child streams exist. | Keep the depth. Create a new depot if the layout must change. |
| `Stream not saved: Depot 'proj' doesn't exist.` | Stream created before the depot. | Create the stream depot first. |
| `Stream not saved: Depot type for 'proj' must be 'stream'.` | The depot is local, remote or another kind. | Create a separate depot of type `stream`; do not change a live local depot. |
| `Stream not saved: Stream '//proj/dev' must be 2 level(s) below //proj/.` | Child path does not match the depot depth. | Use `//proj/1/dev` for depth 2, or change the depot depth before adding streams. |
| `Stream not saved: A mainline stream cannot have a parent.` | `Parent:` is set on a mainline. | Use `Parent: none` and create a child stream for the branch. |
| `Stream not saved: A development stream must name a parent stream.` | `Parent:` is empty or `none` on a child. | Set `Parent: //proj/main`. |
| `Stream not saved: Parent stream '...' must be in the same depot at the same depth.` | Parent is in another depot or at another level. | Use a parent with the same depot and depth. |
| `Stream not saved: Parent stream '...' doesn't exist.` | Parent was deleted or never saved. | Create the parent first, or correct the path. |
| `Stream not saved: Task stream '...' cannot have child streams.` | A child names a task stream as its parent. | Use a development or release parent. |
| `Stream not saved: Depot 'proj' already has a mainline stream '...'.` | A second mainline was submitted. | Edit the existing mainline; create children with another type. |
| `Stream not saved: Invalid stream path type '...'` | `Paths:` uses a type outside `share`, `isolate`, `import`, `import+`, `exclude`. | Correct the type token. |
| `Stream not saved: Stream path '...' must not contain a revision specifier.` | `Paths:` contains `@` or `#`. | Use the depot path without a revision. |
| `Stream not saved: Duplicate stream path '...'.` | The same path appears twice in `Paths:`. | Keep one line per path. |
| `Stream not saved: Stream spec must contain at least one Paths entry.` | `Paths:` is empty or only comments. | Add `share ...` or another valid path. |
| `Stream '//proj/dev' doesn't exist.` | Workspace `Stream:` names a missing stream, or a `switch` target was not created. | Create the stream, or correct the field. Do not create a second stream just to satisfy the workspace. |
| `Stream 'not-a-stream' is not a depot path such as //depot/main.` | `Stream:` is not a `//` path with at least one component below the depot. | Use `//proj/dev`. |
| `Switch requires a stream client or a client of type graph.` | The workspace has no `Stream:` field. | Add `Stream:` and save the workspace, then retry `switch`. |
| `Path '...' is not under client's root '...'.` | `switch` was run from outside the workspace root. | Run it from the root or a child directory. |
| `You don't have permission for this operation.` | Missing `super`, `open`, `write` or workspace ownership. | Check `fcc protects` and the user's level on the depot path. |
| `Depot 'proj' is the location of existing streams; cannot delete until they are removed.` | `depot -d` was attempted while streams remain. | Delete child streams, then the mainline, then the depot, or keep the depot. |
| `Stream '//proj/main' is the parent of '//proj/dev'; delete the child stream first.` | `stream -d` was attempted on a stream that another stream names as `Parent:`. | Delete the leaf streams first, then the parent. The refusal leaves the stream list and change counter unchanged. |
| `Can't populate target path when files already exist.` | Populate target already has files. | Choose an empty target or use `-n` to preview first. Do not delete production revisions to force it. |
| `No files to populate.` | The source path has no files to branch, after deleted sources are skipped unless `-f` is set. | Check the source path and use `-n` to preview. |
| `Populate failed; no files were branched.` | An archive body could not be published; the plan rolled back. | Check the server root and file permissions, then retry with `-n` first. No partial change was stored. |
| `Missing/wrong number of arguments.` | Populate lacks a source/target, or a mainline stream has no parent and `-P` was not supplied. | Supply both paths or `-P` explicitly and test with `-n` first. |

## 12. Known gaps

- S1–S8 are implemented and the fresh-server acceptance run passed; the
  evidence is EV-010 641–650. The sequence in section 10 remains the
  operator-run check.
- Populate is covered for the CLI and server paths above. The GUI populate
  route remains the validated stream surface from S5, not a separate bulk-copy
  control.
- Stream copy and merge UI actions must not be advertised until the server and
  GUI support them.
- A reference-client parity run for this fresh-server flow is still a separate
  optional check; it is not part of the S8 gate.

## 13. References

- [`plans/streams-from-start.md`](plans/streams-from-start.md) — stream
  workstreams, dependencies and acceptance.
- [`../Server/INSTALLATION_INSTRUCTIONS.md`](../Server/INSTALLATION_INSTRUCTIONS.md)
  — service install, TLS, first super user, users, groups and protections.
- [`restore-runbook.md`](restore-runbook.md) — checkpoint bundle restore and
  verification.
- [`upgrade-rollback.md`](upgrade-rollback.md) — planned upgrade and paired
  binary/data rollback.
- [`backup-retention.md`](backup-retention.md) — retention, verification and
  pruning rules.
- [`server-security.md`](server-security.md) — trust boundaries and workspace
  I/O.
