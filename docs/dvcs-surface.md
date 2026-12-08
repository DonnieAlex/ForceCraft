# Repository and DVCS command surface

Status: decided 2026-12-06 (issue #303); transfer boundary confirmed
2026-12-08 (issue #476, [decision 0008](decisions/0008-dvcs-transfer-boundary.md)).
This document records what the client and server can do with graph repositories
today. It is a boundary statement, not a promise of a Git-compatible workflow.

The guiding rule is simple: a command is either backed by a real server path or
it fails with a reason. ForceCraft does not create a local mirror that only
looks synchronized, and it does not substitute a file copy for a clone.

Transfer, remote records and offline packages are explicit non-goals for the
0.2.x line. The wider command surface is tracked by
[#515](https://github.com/DonnieAlex/ForceCraft/issues/515), which must add
precise refusals until a real transport is approved.

## 1. Supported subset

| Surface | CLI | Wire command | Behaviour |
|---|---|---|---|
| Read a repo spec | `fcc repo -o //depot/repo/name` | `user-repo` | Prints the stored form; an unknown name prints the server template. |
| Create or update a repo spec | `fcc repo -i` | `user-repo`, `dm-UpdateRepoSpec` | Reads a form from stdin. Saving requires a super user. |
| Delete a repo spec | `fcc repo -d //depot/repo/name` | `user-repo` | Removes the record and requires a super user. |
| List repos | `fcc repos` | `user-repos` | Names, owners, creation times and descriptions. `-e PREFIX` narrows the list. |
| Read graph history | `fcc graph log -n REPO` | `user-graph` | Bounded commit log (`-n 1000`) for a ref, default `refs/heads/master`. |
| Read graph object ids | `fcc graph rev-list -n REPO` | `user-graph` | Bounded commit list (`--max-count=10000`). |
| Read a graph object | `fcc graph cat-file -n REPO SHA` | `user-graph` | Prints blob content; `-t` prints the object type. |

A repository name is a `//` depot path with at least two safe path components,
for example `//depot/repo/alpha`. A saved repo is a bare Git repository under
the server root. The server attempts `git init --bare` while saving the spec;
if the `git` binary cannot run, the spec can still be stored, so an operator
should confirm the repository directory before relying on graph reads.

Graph reads are read-only. They do not materialize files, update a workspace or
move any ref.

## 2. Unsupported operations

| Command | Status | Reason | What the client does |
|---|---|---|---|
| `init` | Unsupported | The server can create a bare repository, but it has no command that builds a local worktree and matching client spec. | Fails before connecting and points at `repo`, `repos` and `graph`. |
| `clone` | Unsupported | No server command copies a repository and its history into a workspace. `graph cat-file` reads individual objects, which is not a clone. | Fails before connecting, naming any source that was supplied. |
| `fetch` | Unsupported | The server has no Git fetch service. `user-fetch` always answers that the service is not configured, and there is no remote, ref negotiation or object transfer. | Fails before connecting, naming the supplied remote or stating that there is no default remote. |
| `push` (graph) | Unsupported | The `push` name maps to ForceCraft replica replication. It transfers server state to an edge configured with `FORCECRAFT_EDGE`; it does not send Git commits and requires a super user. | `fcc push` runs the replication command. Without an edge it reports that the service is not configured. |
| `pull` (graph) | Unsupported | The `pull` name maps to replica recovery from a master configured with `FORCECRAFT_MASTER`; it does not receive Git commits and requires a super user. | `fcc pull` runs the replication command. Without a master it reports that pull is only allowed on a replica. |
| `remote`, `remotes` | Unsupported | There is no remote record, endpoint resolver or transport. A named remote would describe a destination that cannot be contacted. | Not mapped to a command; rejected as unknown today. #515 must replace that with a precise refusal. |
| `zip`, `unzip` | Unsupported | There is no package layout, manifest, checksum or import validation. A raw archive of the bare directory would not be a verified repository package. | Not mapped to a command; rejected as unknown today. #515 must replace that with a precise refusal. |
| Ref listing | Unsupported | `user-graph` exposes `log`, `rev-list` and `cat-file` only. There is no command that lists branches, tags or other refs. | The GUI Git References view states the limit and sends no query. |

The server-side service error for `fetch` is deliberately not reached from the
CLI: a message about a missing configuration would suggest that an operator
could enable a feature that does not exist.

The GUI has no init, clone, fetch or push dialog. The Repos tab manages
repository specifications through the same `user-repo` path and its details
pane states that only repo specs are supported. No progress window or
cancellation surface exists because no transfer can start.

## 3. Failure behaviour

### Missing remote

`fcc fetch` with no operand reports that no remote was supplied and no default
remote exists. `fcc fetch <remote>` reports that the named remote was not
contacted because the service is absent. Both exit with status 1 and write only
to stderr. The same rule applies to `clone`: a missing source does not trigger a
prompt, because there is no operation to configure.

### Invalid repository specification

The client rejects these before opening a connection:

- a name that is not a `//` path, or that has fewer than two components;
- a component that is empty, `.` or `..`, or that contains `\`, `:` or NUL;
- `fcc repo -d` without a name;
- `fcc repo -i` input without a `Repo:` field.

The server remains the authority for the stored form. It still rejects a
non-super save or delete, a duplicate name it cannot represent, and graph
requests for a repository that does not exist. Those responses keep the normal
wire error path and exit status 1.

### Unsupported operation

`init`, `clone` and `fetch` are refused locally with `fcc: ...` on stderr and
exit status 1. No TCP or TLS connection is attempted, so the message cannot be
confused with an unreachable server or a wrong port.

`remote`, `remotes`, `zip` and `unzip` have no command mapping yet, so they are
rejected as unknown commands. #515 owns the change that gives each one a
precise refusal and a help note; this decision does not add a partial package
or remote path in their place.

## 4. Operator path

Without a DVCS transport, an operator can still:

1. create or edit a repository specification with `fcc repo -i`;
2. confirm it with `fcc repos` and `fcc repo -o //depot/repo/name`;
3. inspect history and objects with `fcc graph log`, `fcc graph rev-list` and
   `fcc graph cat-file`.

Building a local checkout or moving commits between servers needs filesystem
access to the server's bare repository or a real transport. Neither is exposed
by this surface, and neither is simulated by the CLI or GUI. The replica
`push`/`pull` path moves whole-server state between ForceCraft servers; it does
not produce a checkout and must not be used as one.

## 5. Non-goals for the 0.2.x line

[Decision 0008](decisions/0008-dvcs-transfer-boundary.md) keeps these out of
scope. They are not implied by the supported subset above, and the GUI must not
offer them:

- `init`, `clone` and `fetch`, which remain explicit refusals until a real
  transport exists;
- `remote` and `remotes`, including remote URL authentication and credentials;
- `zip` and `unzip`, including the package layout, manifest and checksum;
- fetch/push progress, cancellation and ref summaries;
- destructive-push confirmation;
- local repository discovery and branch checkout;
- a graph ref listing command.

The broader command surface is tracked by
[#515](https://github.com/DonnieAlex/ForceCraft/issues/515). Until that issue
lands tested refusals, the four unmapped names are unknown commands rather than
promises. The P2-5 parity row remains blocked and is not marked done by this
boundary.
