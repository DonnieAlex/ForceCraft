# Decision 0013 — Replication failover is operator-driven, not automatic

Status: accepted 2026-12-13. Implemented for fencing, verified final
catch-up, promotion and open/lock transfer in #688 (operator-driven, epoch
increase on freeze, second promotion refused without a new epoch), and for
reverse resync in #689 (epoch/cursor reconciliation, divergent-commit
quarantine with explicit keep/discard decisions, and demotion of the returning
old master to standby). Issues: #674 (umbrella), #687 (topology), #688
(failover and lock transfer), #689 (reverse resync). Supersedes the "out of
scope" wording for failover only; the rest of the replication boundary is
unchanged.

## 1. Question

The server keeps a signed journal and a read-only replica mode, but a standby
cannot take over. Should failover be an automatic election between servers, or
an operator-driven promotion with an explicit write freeze?

## 2. Options considered

1. **Automatic election with consensus.** Standbys vote, detect partitions and
   promote themselves. Highest availability, but it needs a full journal for
   every ordinary multi-frame command, a lease or quorum mechanism, partition
   handling, and a durable election log. The failure mode is divergent history,
   which is worse than downtime for a version-control system.
2. **Synchronous replication.** Every write waits for a standby. Removes data
   loss on failover, but couples write latency and availability to the second
   server and changes every write path.
3. **Operator-driven promotion with a write freeze.** The operator (or a
   drill script) fences the old master, lets the standby pull one final signed
   snapshot, then promotes it. Downtime is seconds, history cannot diverge
   because only one server accepts writes at a time, and no new consensus
   machinery is needed.

## 3. Decision

Option 3. Failover is **operator-driven**:

- Promotion is an explicit command, not a timer or an election.
- The old master is fenced first: an epoch increase makes it refuse writes and
  lock decisions with an explicit reason.
- The standby pulls one final signed snapshot after the freeze and verifies it
  before it can be promoted.
- Opens and locks move under the new epoch or are refused and listed for
  re-establishment. Two servers must never grant the same exclusive lock.
- A returning old master rejoins as a standby only after epoch and cursor
  reconciliation; a divergent local commit is quarantined for an operator
  decision and is never auto-merged.

## 4. Out of scope

- Automatic election, quorum, leases, partition detection and self-promotion.
- Synchronous replication and any write path that waits on a standby.
- Zero-freeze promotion. Removing the freeze requires journal coverage of the
  ordinary multi-frame commands, which is a separate prerequisite and is not
  part of #687-#689.

## 5. Revisit conditions

Automatic failover may be reconsidered only when all of these exist: full
journal coverage of the ordinary write family, a tested fencing mechanism, a
lease or quorum implementation, partition tests, and a documented recovery
path for a split-brain that still manages to happen. Until then, the automatic
path stays refused and documented.
