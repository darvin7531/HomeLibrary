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

## Final G2 evidence review — 10 December 2026

Z10 in project document 24 explicitly defines E1/G2 as immutable operation journal, replay and projections, exact candidate lineage/coverage, remove-wins generation, aliases, durable drafts, permutation/reference-vs-incremental checks and crash before/after freeze. No network required for this gate.

| Criterion | Representative observed passing evidence, PR #45 job 148651216490 and associated jobs |
|---|---|
| Immutable journal and deterministic replay | durable_pending_then_contiguous_replay_across_runtime_restart; corrupted_record_blocks_replay_and_snapshot_completion; history_only_replay_and_projection_match_legacy |
| Candidate lineage and coverage | coverage_gap_is_not_filled_and_prevents_automatic_continuation; unrelated_old_coverage_cannot_justify_a_new_jump; foreign_run_candidate_and_incorrect_choice_lineage_are_rejected |
| Remove-wins and generation | stale_patch_never_restores_or_rewrites_new_generation; old_generation_patch_delete_and_duplicate_creation_are_rejected_after_restore; parent_visibility_and_generation_fence_child_commands |
| Verified initial aliases and choices | different_hash_length_profile_or_reread_prevents_initial_alias; shared_choices_converge_and_late_heads_invalidate_applicability_not_history; shared_choice_runtime_rejects_draft_arriving_during_verified_file_phase |
| Durable drafts and fencing | v8_pending_draft_survives_migration_and_can_freeze; switch_requires_freeze_and_blocks_all_unfenced_write_paths; injected_freeze_receipt_failure_rolls_back_delete_and_operation |
| Reference and incremental projection | shadow_refresh_matches_reference_across_arrival_permutations_and_cycle; shadow_batch_parity_partitions_once_and_checks_global_recommendation_changes; late_creation_collision_retracts_checkpoint_and_cross_origin_cut_is_rejected |
| Process death | acknowledged_freeze_survives_process_kill; killed_shared_choice_recovers_operation_and_receipt_as_one_unit; killed_archive_publisher_leaves_no_final_file_or_exact_sealed_copy. Existing pre-commit freeze boundary evidence must also be retained. |
| Finite retained capacity and upgrade | real 32768-record workload; 663552-edge pure history; actual v13 CLI refusal and verified v14 restore; six density and seven projection profiles |

PR #44 merged c073661021c4ae79fb705d5bddb885b7cbab196f, corrected CI 48401120552 and 48401132024 success. PR #44 PR jobs 148650837179 (335 entries) and 148650836914 (340 entries including dedicated graph release test); one Clippy test-module placement warning. PR #45 original head d957ea53e21e59ac88a4deb618f8e420bc54071a passed push 48401222315 and PR 48401238528. PR job 148651216490 reports 339 entries, job 148651246820 336 entries including dedicated graph test and explicit v13 regressions; one same Clippy warning. All six density profiles (148651216366), seven projection profiles (148651216569) and historical CLI compatibility (148651216494) passed. Promotion graph HWM 164940 KiB, legacy/mixed replay 184.567/176.933 ms (one Linux run). The warning is fixed by moving the existing test module below production items. Following retarget, overlapping lock changes caused a merge conflict; this fresh branch starts at merged #44 and copies only intended promotion files and documentation. No history rewrite or behavior change to lock. Final head CI pending. Until confirmed and merged, G2 is not formally closed.

G2 scope is TXT/reference core, not full product. No automatic peer-aware pruning, indefinite capacity, audio/EPUB/FB2, remote resource attachment, platform UI, physical power-loss guarantee or Android performance SLA. Recovery of archived facts beyond explicit creation seeds and authoritative relocation/compaction remain separate later design issues. Do not claim G3 or later risks resolved. Before networking, review R59/R65/R66/R69 and epoch/owner recovery contracts. 
