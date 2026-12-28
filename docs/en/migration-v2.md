# Migrating to v2.0 — Backup, Upgrade, Restore

> Applies to **taodb 2.0.0** and later. v1.21 stores (bincode `memories` + `supersession`, data format 1) are upgraded automatically on first open, with a file backup. For the v2 concepts behind these changes read [Concepts](concepts.md); for design boundaries read [B-lite Architecture and Boundaries](b-lite.md).

## What changes on disk

| | v1.21 | v2.0 |
|---|---|---|
| Record table | `memories` (bincode `Memory`, CRC32) | `records` (key = ULID, value = CRC32(JSON `RecordEnvelope`)) |
| Data format | `format=1`, codec `bincode-1.3-fixint+crc32` | `format=2`, `schema=2`, codec `json-envelope-v2+crc32` |
| Envelope axes | `Memory` fields only | `kind × scope × time × retention × provenance × version` + `links` + `status` + `extensions`; the full legacy `Memory` is embedded under `content` (nothing from v1 is dropped) |
| Time | narrative `time_ns` + `chapter_index` | four-part time (`occurred` / `recorded` / `valid` / `presentation`) + named timelines |
| Supersession | `supersession` map | `links` (`supersedes` / `superseded_by`) + `status=superseded`, plus the legacy `supersession` map retained |
| Audit | none | append-only hash-chained log in the `audit` table + meta head `audit_head_seq` / `audit_head_hash` |

The legacy `memories` table is **kept as a read-only backup** inside the migrated database; it is not dropped.

## Automatic upgrade (first open)

When a v2 binary opens a v1 database (no format meta, or `format=1` with `memories` rows):

1. The whole database file is copied to **`taodb.redb.v1.bak`** next to the database (only if that backup does not already exist).
2. In the same database, every readable v1 record is converted to a v2 envelope in the `records` table:
   - `Narrative` → `kind=event`, `Constraint` → `kind=constraint` (tier defaults to `scoped`), `Supersession` → `kind=supersession`;
   - `第N回` / `chapter_index` titles become `occurred.ordinal/label`, `timeline=chapter`; other narrative time → `timeline=narrative`; wall-clock time → `wallclock`;
   - supersession edges become `superseded_by` / `supersedes` links and `status=superseded` on the target;
   - provenance `source=legacy`; `retention` derived from `energy_floor` (constraint → `permanent`; floor ≥ 0.5 → `durable`; floor > 0 → `standard`; else `transient`).
3. Meta records `format=2`, `codec=json-envelope-v2+crc32`, `schema_version=2`, `migrated_from=v1`, `migrated_at`; an audit event `migrate` records counts and the backup name.
4. Records that fail CRC32 or cannot be deserialized are **skipped and reported** on stderr (never silently dropped); the rest migrate.

The upgrade is refused (with a clear error) when:

- the database format is newer than this binary (`format > 2`), or `format=0` (illegal/too old);
- the recorded codec is not the expected one for that format;
- a recorded `enum_layout` is incompatible with the current `MemoryType` layout.

## Preview before upgrading: `migrate --dry-run`

```bash
# Preview on a temporary COPY. The original database is never modified.
taodb migrate --data ./taodb-data --user me --project myproj --dry-run

# Apply (or simply open the store with any v2 command; opening auto-migrates)
taodb migrate --data ./taodb-data --user me --project myproj
```

`--dry-run` copies the database to a temp directory, migrates the copy, and prints the migration info JSON: `schema_version`, `format`, `codec`, `origin`, `migrated_from`, `migrated_at`, `backup_path`, `backup_exists`, `memory_count`, `counts_by_kind`, `counts_by_status`, `timelines`, `audit_head_seq`, `audit_head_hash`, `written_by`. A custom v1 store will show a `taodb.redb.v1.bak` in the preview copy; the real directory is untouched.

Without `--dry-run`, `migrate` opens the store (which performs the automatic upgrade if needed) and prints the same info; it then tells you whether a v1 backup exists.

## Backup and restore

- **Back up** by stopping taodb processes and copying the whole data directory (or the single `taodb.redb` file); or use `taodb export` for a portable JSONL snapshot.
- **Before upgrading**, copying `taodb.redb` yourself is the simplest belt-and-braces step; the automatic `taodb.redb.v1.bak` is created on first open.
- **Roll back to v1**: stop taodb, replace `taodb.redb` with `taodb.redb.v1.bak`, and use a v1.21.x binary. A migrated (format 2) database is not readable by v1 binaries; the in-database `memories` table is kept for data provenance, not for v1 tooling.
- **After upgrading**, `taodb.redb.v1.bak` is **not** updated again. Keep it until you are confident in v2, then manage it like any other backup (it contains the old plaintext data).

### Export / import (v2)

`taodb export` writes JSONL with three line kinds:

```json
{"kind":"record","record":{ /* RecordEnvelope */ }}
{"kind":"supersession","target":"<id>","supersession":"<id>"}
{"kind":"audit","event":{ /* AuditEvent */ }}
```

`taodb import` accepts `record`, `memory` (v1-compatible upgrade), and `supersession` lines. It validates every line before writing and aborts without writing if any line is invalid. **Audit lines are skipped on import** — the hash chain is never restored or forged from an untrusted export; the import itself writes one audit event `import` with counts. Import preserves record ids, revisions and content hashes.

## Encryption caveat (experimental)

If `TAODB_MASTER_KEY` is set while migrating or writing, records are sealed at rest. Opening the store **without** the key leaves encrypted records unreadable (skipped and counted, not panicking). Keep the key backed up separately from the database; losing it means losing those records. See [SECURITY.md](../../SECURITY.md) and [B-lite Architecture](b-lite.md#crypto-shredding-experimental).

## Audit-chain backup caveat

The audit chain detects edits, deletions, gaps and head mismatches made without rewriting the whole chain. It is **not** tamper-proof against an attacker who rewrites every row and the meta head; keep an external copy/anchor of `audit_head_seq`/`audit_head_hash` if you need stronger guarantees. Backups (including `.v1.bak`) may retain pre-purge content and ciphertext.

---

Back to [Documentation](index.md) · [HTTP API](http-api.md) · [B-lite Architecture and Boundaries](b-lite.md)
