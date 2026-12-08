# Client machine-readable and global output options

Status: implemented for the `fcc` command-line client.

The default output is the line-oriented text described by each command's help.
The options below add a machine-readable representation or a presentation
change. With none of them selected, stdout, stderr, ordering, blank lines and
exit status are unchanged.

## 1. Selecting a representation

Global options go before the command:

```sh
fcc -Mj files //depot/...
fcc -z fstat //depot/readme.txt
fcc -G opened
fcc -s info
fcc -I sync //depot/...
fcc -x arguments.txt -b 50 print
```

| Option | Long form | Effect |
|---|---|---|
| `-Mj` | `--json` | One JSON object per output unit, one object per line. |
| `-z` | `--tagged` | `field value` lines with a blank line between records. |
| `-G` | `--marshalled` | Python `marshal` dictionaries for record-producing commands. |
| `-s` | `--message-tags` | Prefix human output lines with `info`, `warning`, `error`, `data` or `spec`. |
| `-I` | `--progress` | Write transfer progress to stderr. |
| `-x FILE` | `--xargs FILE` | Read command arguments from `FILE`, one non-empty trimmed line per argument. |
| `-b N` | `--batch-size N` | Run at most `N` file arguments per command when `-x` is used; default `1`. |

Only one of `-Mj`, `-z` and `-G` may be selected. `-s` is a human-output
presentation option and cannot be combined with a machine representation.
`-b` requires `-x`. A batch never mixes a specification read from stdin with
`-x`; `-i` and `-x` together are refused.

## 2. JSON lines (`-Mj`)

Stdout is a sequence of JSON objects separated by newlines. Every line is a
complete object and every value is a string, including numbers, because the
records carry their protocol text form. Keys are sorted, so the same record
always serializes the same way. A newline inside a value is escaped by JSON and
does not split a record.

Server data records go to stdout. Warnings and errors go to stderr as JSON
lines with the same shape, so the two streams can be read independently and a
script can choose whether to merge them.

```json
{"action":"add","change":"change 1","depotFile":"//depot/a.txt","depotRev":"#1","message":"//depot/a.txt#1 - add change 1 (text)","recordType":"message","serverCode":"352327915","type":"text"}
```

### Record types

Every object has `recordType`. The remaining fields depend on the type.

| `recordType` | Fields |
|---|---|
| `message` | `serverCode`, every data field from the server record, and `message` for the rendered text. |
| `fstat` | Every data field from the `client-FstatInfo` record. |
| `data` | `data` and `encoding` (`utf8` or `base64`). |
| `spec` | `spec`, the full specification text. |
| `warning` | `severity`, `warning`, `serverCode` and any data fields. |
| `error` | `severity`, `error`, `serverCode` and any data fields. |

A raw output frame that is valid UTF-8 is emitted as `encoding: utf8`; any other
frame is emitted as `encoding: base64`. This keeps binary print output inside a
valid JSON line without corrupting the bytes.

A command that returns a specification form emits one `spec` record. A graph
payload that is raw file content emits a `data` record.

An error record looks like this:

```json
{"error":"Access denied.","recordType":"error","serverCode":"805306368","severity":"error"}
```

The process exit status still follows the command result: an error record sets
status 1, a warning record alone does not.

## 3. Tagged output (`-z`)

Each record is one or more `field value` lines followed by a blank line. Fields
appear in the order the command built them. Backslash, newline, carriage return,
tab and NUL inside a value are written as `\\`, `\n`, `\r`, `\t` and `\0`, so a
record can be split on line breaks without losing data.

```text
recordType message
serverCode 352327915
depotFile //depot/a.txt
depotRev #1
action add
change change 1
type text
message //depot/a.txt#1 - add change 1 (text)

```

`message` records use the same fields as the JSON representation. A `warning`
or `error` record has the same fields shown in the table above and is written
to stderr.

## 4. Marshalled output (`-G`)

`-G` writes one Python `marshal` dictionary per record. The encoder uses
marshal version 2 with string keys and string values, which Python 3 reads with
`marshal.load`:

```python
import marshal
import sys

while True:
    try:
        record = marshal.load(sys.stdin.buffer)
    except EOFError:
        break
    print(record["depotFile"])
```

Record-producing commands are supported: `files`, `fstat`, `changes`,
`changelists`, `opened`, `have`, `dirs`, inventory listings, administration
listings and specification commands. Commands whose output is a raw payload
(`print`, `diff`, `diff2`, `annotate`, `blame`, `grep` and `graph`) are refused
before a connection is opened. The refusal names the option and the command;
the client does not substitute a dictionary that drops or mangles the payload.

## 5. Message tags (`-s`)

`-s` changes only human output. Informational lines start with `info: `,
warning lines start with `warning: `, error lines start with `error: `, text
lines start with `data: ` and a specification form starts with `spec: `. Blank
separator lines stay blank. Raw bytes that are not valid UTF-8 are passed
through unchanged rather than being converted lossily.

## 6. Progress (`-I`)

`-I` writes `progress:` lines to stderr when a transfer starts, advances and
completes. Progress never goes to stdout, so `-I` may be used with any output
representation without changing the command data. A script that reads JSON or
tagged records should read stdout; stderr carries progress and diagnostic
records.

## 7. Argument batches (`-x` and `-b`)

`-x FILE` reads arguments from `FILE`, one per line. Leading and trailing
whitespace is trimmed and empty lines are skipped. Without `-b` each argument is
run in its own command. With `-b N`, `N` successive arguments are appended to
one command invocation. The command and its own options come from the normal
command line; file arguments follow them.

The client stops with the first nonzero command status only after finishing the
batch loop, and reports the last nonzero status. `-x` cannot be combined with a
command that reads a specification from stdin (`-i`).

## 8. Compatibility and limits

- The default text output is byte-stable when none of these options is used.
- Machine formats describe the command result; they do not change the wire
  command, arguments, permissions or workspace changes.
- `-G` is intentionally narrower than `-Mj` and `-z`: raw-content commands are
  rejected instead of approximated.
- Field values stay in their protocol spelling. A consumer that needs a bare
  revision number should remove the leading `#` from a `depotRev`/`workRev`
  value; the client does not silently rewrite it.
