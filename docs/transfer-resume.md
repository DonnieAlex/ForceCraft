# Resumable transfers

ForceCraft resumes **uploads** (submit and shelve). Downloads cannot be
resumed because the reference `client-OpenFile` / `client-WriteFile` flow is a
server push with no byte-range request. `p4 sync` and `p4 print` restart from
zero when interrupted.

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
