# Resumable transfers

ForceCraft resumes **uploads** (submit and shelve), **fcc/GUI downloads**
(`sync`-driven file opens), and **file-backed `fcc print -o` output**. Upload
resume is negotiated on `client-SendFile`; download and print resume are
ForceCraft-only extensions negotiated in the `protocol` handshake. A client that
does not advertise the extension still gets the original server push and
restarts from zero when interrupted.

## How a download resumes

1. `fcc` (and therefore the GUI, which uses the shared client crate) puts
   `downloadResume=1` in its `protocol` greeting. The server echoes
   `downloadResume=1` in the protocol reply only when the client asked.
2. For a negotiated session the server marks each `sync` `client-OpenFile`
   with `resumeSupported=1` and the revision's exact `fileSize` and `digest`.
   It then waits for the client's `client-ResumeFile` request instead of
   streaming immediately.
3. The client keeps a stable part file named from the target path, advertised
   size and digest. Its length is the offset it offers, and the prefix is
   re-hashed so close-time verification still covers the whole file.
4. The server accepts the offset only when the requested size and digest match
   the revision exactly and the offset is within the body. Anything else is a
   safe full restart at zero.
5. The server replies `dm-OpenFile` with the accepted `offset` and a `status`
   of `resume` or `restart`, then streams only the remaining bytes straight
   from the blob store. The client truncates its part to the accepted offset
   before writing.
6. `client-CloseFile` still carries the whole-file size and digest. The client
   publishes the target only after the size and MD5 match; a mismatch deletes
   the part so the next attempt starts clean.

Parts older than 24 hours, parts longer than the advertised size, and parts
whose key no longer matches the advertised size/digest are discarded rather
than resumed. A successful download renames the part into place, so no stale
part remains.

## How a file-backed print resumes

1. `fcc print -o <file>` resolves the destination locally, strips `-o` from the
   operands sent to the server, and records the file. The server never reads or
   writes that path.
2. With the resume capability negotiated, the client adds `printResume=1` and
   `printPath=<file>` to `user-print` only when exactly one revision is in the
   request. A terminal print and a multi-file print do not send either field.
3. For that single revision the server reuses the download open sequence: it
   sends `client-OpenFile` with the exact `fileSize` and `digest`, the same
   `resumeSupported=1` marker, and a `print` handle. It waits for
   `client-ResumeFile` and replies with `dm-OpenFile` and the accepted offset.
4. The server streams only the remaining revision bytes as ordinary
   `client-WriteFile` frames, then closes with the whole-file size and digest.
   The client keeps a stable part beside the destination, verifies the prefix
   and the completed body with the same rules as a sync download, and renames
   the part into place only on a size and MD5 match.
5. If the requested offset, size or digest is stale, the server restarts at
   zero. If the local part is stale or longer than the advertised size, the
   client discards it before writing. A rejected or interrupted print leaves
   its part (or removes it on a verification failure) exactly like a download;
   a successful print removes it.

A `print` without `-o` writes to the terminal sink and cannot seek, so it keeps
the original `client-OutputBinary` stream with no resume request. A multi-file
`-o` print also uses the original full stream because one offset cannot describe
several revision digests.

## Residual limits

- Resume covers `sync` file opens and single-revision `fcc print -o`. A print to
  a terminal or to multiple files still restarts; the other server-push opens
  (revert, unshelve, integrate, remote resolve) remain full transfers because
  they are not the large-asset path.
- Two processes writing the same workspace target with the same revision can
  contend for one part name. A single client connection drives one sync at a
  time, and the close-time digest rejects a mixed body instead of publishing
  it.
- The server trusts the client's offset up to the exact revision size. A
  malicious client can request any prefix length; the final digest still
  protects the client's own file, and the server never buffers the body.
- A capability client that never answers `client-ResumeFile` keeps only its own
  connection waiting until the normal idle timeout; no shared state or other
  connection is blocked.
- A broker that synthesizes a protocol reply because the upstream stayed silent
  does not advertise resume, so brokered downloads safely use the original
  full-stream path.

## How an upload resumes

1. The server advertises `resumeSupported=1` on its `client-SendFile` request
   for both submit and shelve.
2. The `fcc` client computes the whole-file size and uppercase MD5 by streaming
   the file, then opens the upload with `resume=1`, `fileSize` and `digest`.
3. The server owns a stable part file at
   `tmp/upload-<sha256(user + client + depot)>.part`, with a
   `tmp/upload-<...>.json` sidecar holding `{"digest":"...","fileSize":N}`.
4. On a reconnect with the same user, client and depot, the server
   compares the requested digest and size with the sidecar. A match resumes at
   the current part length; anything else truncates the part and starts at zero.
   A stale part longer than the advertised size, or longer than a newly
   configured per-file limit, is also discarded rather than resumed. The
   change number is deliberately not part of the key: the default submit flow
   allocates a fresh change number on every attempt, so a change-keyed spool
   could never resume that flow. The whole-file digest and size keep the reuse
   content-correct even if the change number or local file changed.
5. The server replies to the resume open with `path`, `handle` (when present),
   `offset` (current bytes already stored) and `func` (`dm-LbrOpen` or
   `dm-ShelveOpen`). The client clamps the offset to the file size, seeks there
   and sends 4 MiB `lbr-WriteFile` chunks until the end.
6. The final `dm-SubmitFile` / shelve completion still carries the whole-file
   MD5 and size, so content is verified as before.

4 MiB chunks matter for more than memory: a single upload frame cannot exceed
the protocol's 256 MiB limit, so chunking is what lets `fcc` (and therefore the
GUI, which uses the shared client crate) upload assets larger than 256 MiB.

## Reference-client compatibility

Reference `p4` clients do not send `resume`, and the server sends them no extra
reply. Their submit/shelve sequence is unchanged. The `fcc` client sends
`resume=1` and waits for an open reply **only** when the incoming
`client-SendFile` carries `resumeSupported=1`. Against an older or reference
server that does not advertise support, it skips the resume fields and does not
wait, so uploads still complete (chunked, without resume).

The same rule protects downloads: reference clients never send
`downloadResume`, so they see no `resumeSupported` field, no `dm-OpenFile`
reply and no wait. Their `sync` output is byte-identical to the pre-change
server.

For print, reference clients never send `printResume` or `printPath`, so the
server emits the original header and `client-OutputBinary` body without an open
frame or offset wait. Their `print` output is unchanged even when they use their
own `-o` and byte-range options, which stay client-side.

## Abandoned uploads

- `dm-AbortCommand` aborts every in-flight submit/shelve part; `dm-ForsakeFile`
  aborts only the current file's part.
- Quota rejections abort all parts for the rejected submit or shelve before the
  error/release is sent.
- At the start of every `user-submit` and `user-shelve` command, uploads older
  than 24 hours are pruned once (not per chunk).
- Startup cleanup removes `tmp/spool-*`, `tmp/upload-*.part` and
  `tmp/upload-*.json`, since no connection can resume across a restart.

## Limits

Per-file limits are read when the upload is opened and enforced while appending.
An over-limit chunk is rejected before any bytes are written; the client gets
code `819997122` ("Submit failed"/"Shelve failed": file larger than the maximum
file size), followed by a release, and the spool is aborted rather than left
resumable at an invalid length.
