# Decision 0014 — Bounded per-connection character sets

Status: accepted 2026-12-29. Issue: #676. Supersedes decision 0009 in part.
Related: #473, #513. Supersedes no earlier record.

## 1. Question

Decision 0009 fixed the client and server to UTF-8 and refused every other
character-set name. The scope change in #676 accepts per-connection conversion
for a small, defensible set of encodings. Which encodings are supported, where
does conversion happen, what is refused, and how do binary files, metadata and
the wire marker stay truthful?

## 2. Supported set

Two sets are supported:

| Name | Wire marker | Accepted spellings (case-insensitive) |
| --- | --- | --- |
| UTF-8 | `1` | `utf8`, `utf-8` |
| ISO-8859-1 | `2` | `iso8859-1`, `iso-8859-1`, `latin1`, `latin-1` |

An absent marker and marker `0` are treated as the existing no-conversion
default, which is byte-identical to UTF-8. Every other marker received by the
server is refused explicitly; the server never guesses a table from an unknown
number.

ISO-8859-1 is the only added set. Every byte maps to one Unicode scalar in
U+0000..U+00FF and back, so the mapping is a complete self-contained table with
no replacement policy and no dependency. Wider tables (CJK, Cyrillic, Greek) and
Windows-1252 (which has five unassigned bytes and typographic mappings outside
the Latin-1 range) are refused until they have their own marker, complete table
and refusal matrix. UTF-16 and UTF-32 file types are not character-set targets:
their bytes are not converted by this path.

Client-side charset names are validated before any connection is opened. The
same sentence serves `-C`/`--charset`, `-Q`/`--command-charset`, `P4CHARSET`/
`FCCCHARSET` and `P4COMMANDCHARSET`/`FCCCOMMANDCHARSET`, and an empty value is a
missing name rather than UTF-8.

Precedence for the single connection charset is: command-line `-C`, then
command-line `-Q`, then configured `P4CHARSET`/`FCCCHARSET`, then configured
`P4COMMANDCHARSET`/`FCCCOMMANDCHARSET`, then UTF-8. Every configured value is
validated even when a command-line value overrides it, so a bad setting in a
config file cannot hide behind `-C`.

## 3. Where conversion lives

Conversion happens in the server at the connection boundary. The stored form of
every text body stays UTF-8, exactly as today; the negotiated marker names the
encoding of text bodies on that connection:

- On read (sync, print, diff, annotate and resolve downloads), the server
  converts stored UTF-8 text to the connection encoding before sending content
  frames.
- On write (submit and shelve uploads), the server converts text body chunks
  from the connection encoding to UTF-8 before appending them to the upload
  spool.
- The client does not transcode. It writes the received wire bytes to the
  workspace, so a local text file is in the selected encoding, and uploads those
  local bytes unchanged. Its local add/reconcile type detector reads the
  selected encoding when deciding whether a sample is text.

Binary file types (base `binary`) are never converted in either direction; they
keep their existing framed transfer and byte-exact storage. Command text,
specification bodies, paths and server messages remain UTF-8 on the wire in this
bounded feature, so stored names and metadata are not transcoded. The marker is
never sent for a name the server cannot convert, and the client only sends
marker `1` or `2` for a connection whose text bodies are actually UTF-8 or
ISO-8859-1 bytes.

## 4. Failure, resume and marker rules

- A stored character above U+00FF cannot be represented in ISO-8859-1. The
  server rejects the whole read operation before streaming content, with a
  message that names the character set and the offending character or byte
  position. It never substitutes `?`, U+FFFD or another character.
- Stored bytes that are not valid UTF-8 are refused the same way on a
  non-UTF-8 read. ISO-8859-1 wire bytes always map to UTF-8 on write.
- For non-UTF-8 text downloads, the server omits stored `fileSize`/`serverSize`/
  `digest` values and does not negotiate `downloadResume`, because those values
  describe stored UTF-8 bytes rather than converted wire bytes. Non-UTF-8 text
  uploads likewise do not advertise upload resume, because the client's local
  size and digest describe local-encoding bytes. The UTF-8 path keeps its
  existing size, digest and resume behaviour byte-for-byte.
- The UTF-8 default path performs no conversion, adds no field and produces the
  same frames and bytes as before.

## 5. Options considered

### A. Server-side conversion for UTF-8 and ISO-8859-1 (chosen)

Smallest complete set with a truthful marker. One conversion point serves
every client, storage stays UTF-8, binary framing is untouched and the default
UTF-8 path remains byte-identical.

### B. Client-side conversion only

Rejected. The server would still receive and store bytes in the client's local
encoding, so one workspace's ISO-8859-1 text would become unreadable to a UTF-8
client and the stored-text contract would split by writer. Leaving the wire in
UTF-8 while setting another marker would make the marker untruthful, and every
front end would need its own copy of the tables and refusals.

### C. Convert all protocol text, paths and specifications per connection

Rejected for this feature. It needs a migration story for existing stored
names, a second command-charset marker to keep `-C` and `-Q` distinct, and a
lossless round-trip rule for every metadata field. File bodies are the bounded
acceptance target; command and metadata text stays UTF-8 and says so.

### D. Keep the fixed UTF-8 boundary

Rejected by the #676 scope change. It leaves the requested per-connection
controls permanently unusable.

### E. Add a large or multi-table dependency

Rejected. No encoding crate is present in the lockfile, and a bounded
ISO-8859-1 table is small and auditable. Larger sets can be added later behind
the same interface with their own marker and tests.

## 6. Consequences

- Decision 0009 stays as history for the fixed-UTF-8 interval; its refusal
  behaviour is superseded for UTF-8 and ISO-8859-1 spellings.
- `-C`, `-Q`, `P4CHARSET` and `P4COMMANDCHARSET` select the single negotiated
  marker; unsupported names fail before connecting with the exact list of
  supported sets.
- The GUI keeps its default UTF-8 connection display and its encoding selector
  disabled with an updated reason that names the supported sets and the CLI
  path instead of claiming conversion does not exist.
- A future wider character set needs a new decision record, a complete table,
  a marker definition, round-trip tests for both directions and an explicit
  refusal record for unmappable bytes.
