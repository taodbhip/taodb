# Design Philosophy — Hippocampus, Space-Time, and the Five Layers

> **We're not building a better search engine. We're giving your agent the anatomy of memory.**

> **Status:** **v2.0 + v2.1** are implemented and released as tag **v2.1.0**. This page maps the design philosophy to the shipped mechanisms; anything marked *deferred (v2.2+)* is not implemented. Mechanism names and defaults follow the released code and [API Reference](api-reference.md).
>
> This page explains the design philosophy behind taodb and maps each idea to concrete mechanisms. It is not marketing: the metaphors are useful only where they predict a specific default, field or tool. See [Concepts](concepts.md), [Architecture and Boundaries](b-lite.md), and [Why Not Vector DB?](../why-not-vector-db.md).

## Design philosophy is not a capability claim

taodb's vocabulary borrows from the hippocampus, space-time, and Daoist ideas (道生天，天生地，地生人，人生物 / 无为 / 反者道之动). These are **design commitments** that make the system's defaults coherent. They are **not** claims that taodb:

- has consciousness, feelings, or human-like memory;
- "understands" text, reasons about meaning, or judges truth;
- automatically injects every constraint into the model's context;
- never forgets, or remembers everything;
- beats vector databases on a benchmark, or reproduces a published scientific result.

Every behavioral statement in these docs must be traceable to code and tests. Where the implementation is thinner than the metaphor, we say so.

## 1. The hippocampus, not the brain

taodb is the **hippocampus** of an LLM agent — not its brain, not a database, not an agent.

| Component | Role |
|---|---|
| **LLM** | The brain: understanding, judgment, creation, synthesis |
| **Skills / system prompt** | Working memory: the procedure for the current task |
| **taodb** | The hippocampus / long-term memory: raw evidence, structural indices, lifecycle |

The metaphor commits taodb to four things, and only these:

1. **Raw evidence is the single source of truth.** A memory is stored as written; taodb does not auto-summarize, rewrite, merge or silently replace the original text. `content` in the v2 envelope is the full legacy `Memory` payload.
2. **Space-time and sensory indexing.** Memories are indexed by when, where, and what the body/senses were doing — not by an embedding of their content. (Time, containers, `senses`, and v2 generalized `anchors`.)
3. **Explicit consolidation as a derived layer.** Consolidation (a summary or synthesis produced by a host LLM) is allowed only as a *derived* record that links back to its sources (`derived_from`), is excluded from default recall/brief, and can be rolled back (`rollback_derived`). It never becomes the new truth. (Implemented in v2.0; v1.21 had no consolidation.)
4. **A forgetting ladder.** Memory is managed through explicit stages — supersede, retract, archive, tombstone, purge (and optional crypto-shredding) — with an append-only hash-chained audit trail. (Implemented in v2.0; v1.21 had supersede and forget only.)

What the metaphor **does not** commit us to: semantic understanding, automatic extraction or capture, automatic relevance verdicts, automatic constraint injection, or any promise that the host will recall the right thing. The brain decides; the hippocampus indexes, binds, and lets go.

## 2. Space-time (天 / 地)

### Time is not one clock

v2.0 implements a **four-part time model** and **named timelines**:

| Aspect | Question it answers | v2.0 field | v1.21 equivalent |
|---|---|---|---|
| **occurred** (fabula) | When did it happen in the story/project timeline? | `time.occurred` (`clock`, `timeline`, `ordinal`, `label`, `absolute_ns`, `precision`) | narrative `time_ns`, `第N回` containers |
| **presentation** (syuzhet) | In what order is it told / shown? | `time.presentation` (`chapter_index`, `order`) | `chapter_index` + `chapter_span` |
| **recorded** | When did the engine write it? | `time.recorded` (wall-clock ns) | engine-assigned insertion time |
| **valid** | During what window was the claim true/in force? | `time.valid` (`from_ns`, `to_ns`) | not represented (supersession only) |

Named timelines (`timeline: narrative | wallclock | chapter | <name>`) let a project declare its own clock — chapter, day, epoch, or custom — via `taodb_maintain(op="timeline_add")`, instead of overloading `time_ns`.

Two defaults follow from treating time as structural:

- **Anchor from evidence, not the system clock.** Recall anchors on the latest narrative-time memory in scope (or an explicit `context_time_ns` / `context_time`); the wall clock is only a fallback when the store has no narrative time, and `anchor_source` says so.
- **Order is causality.** Narrative recall returns results in chronological order by default; `recent_first` is opt-in. Relevance ranking is explicit (`rank=relevance`), never the hidden default.

### Space is the container / scope layer

Space is expressed as **containers** — string tags such as `module:auth`, `人物:桑安歌`, `场景:邯郸酒肆`, `物件:鼓` — with explicit sibling-container expansion and family resolution for `人物:`/`场景:`/`物件:`. v2.0 adds an orthogonal `scope` (user / project / space / visibility) and Team/ACL for team and shared projects over HTTP.

### The body crosses both

Sensory and bodily anchors are the one index that deliberately **crosses** time and space: a texture, a bodily state, an emotional mark can reactivate memories from any chapter, any place, any character. This is the Proustian idea of involuntary memory, implemented as the `senses` index and the `感官:` container projection, with generalized `anchors` (namespaces beyond sensory; e.g. `place`) in v2.0.

## 3. The five layers: 道生天，天生地，地生人，人生物

`src/model.rs` describes the model as a five-layer structure: **道 / 天 / 地 / 人 / 物**. The phrase *道生天，天生地，地生人，人生物* is **taodb's own formulation**, inspired by Daoist cosmology — not a verbatim classical text. It expresses an ordering of dependency in how memory is grounded:

| Layer | Reading | Mechanism | v2.0 status |
|---|---|---|---|
| **道** — the Way | What must not be violated; invariants | Explicit constraints never decay; `tier=always` is the operational form of 道 and requires confirmed authority; budgeted brief keeps always-tier first | Implemented (v2.0: tiers + brief; v1.21: explicit constraint) |
| **天** — Heaven | Time | Four-part time + named timelines; narrative anchor; `chapter_span`; chronological default; `as_of_ns` validity filter | Implemented |
| **地** — Earth | Space / place | Containers and family resolution; `scope`; `group_by`; team spaces / ACL over HTTP | Implemented |
| **人** — the human | Body, emotion, senses | `senses`, `body_state`, `emotional_mark`, `感官:` projection, `taodb_recall(mode=anchor)` / legacy sensory recall; generalized `anchors` | Implemented |
| **物** — things | Object chains and evidence objects | `物件:` containers, `links` (`supersedes`, `refines`, `derived_from`, `contradicts`, `depends_on`, `related`, `superseded_by`), `expand_links`, `mode=links`, provenance, consolidation source links, audit | Implemented |

**The five-dimension recall is the operationalization of the five layers, not the layers themselves.** In the legacy kernel, `dimensions` = `天/地/道/人/物`: 天 = time proximity (weight 3.0), 地 = container overlap (2.0), 道 = effective energy (2.0), 人 = body/emotion (2.0), plus a deterministic lexical text term (0.5). `物` controls candidate expansion through `物件:` containers and has no independent scoring component; v2.0 adds structural `links` and `mode=links` / `expand_links`. The v2 pipeline generalizes this into modes (`narrative`, `constraint`, `anchor`, `recent`, `ids`, `links`, `search`), filters and link expansion.

Why this order (道 → 天 → 地 → 人 → 物)? Because a memory is only meaningful when grounded: an invariant defines what can be true; time orders events; space places them; a body/senses bind them to experience; object chains and evidence make claims traceable. It is a design ordering for choosing defaults, not a metaphysical claim.

## 4. 无为 — the engine does not act for the host

*Wu wei* (non-action) is taodb's boundary discipline. The engine does **not**:

- understand or judge meaning;
- rewrite, merge, summarize or auto-adjudicate conflicting memories;
- capture memories in the background by default;
- promote captured or derived material into truth;
- silently drop, hide or truncate evidence.

What the engine **does** is deterministic bookkeeping: explicit indexing, lifecycle mechanics, budgets, quotas and ACL boundaries — and making every truncation, omission, degradation or refusal visible (`truncated`, `warnings`, `omitted_count`, `omitted_ids`, `degraded_reason`, `crc_mismatch_count`, …).

Consequences in the design:

- **Capture is opt-in** (`capture=true`) and lands in an isolated inbox/quarantine; it never appears in default recall/brief and must be explicitly promoted (`promote`), rejected (`reject`) or expired (`sweep_inbox`).
- **Consolidation is explicit and derived**: a new record with `derived_from` links, excluded from default recall/brief and rollbackable.
- **Hints are hints**: caller-supplied `hints` / `candidate_ids` steer selection but never become truth or a semantic verdict, and do not change the default chronological order.
- **Conflict handling is non-adjudicating**: `possible_duplicates` / `possible_conflicts` are deterministic candidates; the host decides.

无为而无不为: the engine's restraint is what makes its evidence trustworthy. The host LLM remains responsible for deciding what matters.

## 5. 反者道之动 — invalidation and forgetting are part of memory

*Reversal is the movement of the Way.* A memory system that can only add is not a memory; it is a hoard. taodb treats **invalidation as first-class**:

- **Supersession keeps history.** `taodb_invalidate(op=supersede)` keeps the target as history, records a supersession record and links the two (`supersedes` / `superseded_by`); both are excluded from default lists and visible with `include_superseded=true`.
- **Retraction and the forgetting ladder.** `taodb_invalidate(op=retract)` marks `retracted` (content kept); `taodb_forget(mode=…)` walks `archive` → `tombstone` → `purge` (and optional `crypto_shred`), with an append-only audit log and `verify_audit`.
- **Budget and forgetting as 损之又损** ("diminish and diminish"): token budgets, `max_items`, truncation and decay reduce what is *shown* and *how strongly it is weighted*; they do not delete the underlying evidence. Raw evidence is removed only by an explicit purge (or crypto-shred), never as a side effect of ranking, decay or budget.
- **Audit makes reversal visible.** Mutations are recorded in a hash-chained append-only log that can be verified; `invalidate`/`retire` and consolidation rollback are auditable events. The chain detects local edits, deletions, gaps and head mismatches; it is not tamper-proof against rewriting all rows and the meta head (keep an external anchor for stronger guarantees).

Decay is also a form of 反: energy fades with narrative time toward a floor; constraints never decay. Decay changes a *weight*, not the evidence. When the store must truly forget, it does so explicitly and on the record.

## 6. From idea to default — the concrete mapping

| Idea | Concrete mechanism / field / default | v2.0 |
|---|---|---|
| Hippocampus: raw evidence is truth | Original text in `content`; no auto-summary | Implemented |
| Hippocampus: space-time + sensory indices | Time, containers, `senses`, `anchors`; anchor from stored narrative time | Implemented |
| Hippocampus: explicit consolidation | Derived records with `derived_from`, excluded by default, rollbackable | Implemented |
| Hippocampus: forgetting ladder | supersede/retract/archive/tombstone/purge + audit + crypto_shred | Implemented (crypto experimental) |
| 道: invariants | `memory_type=constraint` never decays; `tier=always` requires confirmed authority; brief always-first | Implemented |
| 天: time | Four-part time, named timelines, chronological default, `as_of_ns` | Implemented |
| 地: space | Containers, scope, team/ACL over HTTP | Implemented |
| 人: body/senses | `senses`, body/emotion, sensory index, generalized `anchors` | Implemented |
| 物: things/evidence | Objects, `links`, `expand_links`, provenance, audit | Implemented |
| 无为 | No auto-extract/summarize/adjudicate; capture off by default; derived only; no silent loss | Implemented |
| 反者道之动 | supersede/retract/archive/tombstone/purge + audit; budgets reduce display, not truth | Implemented (crypto experimental) |
| Daemon (single store owner) | UDS daemon + `mcp --socket`; one process owns stores | Implemented |
| Host-side auto-injection (DSH host plugin) | At session creation the DSH host hook injects the brief as untrusted data (snapshot + CLI fallback; silent degradation) | Implemented for DSH (v2.1); other hosts deferred (v2.2+) |

## 7. What this philosophy does not claim

- **Not a cognitive science claim.** The reciprocal decay curve `1 / (1 + dt / 30 narrative days)` is a design choice, not a validated model of human forgetting; 30 days is the half-value point, not an exponential half-life.
- **Not semantic understanding.** The core is deterministic. Lexical overlap is CJK bigrams + ASCII tokens. The optional `hybrid` lane is a hashed n-gram vector, not a semantic embedding, is off by default, and changes no results when off. External embedding providers are deferred to v2.2+.
- **Not automatic context injection for every host.** Constraint tiers and the token-budgeted brief produce a brief and `expand` IDs. Since v2.1 the DSH host plugin injects the brief once at session creation as untrusted data (with explicit untrusted framing; snapshot/CLI fallback; silent degradation). Other hosts still have to call it themselves (skills/instructions/hooks); taodb makes no promise that a constraint is never missed.
- **Not unlimited memory or perfect recall.** Token budgets, `max_items`, top-k limits and truncation are explicit and reported; `truncated` / `omitted_*` are part of the contract.
- **Not a benchmark or SOTA claim.** The repository ships a reproducible synthetic component baseline; it is not a head-to-head comparison with other systems.
- **Not a cryptographic or compliance guarantee.** Crypto-shredding is a self-composed, unaudited, experimental scheme; backups/history pages may retain ciphertext. The audit chain cannot detect a full rewrite of every row plus the meta head without an external anchor.
- **Not a promise about deferred features.** Anything marked *deferred (v2.2+)* is not implemented.

## 8. References

- **EM-LLM** — Fountas, Benfeghoul, Oomerjee, Christopoulou, Lampouras, Bou-Ammar, Wang, *Human-inspired Episodic Memory for Infinite Context LLMs*, arXiv:2407.09450 (2024; ICLR 2025). taodb borrows "temporal adjacency is a first-class cue"; it does **not** implement surprise-based event segmentation (that is left to the LLM).
- **Shadow-Loom** — Wilmot, *Shadow-Loom: Causal Reasoning over Graphical World Models of Narratives*, arXiv:2605.02475 (2026-05). taodb borrows fabula/syuzhet dual time, constraint/narrative separation, and brief → render → audit; the paper's LLM extraction/rendering/audit boundary is **not** implemented by taodb.
- **Proust's involuntary memory** — a literary concept from *In Search of Lost Time*, **not a paper**. taodb borrows the metaphor that a sensory trigger can reactivate memory across time; implemented as the `senses` index.
- **CoALA** — Sumers et al., *Cognitive Architectures for Language Agents*, arXiv:2309.02427 (2023). A modular view of working / episodic / semantic / procedural memory; an inspiration, not a 1:1 data-model mapping.
- **Daoist vocabulary** — 道生天，天生地，地生人，人生物 is taodb's own five-layer formulation (`src/model.rs`), inspired by Daoist cosmology (cf. 《道德经》 "人法地，地法天，天法道，道法自然" and "道生一，一生二，二生三，三生万物"). 无为 and 反者道之动 (《道德经》第四十章) are used as design metaphors for non-interference and the necessity of reversal/invalidation — not as religious or philosophical authority.

---

Back to [Documentation](index.md) · [Concepts](concepts.md) · [Architecture and Boundaries](b-lite.md)
