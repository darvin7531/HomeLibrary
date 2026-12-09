# E1.27e3 — Standard v14 profile promotion candidate

Status: promotion candidate rebased by copying intended file changes onto merged PR #44; not yet a production default on main. Requires corrected PR #44 (migration, graph ceiling and root lock) and its full CI, then this branch's independent CI and final G2 audit. The original source of truth remains SQLite, not diagnostic archive exports.

## Standard finite retention contract

Core and CLI Cargo default features enable long-lived-journal, schema v14 with fixed 32768-record capability. Root-wide limits: 32768 original operations and 64 MiB canonical encoded payload across active and archived scopes, 64 scopes, 4096 drafts and producers each. Per-scope catalog ceiling 4096 facts, 16 MiB metadata, 65536 catalog semantic edges, 262144 mixed required pairs, 663552 pure-history required pairs. Independent bounds can be reached sooner than count. Per-record, batch, alias, choice and delivery limits unchanged. No pruning, relocation, peer stability or ACK authority. At cap, refuse new evidence atomically, preserve existing rows and exact retries. No claim of unlimited lifetime. At 16 published events/day and 900 initial catalog/run operations, record-count-only estimate is about 5.4 years; actual usage, bytes and archive epochs matter.

The explicit --no-default-features workspace build is the v13 compatibility fixture only (4096 records). CLI explicitly forwards its default feature to core; disabling defaults for both cannot accidentally re-enable core v14 through the CLI dependency. Do not use this as a downgrade: it refuses v14 roots/backups even below 4096 records. Previous pinned actual v13 CLI refusal remains mandatory. Standard upgrade automatically uses verified pre-migration snapshot and transaction, never strips version marker.

## Evidence available before promotion

PR #43: two 32768-record release workloads passed, replay 79.377–101.466 ms, full-process HWM ~113 MiB, 4,690,581 canonical bytes, 12,041,960 logical SQLite/WAL/SHM bytes; cap/retry, freeze, choice, backup/restore and Runtime reopen checks passed.
PR #44 cf77353f: two exact 663552-edge dense pending graph workloads passed, replay legacy 183.257–226.018 ms and mixed 174.364–207.199 ms; whole-process HWM ~161 MiB including reference comparisons. Two historical CLI compatibility jobs passed, verified v13 snapshot and v14 restore, exact bytes and refusal hashes. Full regression at that head did not pass (historical synthetic v6 fixture and transient Busy). Corrections on PR #44 still require CI. No Android resource, responsiveness or physical power-loss SLA.

## Promotion checks

- Standard workspace compile, tests, Clippy, release E0/E1/mixed workloads must pass with v14 defaults; run 32768-record and 663552-edge workloads without explicitly enabling features.
- Explicit v13 no-default workspace tests/Clippy still pass; seed real v13 fixture, upgrade using standard v14 build, open through standard CLI, reject via actual pinned v13 CLI, verify identical canonical source and receipt/draft, backup/restore and refusal hashes.
- Rerun original density and projection audit jobs on this branch. Dense 4096-record fixture is not the new global limit: preserve four-record diagnostic index update, validate extra small creation is accepted only in v14 after the original measurements, keep older limit refusal in compatibility build.
- Audit against Z10/G2: immutable operation journal; deterministic replay and projections; exact candidate lineage/coverage; remove-wins metadata generations; verified initial-run alias/choice semantics; durable draft/freeze and producer fence; reference vs incremental parity; process-kill before/after freeze. Verify exact regression, migration and workload job evidence at final head. Prior passed tests do not substitute for final head results.
- Defer destructive/global peer-aware GC, authenticated pairing/epochs, reconciliation and ACK semantics to G3 or later. Native mobile lifecycle/device tests belong to later platform gates. Document finite capacity and unsupported formats; do not imply G2 or MVP complete before verification.

This change selects the previously tested finite envelope as the standard MVP build, rather than delaying networking for a speculative lossy compactor. No new dependencies or change to v14 migration SQL. No extra product features in E1.
