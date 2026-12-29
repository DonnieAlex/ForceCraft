# Repository and DVCS command surface

Status: decided 2026-12-06 (issue #303); transfer boundary accepted as scope
2026-12-13 (issue #476, [decision 0008](decisions/0008-dvcs-transfer-boundary.md),
scope change #675). Milestones M1-M4 of #675 delivered 2026-12-29.

The guiding rule is simple: a command is either backed by a real server path or
it fails with a reason. ForceCraft does not create a local mirror that only
looks synchronized, and it does not substitute a file copy for a clone.

## 1. Supported subset

| Surface | CLI | Wire command | Behaviour |
|---|---|---|---|
| Read a repo spec | `fcc repo -o //depot/repo/name` | `user-repo` | Prints the stored form; an unknown name prints the server template. |
| Create or update a repo spec | `fcc repo -i` | `user-repo`, `dm-UpdateRepoSpec` | Reads a form from stdin. Saving requires a super user. |
| Delete a repo spec | `fcc repo -d //depot/repo/name` | `user-repo` | Removes the record and requires a super user. |
| List repos | `fcc repos` | `user-repos` | Names, owners, creation times and descriptions. `-e PREFIX` narrows the list. |
| Create or open a repository | `fcc init [-n] REPO` | `user-graph init` | Creates the repository record and bare repository when absent, or opens an existing one. A new repository needs repository write access; an existing one needs read access. |
| Clone | `fcc clone SOURCE [TARGET]` | `user-graph fetch` | SOURCE is a `//` repository path or a named remote. Fetches a verified package, installs `.fcc/repo.git`, checks out the default branch as real files, saves a client specification and writes an `origin` remote record. TARGET must be absent or empty. |
| Fetch | `fcc fetch [REPO\|REMOTE]` | `user-graph fetch` | Runs inside a clone. Installs verified objects; remote-tracking refs advance only on a fast-forward; a clean local branch advances with the working copy; local commits, modified files and divergent refs are reported and left unchanged. |
| Push from a clone | `fcc push [REPO\|REMOTE]` | `user-graph push` | Sends local branches and tags to the target repository (origin when omitted) with fast-forward-only compare-and-swap ref updates. Forced updates and deletes are refused. |
| Read graph history | `fcc graph log -n REPO` | `user-graph` | Bounded commit log (`-n 1000`) for a ref, default `refs/heads/master`. |
| Read graph object ids | `fcc graph rev-list -n REPO` | `user-graph` | Bounded commit list (`--max-count=10000`). |
| Read a graph object | `fcc graph cat-file -n REPO SHA` | `user-graph` | Prints blob content; `-t` prints the object type. |
| Manage remotes | `fcc remote [-o\|-i\|-d] [NAME]` | local | Validates and stores client-side remote records with Remote, Address, Repo and optional Branch fields. Rejects credentials and address userinfo. No connection is opened. |
| List remotes | `fcc remotes` | local | Lists client-side remote records. No connection is opened. |
| Write a package | `fcc zip ARCHIVE` | local | Writes the internal `forcecraft-repo-package 1` package from the current clone to a new archive path. No connection is opened. |
| Import a package | `fcc unzip ARCHIVE [TARGET]` | local | Verifies and imports a package into an absent/empty target or fast-forwards an existing clone; conflicting refs are listed and nothing changes. No connection is opened. |

A repository name is a `//` depot path with at least two safe path components,
for example `//depot/repo/alpha`. A saved repo is a bare Git repository under
the server root. `fcc init` creates the bare directory and fails if Git cannot
run; the older `fcc repo -i` path can still store a specification when Git is
unavailable, so an operator should confirm the repository directory before
relying on graph reads or transfer.

Graph reads remain read-only and do not materialize files, update a workspace or
move any ref.

## 2. Repository packages

Online transfer and the offline `zip`/`unzip` commands use the same internal
package format. The first line is the versioned marker
`forcecraft-repo-package 1`, followed by a text manifest and a blank line, then
a Git pack:

- repository name, default branch and refs with object ids;
- object count, pack byte count and a SHA-256 digest over the pack;
- no credentials, absolute server paths, server configuration or hooks.

The accepted limits are 16 MiB per pack, 1 MiB of manifest, 100,000 objects and
4,096 refs. A package with another marker, a bad digest, a byte-count mismatch,
a pack object-count mismatch, an unknown manifest field, an invalid ref, a
missing object in the closure or an unsafe tree path is refused before any
ref or working-copy write.

The package is integrity-protected by its checksum, not encrypted. It provides
no confidentiality. The archive layout is an internal ForceCraft format with a
clear marker, not a general ZIP container and not a claim of compatibility with
a reference archive layout; unknown markers are refused rather than guessed.

`unzip` imports into an absent or empty target by creating a real working copy
with local refs, checked-out files and a local client specification. Importing
into an existing clone accepts only fast-forward ref updates and new refs;
anything else lists the conflicting refs and leaves the target unchanged. No
server client specification is written by the offline import because it opens
no connection.

## 3. Authorization and credentials

Transfer reuses the existing authenticated session, server address, TLS policy,
user and ticket path. No transfer-specific secret or second listener exists.

- Fetch, clone and package building require repository read permission on the
  repository path through the existing protections table.
- Push requires repository write permission on the target repository path.
- New repository init requires repository write permission; opening an existing
  repository requires read permission. Repository specification administration
  (`repo -i`, `repo -d`) remains super-user-only.
- Remote records reject credential-like fields and address userinfo. Credentials
  never appear in packages, remote records, progress output or summaries.
- The offline `zip` and `unzip` commands never open a connection.

## 4. Failure and conflict behaviour

- A clone target must be absent or empty; a failed clone removes what it
  created.
- A fetch validates the package before installing objects and advances refs
  atomically. A divergent ref is reported with old and new ids and left
  unchanged; the command exits non-zero when a divergent ref was reported.
- A push validates the complete package in a temporary repository before
  touching target refs. Branch updates must be fast-forwards; existing tags
  cannot be rewritten. All accepted refs move in one compare-and-swap
  `update-ref` transaction. A rejected ref reports old and new ids; a
  concurrent push either serializes and then rejects a non-fast-forward update
  or fails with a busy reason, and no partial ref move occurs.
- Forced updates, branch/tag deletes and unknown options refuse explicitly.
  There is no implicit merge, rebase or overwrite.
- A dropped connection, short upload or abort before the package is complete
  leaves every ref unchanged. The first cut does not resume; retry the
  operation.
- Unknown remote names report the name and available remotes without a network
  error. Deleting a remote never contacts a server.
- A remote `Branch:` that is absent from the package refuses the clone.

## 5. Client layout and client specifications

A clone or empty-target unzip writes a `.fcc` directory in the target:

- `repo.git`: local bare Git object store and refs (`refs/heads`, `refs/tags`,
  `refs/remotes/origin`);
- `config`: format, repository, default branch, address, user and client;
- `client.spec`: local copy of the workspace specification;
- `remotes`: client-side remote records, including `origin` for a clone.

Clone also saves the matching workspace specification on the server through the
normal client-specification path. The workspace root is the target directory and
the view maps the repository path to the client name.

## 6. Remaining unsupported forms

The following remain explicit non-goals or unsupported forms for this cut:

- GUI init, clone, fetch or push dialogs, progress windows and cancellation
  surfaces;
- forced push, branch/tag delete, implicit merge/rebase and destructive-push
  confirmation;
- local branch checkout/merge commands beyond the fast-forward working-copy
  update during fetch/import;
- a graph ref-listing command (the GUI References view still states the limit);
- a standard ZIP container or a reference archive compatibility fixture;
- credentials in remote records or URL userinfo;
- `pull` for repositories (outside a clone, `pull` and `push` keep their
  existing server replica replication meaning).

The P2-5 parity row remains partial until GUI transfer surfaces and the wider
compatibility fixture are delivered.
