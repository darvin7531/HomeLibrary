# HomeLibrary

Local-first personal library for Linux and Android. E0/E1 offline core accepted (G1/G2). Linux functional slices through E4.7b merged; E5.1 Android offline reader in development. Not a released application.

## Current milestone

Linux E4.7b: [desktop development notes](docs/e4.md), 374 successful core test entries at merged PR #71. Android E5.1: [mobile composition and build status](docs/e5.md). The following E0/E1/E2 details document historical acceptance milestones, not the current Linux feature set.

G2 accepted at main `b985d75520472a59130254925adfa837ac5b6e23` (PR #46); [CI](https://github.com/darvin7531/HomeLibrary/actions/runs/48405357467) passed 340 standard test entries, zero Clippy warnings, v13 compatibility, 32,768-record and 663,552-edge workloads, six density and seven projection profiles. Standard SQLite v14; verified pre-upgrade backup required. Finite retained limits remain; diagnostic sealed archive copies do not replace original SQL rows. No automatic history pruning or unsupported downgrade. See [capacity and G2 evidence](docs/e1-capacity-default.md).

E2 begins with the [offline epoch contract](docs/e2.md). Public draft roster values are not authenticated membership. No network endpoints yet.

## Run

Install current stable Rust and a C compiler (bundled SQLite). From the repository:

```sh
cargo test --locked --workspace
cargo run -p homelibrary-cli -- --root ./demo init
cargo run -p homelibrary-cli -- --root ./demo import ./tests/fixtures/sample.txt
cargo run -p homelibrary-cli -- --root ./demo list
cargo run -p homelibrary-cli -- --root ./demo checkpoint <edition-id> 5
cargo run -p homelibrary-cli -- --root ./demo resume <edition-id>
cargo run -p homelibrary-cli -- --root ./demo verify
```

Position is a UTF-8 **byte offset** for the E0 text fixture only, not a page number. Only nonempty UTF-8 TXT up to 16 MiB is accepted; no DRM, audio or EPUB support yet. Imports preserve originals. Same bytes in one root reuse the edition. Two roots are independent. Verify reports missing/corrupt originals without deleting metadata. Never use a network filesystem or an untrusted data root.

E0 uses a synchronous exclusive root owner (single SQLite writer), bundled SQLite, durable CAS publication and transactional checkpoints. The E1 immutable mixed journal, conflict-aware projections, durable drafts and verified TXT reading paths are implemented. No authenticated network, Tauri or Android integration yet. IDs are local UUIDs, not enrolled device identities. No automatic original deletion. See [E0 scope and limitations](docs/e0.md). Cargo.lock is committed from the successful Linux CI build. CI uses --locked. See the Actions runs for verified build and test status.

### Interrupted imports

On startup, E0 retries recoverable durable import intents using retained staged or published bytes. Inspect jobs with `cargo run -p homelibrary-cli -- --root ./demo imports`. Missing or invalid data is retained as interrupted. Schema v2 adds recovery metadata without changing migration v1.

### E0 backup / restore

Use new destinations whose parent exists. The backup is a standalone SQLite copy and independent copies of local object/staging files, with a SHA-256 manifest published last. Missing/corrupt catalog files cause failure; unfinished import counts are reported, not a guarantee of recovered unfinished data. Backup and restore are synchronous; use trusted local filesystems. Incomplete directories are retained and rejected as active libraries by the .backup or .restore-incomplete marker. Restore creates new library/profile/origin IDs and preserves edition IDs and checkpoints. Never restore over a live root.

```sh
cargo run -p homelibrary-cli -- --root ./demo backup ./snapshot
cargo run -p homelibrary-cli -- --root ./demo verify-backup ./snapshot
cargo run -p homelibrary-cli -- --root ./restored restore-backup ./snapshot
```

### Automatic upgrade protection

Before upgrading an existing supported schema, HomeLibrary creates and verifies a complete old-schema snapshot under `.migration-backups/vOLD-to-vNEW-UUID/` inside the data root. A fresh database does not need a backup. If a verified snapshot cannot be created (including missing/corrupt catalog files), the migration is refused and the previous schema remains. Old snapshots are never automatically removed. Restore an old snapshot into a new directory using the same restore command; opening the restored library upgrades it safely. This same-disk snapshot protects against migration errors, not disk loss.

### Runtime

The CLI now uses the same dedicated owner runtime intended for later shells. Rust callers can start `Runtime`, clone a typed handle, submit commands and poll/wait for tickets. Default pending capacities: 32 control / 8 bulk, plus one executing command. QueueFull means no admission; a ticket means only in-memory admission, not durable completion. Explicit shutdown drains admitted commands and releases the root. Dropping tickets does not cancel jobs. Control commands overtake queued bulk work, with a burst limit of eight, but cannot interrupt a running operation. Await prerequisite results before submitting dependent commands across lanes. No durable general job queue or background file pool yet.

### Import file executor

Runtime imports now stage, hash, validate, publish and clean files on a dedicated single file thread. SQLite intent and catalog transactions remain on the owner. Control commands can run during these phases. One bulk import is active at a time; other bulk commands (including backups) wait to preserve snapshot consistency. The completion slot is reserved and works during shutdown. Direct synchronous Library calls remain supported. Checkpoint validation still reads the TXT object; full backup, read/verify and startup recovery still execute synchronously on the owner. No general IO pool or durable task queue yet.

### Read/verify and checkpoint cache

Runtime read and full catalog verification now use the same single file executor as import. Other bulk work stays serialized, while owner control commands can run during these file operations. A one-book in-memory checkpoint cache retains at most one verified E0 TXT (up to 16 MiB of text); repeated saves check file identity, size, mtime and ctime and UTF-8 boundaries without rehashing unchanged contents. Changed/missing files invalidate the cache; cold saves still perform a full read and hash on the owner. This cache assumes a trusted local Linux/Android filesystem and immutable CAS, not protection against adversarial external writes or undetected bit rot. Explicit read/verify still hash actual bytes; no global memory or latency guarantee. Backup and startup recovery still synchronous.

### Split-phase runtime backup

Runtime backup first creates the standalone SQLite snapshot on the owner thread, then sends a prepared backup to the single file executor for independent file copies, snapshot verification and manifest publication. Control commands, including checkpoint writes, may run during the latter phase; the backup contains the captured earlier SQLite state. Other bulk work stays queued until the backup finishes, so objects and staging remain stable under application ownership. SQLite capture (VACUUM INTO), direct synchronous Library calls, automatic pre-migration snapshots and startup recovery still block their caller. This is not a fully online or incremental SQLite backup; no disk-space budget, power-loss proof or latency guarantee yet.

### Disk policy

Default advisory free-space margin: 64 MiB. Use `--min-free-bytes N` and optional `--max-payload-bytes N` before the CLI subcommand. Rust callers can use `DiskPolicy`, `Library::open_with_disk_policy`, `Runtime::start_with_disk_policy`, and `Library::restore_backup_with_disk_policy`. Import checks source length before staging, rejects growth/change and rechecks available space during writes. Backup checks estimated standalone DB plus object/staging bytes before capture, then actual DB and file plan before copy. Restore checks payload before creating a destination. Migration backup uses the same policy. Limit counts logical payload, not manifest, allocation overhead, temporary SQLite storage or WAL. Conservative estimates can reject valid operations; incomplete destinations are retained and retry needs a new path. This is not a physical disk reservation; concurrent external allocations and actual ENOSPC still require ordinary error handling. No automatic deletion.

### Bounded import recovery

Startup attempts at most eight unfinished import intents, including recoverable interrupted jobs. `recovery-status` reports that startup pass; `recover --after N --limit N` processes a page (1..=64), prints the continuation cursor and returns failure if a job remains interrupted. `retry-import ID` retries one existing intent via the file executor without restarting or allocating a new job. Rust callers can page with `recovery_page(after, limit)` and call `retry_import` for selected IDs. `next_after=None` means the pass reached the end, not that every operation succeeded. Use the returned cursor to skip earlier failing jobs; restart a pass at zero to retry them. Cursors are local to the root and not stable across external database rewrites. Automatic startup retries always begin at zero: persistent fairness across launches and general durable task scheduling are not implemented. Startup is still synchronous and not wall-time bounded; migration snapshots are independent of this limit.

### Durable job requests (schema v3)

The optional durable import API separates durable request acceptance from file binding. `queue-import UUID TITLE` commits a request with an explicit caller UUID; repeated UUID/title returns the same receipt, conflicting title is rejected. `jobs`, `job UUID` inspect receipts; `run-import UUID PATH` explicitly supplies the source for an awaiting job. `cancel-import UUID` cancels only an unbound request. No source path is persisted or automatically replayed on another machine. Before staging completes, errors leave the request awaiting source (no bytes promised); after the durable import intent commits, the existing retry/recovery mechanism reuses the same ID and verified bytes. Once bound, `run-import` refuses rebinding; use `retry-import` for interrupted intents, `job` for completed result. Backup preserves requests and counts unbound uncancelled requests as unfinished imports. Legacy `import` remains unchanged. This is the first durable job kind, not yet a general autonomous dispatcher or durable source-byte acceptance. Schema 003 is additive; existing migrations remain unchanged.

### Persistent recovery rotation (schema v4)

Automatic startup recovery now resumes after the last attempted import ID stored in SQLite. It selects at most eight jobs from the remaining tail; when that tail is empty on a later launch it wraps to the beginning. Cursor advancement is durable before each attempt, so a failed or crashed attempt cannot indefinitely prevent later rows from being visited across launches. A crash may defer that job until wrap; it remains recoverable and explicit retry is always available. Manual page cursors remain root-local rowids. Restore resets the automatic cursor, not the jobs; old-schema backups still upgrade safely. No absolute source paths are persisted. This is bounded restart recovery, not an always-running background dispatcher or a wall-time bound. New process-kill tests distinguish durable request acceptance from durable staged source binding.

### Reproducible E0 workload

Run `cargo run --locked --release -p homelibrary-core --example e0_benchmark` on Linux. Creates a fresh temporary library with 999 unique 64 KiB TXT files and one 16 MiB TXT, imports them through runtime, tests duplicate import, records list and checkpoint latencies, checks all objects, backs up while submitting checkpoints, reopens and restores. Prints E0_METRIC/E0_RSS/E0_ENV lines and validates invariants; no existing library is touched. Requires sufficient temporary disk space (three libraries plus overhead and safety reserve). CI runs the release example and uploads its text output. Linux VmHWM is process-wide including the harness, not isolated core RAM. Single-run measurements, no strict latency assertion or production SLA; list is not FTS/search; ticket running is not proof of precise file-copy overlap. Synthetic TXT only, not EPUB or audio.

### Catalog pages and heavy workload

Use `list-page --limit 64` or pass both `--after-title` and `--after-id` from the last `next_after` cursor. Rust `list_page` on Library/RuntimeHandle returns up to 128 books ordered by the same binary title/edition ID as list. Live keyset traversal is not a snapshot; concurrent inserts before the cursor require refreshing from the beginning. SQL LIMIT bounds returned rows, not query scan or sort cost; no new schema/index. Existing list remains compatible. Benchmark now uses distinct groups of four matching titles and compares complete paged traversal against list, then samples first/middle/last 64-row pages. `cargo run --locked --release -p homelibrary-core --example e0_benchmark -- heavy` runs 10,000 unique TXT assets (~2.04 GiB), needs at least ~7 GiB temporary free space; heavy CI on the scale branch or manual workflow dispatch with heavy enabled. Baseline remains 1000 books; fixture names changed from the first measurement. No performance guarantee or FTS search yet.

### Indexed catalog (schema v5)

Migration 005 adds work(title,id) and edition(work_id,id) indexes. Page SQL uses a work-first join and explicit title lower bound so SQLite can seek into the index; title/edition ID order and live cursor semantics are unchanged. Equal-title groups across distinct works still require sorting their edition IDs, so a pathological group is not strictly bounded. The release workload prints E0_PLAN diagnostic lines from the bundled SQLite after runtime shutdown, alongside latency measurements. Upgrade from v4 retains existing identity, progress and verified pre-migration snapshot. No new dependencies.

### Checkpoint storage boundaries

The checkpoint use case now depends on application-owned CheckpointRepository and VerifiedTextSource contracts rather than concrete SQLite/CAS operations. The existing Library composes the adapters; other use cases still use concrete storage. No schema/API/dependency change. Tests cover a fake repository refusing writes, real SQLite transaction rejection and retry, process kill after a runtime-acknowledged checkpoint, and a test-only uncommitted SQLite update killed before commit. These are not physical power-loss or filesystem exhaustion tests.

### Import and snapshot storage boundaries

ImportIntent and staged receipts now belong to application ports. ImportBlobStore isolates stage/publish/cleanup, ImportRepository owns intent persistence and atomic catalogue completion, SnapshotSource isolates standalone DB capture. Snapshot inspection reads catalog and unfinished job count through one SQLite adapter connection. Existing storage and public API semantics unchanged. Tests inject catalogue transaction failure after publication, check stage retention and recovery without original, and reject partial snapshot capture. No physical ENOSPC or power-loss claim. The backup report counts unfinished jobs, not proof that missing source bytes can be recovered; E0 snapshots preserve available staging bytes.

### E1 offline history reference model

The experimental `homelibrary_core::history` module replays bounded typed operations in memory, distinguishing delivery dependencies, exact run creation references and explicit same-session position lineage. See [docs/e1.md](docs/e1.md). E0 Library/CLI persistence unchanged; no network, durable journal, coverage or resume recommendation yet. E1/G2 remains open.

E1.2 adds declared continuous traversal events, gap-preserving coverage and deterministic per-run resume projection. See [docs/e1.md](docs/e1.md). It distinguishes active/opened positions, does not select the farthest offset by default, preserves old evidence after rewind, and refuses automatic cross-run merge. Evidence collection, durable history and real library integration are still pending.

E1.3 adds immutable explicit resume choices, local context revalidation and exact declared TXT coordinate compatibility for independently imported editions. Concurrent conflicting choices require review; new candidate versions invalidate an old choice without deleting its record. Compatibility is not automatic aliasing or proof of local asset integrity. See docs/e1.md.

E1.4 adds `history::project_verified_initial`: validates real UTF-8 TXT bytes, SHA-256, length and all historical coordinate boundaries, then derives a shared initial-run view for the same profile/scope and exact coordinate class. Original IDs and per-run histories remain intact. Existing exact-run explicit choices require review in a multi-run view; shared-context choice persistence is not implemented. See docs/e1.md.

E1.5 introduces an experimental canonical binary operation codec (`HLJ1`, 4096-byte maximum). Strict bounded decode checks format, scope, schema, canonical ordering, tags and envelope. Historical semantic admission is still a separate replay step. Not yet a durable journal or authenticated network protocol.

E1.6 adds SQLite schema v6 local canonical history journal. Explicit `init_history`, bounded `history_store`, `history_records`, `history_replay`, and `history_scopes` on Library/RuntimeHandle. Stored envelope-valid evidence (including pending/rejected facts) is not accepted/ACKed history. Atomic batches, exact-byte duplicates and conflict rejection, per-record SHA-256 integrity checks. Isolated restore archives old scopes without rewriting records; new active scope is initialized explicitly. Experimental 4096 total records/64 scopes/64 records per batch; no network, sequence allocation, drafts or existing checkpoint integration. See docs/e1.md.

E1.7 adds schema v7 and `history_append(scope,request,LocalHistoryCommand)` on Library/RuntimeHandle. Local origin sequence is derived from the contiguous receipted accepted prefix; operation and request receipt commit atomically. Same request/event retries return the original operation, different event fails. Received records may not claim local origin. Local choice context is checked in the append transaction; no draft freeze yet. Restore retains archived receipts but cannot author there. Experimental v6 unreceipted local-origin history is preserved and blocks authoring rather than silently adopted. No actual renderer evidence or checkpoint integration yet.

E1.8 adds schema v8 and atomic `save_history_checkpoint`/`history_draft` on Library/RuntimeHandle. One unpublished position per edition/active scope; forward updates coalesce without allocating journal sequence. Actual TXT verification uses existing checkpoint cache; exact accepted run/profile/hash/length required. Stale revision, session/run switch, backward coalescing and legacy checkpoint bypass fail rather than overwrite draft. Local position/choice append for that run blocked while pending. Snapshot validates draft inventory/references/active checkpoint; isolated restore archives original draft. Freeze/publish not yet implemented: this is an opt-in experimental path, not suitable for normal reading flows until freeze supports rewind/session transitions. No traversal evidence inferred. See docs/e1.md.

E1.9 adds schema v9 and `freeze_history_draft`: exact version publication of an active position, explicit local predecessor, atomic journal/receipt/draft deletion, retry safe even after a newer draft. No inferred coverage or automatic seek. Explicit freeze enables rewind/session transitions; generation fencing and performance work remain. See docs/e1.md.

E1.10 adds schema v10 and explicit durable producer generations per edition/scope. `claim_history_producer` rotates a generation with compare-and-swap; `save_fenced_checkpoint` and `freeze_fenced_draft` require the exact current lease. Unmanaged legacy editions retain their existing APIs; managed editions reject unfenced progress writes and direct position/traversal appends. Pending drafts must be frozen before switching run/session, but same-session reclaims preserve them. See docs/e1.md.

E1.11 caches only one accepted run creation fact on the SQLite owner for warm draft writes. Journal mutation paths invalidate it and SQLite data_version detects external commits; revision, generation, exact run coordinates and CAS checks remain. Run `cargo run --locked --release -p homelibrary-core --example e1_benchmark` for cold/warm save and full replay at 1/256/1024/4000 records. No schema change or production SLA.

E1.12 avoids the redundant replay during draft publication and double decoding on typed journal scans. Full post-delete validation and prospective replay remain; no schema or public API changes. See docs/e1.md.

E1.13 adds the experimental pure Rust catalog reference reducer: field-level conflicts, generation/delete barriers, parent visibility, explicit metadata clears and deterministic projection from a complete typed fact set. Not yet connected to SQLite, import or synchronization. See docs/e1.md.

E1.14 adds pure local catalog command preparation with exact field, generation, parent and restore-review contexts. No durable append or sequence allocation yet. See docs/e1.md.

E1.15 adds a bounded typed mixed-domain replay: history and catalog share one origin/sequence prefix while keeping domain-specific semantic references. No codec or storage change. See docs/e1.md.

E1.16 adds canonical HLC1 catalog records (32 KiB bound) alongside unchanged HLJ1 history encoding (4 KiB). Mixed codec remains offline; SQLite integration is a later slice. See docs/e1.md.

E1.17 migrates SQLite to v11, preserving immutable history bytes, digests, receipts, drafts, freezes and producer fences. Schema capacity supports HLJ1 (4 KiB) and HLC1 (32 KiB); catalog ingestion is not enabled yet. See docs/e1.md.

E1.18 adds durable mixed record readers and replay-aware history consumers; legacy-only APIs refuse mixed scopes. Catalog ingress remains disabled. See docs/e1.md.

E1.19 adds durable local catalog commands and full-intent receipts (SQLite v12) on the shared origin sequence. No remote catalog ingestion or legacy TXT inventory mutation. See docs/e1.md.

E1.20 adds bounded local mixed evidence ingestion, atomic dedup/conflict handling and restart/restore tests. No network or trust admission. See docs/e1.md.

E1.21 aligns mixed replay and storage budgets and adds a release mixed workload. Older over-budget evidence remains readable/exportable; no silent truncation. See docs/e1.md.

E1.22a isolates competing catalog creation facts and reports blocked dependencies; verified backups preserve quarantined draft/producer evidence. Current catalog stays withheld until explicit recovery; no winner or authority transition. See docs/e1.md.

E1.22b adds explicit archived metadata recovery preview and bounded atomic creation into an independent empty journal; original facts remain unchanged. See docs/e1.md.

E1.23a publishes an existing verified TXT into the catalog atomically with a scoped local attachment (SQLite v13). Original assets and checkpoints unchanged; current catalog read checks visibility. See docs/e1.md.

E1.23b adds guarded current catalog run/start/resume and file-executor verification for catalog TXT operations. Legacy evidence remains separate. See docs/e1.md.

E1.24a audits local author receipt bindings, reconstructible TXT publication association inventory, and heavy local inventory workload. See docs/e1.md.

E1.24b adds opt-in release density, reading, authored-prefix, graph and aggregate-cap workloads. No production capacity or network admission claim.

E1.24c reuses the already validated complete mixed catalog for local command preparation and avoids duplicate inventory copies during publication. Full prospective replay and receipt validation remain.

E1.24d uses a short-lived, version-checked catalog observation to avoid a second full replay during unchanged TXT read/start/resume; any intervening mutation causes full revalidation.

E1.25a introduces an explicit disposable on-disk journal fact/dependency index for reference verification only. Authoritative SQLite v13 and existing admission unchanged.

E1.25b supports explicit incremental sidecar writes with full source parity and conservative reverse invalidation candidates. No change to authoritative acceptance.

E1.25c1 adds reference-checked shadow incremental admission and sidecar delta parity. Current authoritative replay unchanged; catalog materialization remains full.

E1.25c2 shadow refresh materializes changed catalog entities only and indexes exact accepted run membership, with independent full reference parity.

E1.25c3a batches shadow history parity checks and records phase-specific diagnostic measurements. Durable projection storage is a separate follow-up.

E1.25c3b adds reference-verified binary status revisions and explicit bounded atomic publication in one disposable root-wide file. This diagnostic is not used for current reads, admission or backup and does not accelerate cold start. See docs/e1.md.
