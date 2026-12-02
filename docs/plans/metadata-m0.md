# M0 metadata instrumentation

Issue: #3. Status: implementation ready; the flags are report-only, no read or
write path changes.

## Flags

| Variable | Default | Meaning |
|---|---|---|
| `FORCECRAFT_METADATA_LAZY_REVISIONS` | off | Reserved for M1; logged only |
| `FORCECRAFT_METADATA_STORE` | off | Reserved for M2; logged only |
| `FORCECRAFT_METADATA_SHADOW` | off | Compare the loaded maps against `metadata.db` at startup |
| `FORCECRAFT_METADATA_SHADOW_SAMPLE` | 1000 | Maximum rows compared |
| `FORCECRAFT_METADATA_SHADOW_STORE` | off | Compare the loaded maps against `MetadataStore` after load |
| `FORCECRAFT_METADATA_SHADOW_STORE_SAMPLE` | 1000 | Maximum rows compared through the store |
| `FORCECRAFT_METADATA_STATS_SECS` | 0 | Log a metrics snapshot every N seconds; 0 disables |

The startup line reports all flags, so a run can prove which mode it used:

```
forcecraft: metadata flags lazy_revisions=false store=false shadow=true shadow_sample=1000 shadow_store=false shadow_store_sample=1000 stats_secs=30
```

## Metrics

`metadata::Metrics` holds load gauges and monotonic counters:

- `load_rows`, `load_revisions`, `load_ms` — last `metadata::load`.
- `listings`, `listing_rows`, `listing_ms` — cumulative `files` listings.
- `shadow_checked`, `shadow_mismatches` — cumulative shadow comparisons.

Logged after load and on the stats interval:

```
forcecraft: metadata loaded rows=1000000 revisions=1000000 in 812 ms
forcecraft: metadata stats load_rows=1000000 load_revisions=1000000 load_ms=812 listings=3 listing_rows=3000000 listing_ms=4200 shadow_checked=1000 shadow_mismatches=0
```

## Shadow compare

`metadata::shadow_compare` samples the in-memory `State.files` map (every Nth
row, up to the sample size) and compares these fields with the `files` row and
the `revisions` count:

- depot path, head revision, head action, head change, head type,
- number of revisions.

Any mismatch is printed with both values and counted. Use it before M2 switches
read paths:

```sh
FORCECRAFT_METADATA_SHADOW=1 FORCECRAFT_METADATA_SHADOW_SAMPLE=5000 \
  FORCECRAFT_ROOT=/var/lib/forcecraft forcecraft
```

## Store shadow compare (M2)

`FORCECRAFT_METADATA_SHADOW_STORE=1` adds a second, report-only comparison
through the M2 read boundary. After the metadata load finishes hydration and
normalization, the server opens `MetadataStore` and samples the in-memory map
with `compare_with_state`, checking the depot path, head fields and ordered
revision history. The flag is off by default, opens no store when unset, and
never switches a handler read.

One line reports the outcome and up to 20 divergent paths:

```
forcecraft: metadata store shadow checked=1000 mismatches=0 missing=0 examples=[]
```

A row that exists only in memory counts as `missing`. An open or query error is
logged and startup continues; a mismatch is never fatal. Use the sample flag
to trade startup time for coverage:

```sh
FORCECRAFT_METADATA_SHADOW_STORE=1 FORCECRAFT_METADATA_SHADOW_STORE_SAMPLE=5000 \
  FORCECRAFT_ROOT=/var/lib/forcecraft forcecraft
```

`FORCECRAFT_METADATA_SHADOW_STORE_SAMPLE` defaults to 1000 and is clamped to at
least one row. The `shadow_checked` and `shadow_mismatches` metrics include
this comparison.

## Baseline (2026-11-29, before M0)

| Measurement | Value |
|---|---:|
| 1M realistic rows, startup RSS | 1,313 MiB |
| Targeted `fstat`, 300 sessions x5 | 179/s, peak 1,334 MiB |
| Mixed 200-session (half add) | 54.6/s, 100 opens, peak 1,334 MiB |
| add + submit at 1M | 9 ms |
| Bodies at startup | none (lazy CAS) |

M0 does not change those numbers; it makes the next measurements comparable and
gives the shadow check a fixed output.
