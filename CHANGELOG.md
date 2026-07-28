# Changelog

All notable changes to taodb will be documented in this file.

## [1.1.0] - 2026-07-28

### Added
- `taodb_supersede` MCP tool — explicit invalidation via permanent supersession event (ADD-only, original memory preserved as history)
- HTTP `POST /v1/memories/:memory_id/supersede` endpoint for parity
- README repositioned as **"sidecar memory backend for LLM agents"** with K8s sidecar analogy (Istio-for-memory framing)
- 4 new unit tests in `tests/supersede.rs` covering: original preservation, permanence under decay, container sharing for recall, and not-found handling

### Changed
- README: added `taodb_supersede` row to MCP tools table, with semantic distinction from `taodb_forget` (forget = hard delete, supersede = mark invalidated)
- README: 顶部和中文摘要都加了 sidecar 定位（一句话 Istio 类比）

## [1.0.0] - 2026-07-03

### Added
- Initial public release — built for AI Creators
- MCP server with 8 tools (`taodb_memorize`, `taodb_recall`, `taodb_recent`, `taodb_forget`, `taodb_stats`, `taodb_decay`)
- HTTP REST API (`/v1/memories`, `/v1/recall`, `/v1/recent`, `/v1/decay`, `/v1/stats`, `/v1/users`, `/v1/projects`)
- Three-layer memory architecture: Constraint (permanent rules) / Narrative (decaying events) / Sensory (cross-domain triggers)
- Multi-tenant user/project isolation
- CRC32 data integrity verification
- Temporal-spatial indexing via redb B-tree
- Reconsolidation boost on recall (+0.05 energy)
- Energy floor mechanism for permanent memories (0.0 transient → 0.7 permanent)
- Dual protocol support (MCP + HTTP)
- Cryptographic token generation (rand + OS CSPRNG)
- Sensory indexing (Proust involuntary memory — cross-container, cross-timeline recall by texture/mood/pattern)
- `taodb_recall_constraints` and `taodb_recall_sensory` tools
- Multi-dimensional recall (道/天/地/人/物) with weighted scoring
- English and Chinese documentation
