# Why Not Vector DB? — A Position Paper on Agent Memory

> "Why doesn't taodb use a vector database? Doesn't semantic search beat keyword search?"

This is the question we get most. The short answer: **a vector database answers a different question than the one your agent is usually asking.**

This document explains why, with concrete queries and the design principles that follow. It deliberately avoids presenting unreproducible benchmarks.

> **Status:** v2.0 (schema 2) is the current release. For the design philosophy behind these choices (hippocampus, space-time, the five layers 道生天，天生地，地生人，人生物, 无为, 反者道之动), see [Design Philosophy](en/philosophy.md) / [设计哲学](zh/philosophy.md). The optional `hybrid` lane is a hashed n-gram vector — still lexical, not a semantic embedding, and off by default.

---

## TL;DR

| | Vector DB | taodb |
|---|---|---|
| Indexes by | Semantic similarity (cosine over embeddings) | Four-part time + containers/scope + energy floor + links/invalidation chain + anchors, with lightweight deterministic lexical overlap as an auxiliary feature (optional hashed-ngram hybrid lane, off by default) |
| Answers | "What's textually/semantically similar to X?" | "What happened, where, and when — and what is still valid?" |
| Dependency | Embedding model (external API or local model) | None on the default path (no network, no LLM, no embedding) |
| Best for | RAG over a static knowledge base | Long-running agent workflows across sessions |
| Default output order | Similarity score | Chronological (`order=chronological`; `recent_first` optional) |

The mismatch isn't a flaw in vector DBs — it's that they were designed for a different job. RAG is *information retrieval over a corpus*. Agent memory is *continuity of an evolving record with explicit time, place, and validity*. These are different problems, and taodb is designed for the second one.

Note on evidence: earlier versions of this document included a `pgvector` "0/5 vs 5/5" comparison. **That comparison is withdrawn.** It had no reproducible script or data in this repository, so it should not be cited as a benchmark. The repository now ships a reproducible L2 component baseline (`examples/bench_baseline.rs`, `scripts/bench_baseline.sh`) on a deterministic synthetic corpus, but cross-system head-to-head comparisons and published results against vector databases remain future work. See [B-lite Architecture and Boundaries](en/b-lite.md).

---

## The Query Mismatch

A vector database is the right tool when your query is:

> "Find me passages **similar in meaning** to this passage."

It is the wrong tool when your query is any of these:

> 1. **Temporal**: "What did we decide in the auth module last Tuesday?"
> 2. **Container-scoped**: "Everything we changed in `feature:auth` over the last 30 days."
> 3. **Sequential**: "What happened _after_ we switched to atomic swap?"
> 4. **Constraint-respecting**: "What are the rules of this codebase that I should never violate?"
> 5. **Lifecycle-aware**: "Which of these decisions has been superseded, and by what?"

None of these queries are primarily about similarity. They are about **time, place, validity, and continuity** — the dimensions that define a project's history.

---

## An Illustrative Example

Imagine you have a real coding project. On July 1st, you and your agent make a decision:

> "Fixed the token-rotation race condition by switching from `Mutex<Vec<Token>>` to `AtomicU64` compare-and-swap. The mutex deadlocked under contention."

You memorize this with `energy_floor=0.3` and `containers=["feature:auth", "bug:race-condition"]`. Two weeks pass. A new session starts. The agent gets the prompt:

> "Add refresh-token rotation."

**What the agent needs**: That prior decision, _with its rationale_, so the new implementation doesn't reintroduce the mutex deadlock.

### What a vector-only index tends to return

If the corpus mixes project history with generic documentation, a similarity search for `"token rotation race condition"` can surface passages that are topically close but operationally irrelevant: a tutorial on mutual exclusion in Rust, a Stack Overflow answer about mutex deadlocks, an OAuth RFC section. They _look_ authoritative while saying nothing about what this project already tried and rejected.

This is an illustrative failure mode, **not a measured benchmark result**. Its severity depends on corpus construction, embedding model, chunking, and ranking. A vector DB restricted to clean project history, or combined with metadata filters, may well return the right item.

### What taodb returns

Query: `recall(containers=["feature:auth"], narrative_span_days=14)` → time + container filter over raw memories, returning results in chronological order by default (with a deterministic lexical-overlap feature contributing a scoring term).

1. ✓ _Fixed the token-rotation race condition by switching from `Mutex<Vec<Token>>` to `AtomicU64` compare-and-swap. The mutex deadlocked under contention._
2. (other auth-module memories from the window)

If the decision has since been superseded, it is excluded by default and only appears with `include_superseded=true` — something a pure similarity index has no structural notion of.

The point is not that taodb always wins a recall@5 race. The point is that **the query's constraints (time, place, validity, recency, raw evidence) are first-class structural indices**, not accidental side effects of embedding similarity.

---

## Why Similarity Alone Misleads Agent Memory

Vector search assumes the **content itself is the unit of memory**. In agent memory, the useful unit is an **event or decision** — _something that happened at a time, in a place, with a consequence, and possibly a later supersession_. Similarity over content can obscure all of these:

1. **Time gets lost.** "Last Tuesday's decision" and "this morning's relevant update" should rank differently. Similarity has no notion of when; only the embedding encodes content.
2. **Place gets lost.** `"feature:auth"` is a _container_, not a word. A vector DB has no notion of "this memory is _of_ the auth module" unless you add metadata filtering. taodb treats containers as index keys (with explicit sibling-family expansion).
3. **Causality and validity get lost.** A sequence of events — _we tried X → it failed because Y → we switched to Z_ — is a chain, not a set of similar items. And a rule that was superseded last week is often worse than useless. taodb keeps chronological order by default and tracks supersession structurally.
4. **Evidence gets rewritten.** LLM-extracted/summarized memory systems store derived statements, not the original wording. taodb keeps the raw text as the only source of truth; the host LLM interprets it.

**A retrieval system that loses these dimensions is a poor fit for the job.**

---

## What taodb Indexes

taodb stores each memory as a record with first-class fields:

| Field | Purpose | Example |
|---|---|---|
| `content` (`Memory`) | The raw memory content | "Fixed token rotation race…" |
| `time` (four-part) | When it happened (`occurred`), how it is ordered/presented (`presentation`), when it was written (`recorded`), validity window (`valid`); named `timeline` | chapter 152 / 1_720_000_000_000_000_000 |
| `tags` / `containers`, `scope` | Which projects/modules/threads own it; user/project/space/visibility | `["feature:auth", "bug:race-condition"]` |
| `kind` / `tier` / `energy_floor` | Explicit kind (`constraint`/`decision`/`event`/`fact`/`procedure`/`reference`), constraint tier (`always`/`scoped`/`reference`), retention/priority floor | `kind=constraint, tier=always, floor=0.7` |
| `anchors` (`senses`) | Cross-domain sensory/bodily triggers, exact `ns+key` filters | `[{ns:"sensory", key:"contention"}]` |
| `links` + `status` | Which memory supersedes/refines/contradicts/derives from which, and lifecycle state | `supersedes → 01ARZ…`; `status=superseded` |
| `provenance` / `retention` / `version` | Source, authority, confidence; policy/review date; revision + content hash | `authority=user_confirmed`, `revision=2` |

Recall combines structural filters with a lightweight deterministic lexical overlap feature:

```python
# Find recent work in this container
taodb_recall(containers=["feature:auth"], narrative_span_days=14)   # within_days also accepted

# Token-budgeted rules instead of dumping every constraint
taodb_brief(scope_tags=["feature:auth"], token_budget=1200)

# Find memories triggered by a sensory impression (anchor mode)
taodb_recall(mode="anchor", senses=["contention", "deadlock"])

# Follow links from a seed record
taodb_recall(mode="links", ids=["01ARZ…"], depth=1)

# Find the most recent state, regardless of container
taodb_recall(mode="recent", top_k=1)
```

**taodb does not do semantic understanding, embeddings, or LLM calls on the default path.** It does add a deterministic, lightweight lexical overlap scoring term (CJK bigrams + ASCII word/number tokens) during ranking; it does not expand the candidate set. That feature is not a semantic model, and results are returned in **chronological order by default** (`order=chronological`, "order is causality"). The LLM reads the returned raw evidence and decides what's relevant.

---

## Comparison with Existing Approaches

| System | Index | Recall | LLM in loop? | External dep | Best for |
|---|---|---|---|---|---|
| **pgvector / Qdrant / Chroma** | Embedding | Semantic similarity (+ metadata filters) | No | Embedding model + API (or local model) | RAG over a corpus |
| **Knowledge Graph (Neo4j, RDF)** | Entity + relation | SPARQL / graph walk | No | Schema maintenance | Static structured knowledge |
| **LangChain Memory (buffer/summary)** | Conversation buffer or LLM summary | Whole-buffer or one summary | Yes (summary) | LLM | Short chat sessions |
| **MemGPT / Letta** | Virtual paging over summary | Summary + recent | Yes | LLM + tiered storage | Long single sessions |
| **Mem0 / Zep** | LLM-extracted facts / temporal graph | Extracted facts / hybrid | Yes (extraction) | LLM + DB | Cross-session personal memory |
| **taodb** | Four-part time + containers/scope + energy + links/supersession + anchors (+ deterministic lexical overlap; optional hashed-ngram hybrid off by default) | Structural + lexical auxiliary, chronological by default; tiers/brief; forgetting ladder + audit | **No** | **None (default path)** | Cross-session **project** memory with explicit rules, evidence, and auditable invalidation |

Each row solves a different problem. The mistake is to treat them as mutually exclusive. **RAG is for knowledge; taodb is for evidence-first continuity.** You can use both side by side: taodb for "what did _we_ decide, when, and what is still valid", and a vector DB for "what do the docs say about this concept".

Vendor-reported benchmark numbers for other systems are not reproduced here and should not be treated as independent facts or as head-to-head comparisons.

---

## Design Principles That Follow

Five engineering principles are forced by the position above:

1. **No semantic understanding in the storage layer.** taodb returns raw memories, not interpretations. The agent interprets. A storage layer that "understands" would be a second source of truth, with all the trust and drift problems that entails. A small deterministic lexical feature is part of indexing, not understanding.

2. **No external API dependencies on the default path.** Embeddings require an embedding model, which requires API keys, costs, and network. Agent memory should remain a local function of the project's history by default. The optional `hybrid` lane (v2.0) is a default-off, rebuildable hashed n-gram vector lane — not a semantic model; external embedding/rerank providers are deferred.

3. **Time is a first-class index, not metadata.** Most systems bolt a `timestamp` column onto a similarity index. That gives you ordering, not retrieval. taodb indexes by time directly; recall windows are bounded by time first and anchored on narrative time derived from stored memories (or an explicit anchor).

4. **Container is a first-class index, not a string match.** Containers are not tags. They are the unit of "where this memory lives." A substring match on `"auth"` is not the same as a container match on `"feature:auth"` — the latter excludes `bug:auth`, `sprint:auth-review`, etc. (Family variants with the same prefix are expanded explicitly and visibly.)

5. **Energy floor bounds decay; it does not turn memories into rules.** Memories fade along a `1 / (1 + dt / 30 narrative days)` curve — **30 days is the half-value point**, not an exponential half-life. At 365 days the decay factor is about 7.6%. Constraints are an **explicit type** (`memory_type=constraint` / `kind=constraint`) and never decay; supersession/retraction is how a rule or decision is retired while history is kept, and the forgetting ladder + hash-chained audit keep invalidation visible.

---

## When _Should_ You Use a Vector DB?

Use a vector database when:

- You are building a **RAG pipeline over a static corpus** (manuals, docs, code references).
- The query is **"find passages similar to this passage."**
- The knowledge does not evolve per-session; the corpus is fixed.
- You can afford the embedding cost and latency.

Do **not** use a vector database as the *only* memory layer when:

- You are building **continuity across many sessions** of an evolving project.
- The query is **"what did we decide, when, and why — and is it still true."**
- The memory is **opaque, project-specific, and changes daily**.
- You need **explicit rules that never decay** and **auditable invalidation**.
- You want **zero external dependencies** on the agent's default memory path.

Should taodb add vector search? Not to the Core default. v2.0 ships an optional `hybrid` lane that is hashed n-gram vectors (default off, rebuildable, lexical — not semantic); external embedding providers are deferred. The Core default remains zero-dependency and deterministic. If you need semantic search over your project's corpus, run a vector DB alongside taodb. They serve different purposes, and the design is cleaner when you don't conflate them.

---

## References

- **CoALA** — Sumers et al., *Cognitive Architectures for Language Agents*, arXiv:2309.02427 (2023). Frames memory as a modular system: working / episodic / semantic / procedural.
- **EM-LLM** — Fountas, Benfeghoul, Oomerjee, Christopoulou, Lampouras, Bou-Ammar, Wang, *Human-inspired Episodic Memory for Infinite Context LLMs*, arXiv:2407.09450 (2024; ICLR 2025). Bayesian surprise as an event-boundary detector; two-stage retrieval combining similarity and temporal adjacency. taodb borrows the idea that temporal adjacency matters; automatic event segmentation is not implemented in Core.
- **Shadow-Loom** — Wilmot, *Shadow-Loom: Causal Reasoning over Graphical World Models of Narratives*, arXiv:2605.02475 (**May 2026**). The fabula/syuzhet distinction (events vs presentation) and the constraint brief → render → audit boundary. taodb borrows the constraint/narrative separation and presentation order; the paper's LLM-based extraction/rendering/audit is not a claim about taodb's implementation.
- **Proust's _In Search of Lost Time_** — a **literary concept**, not a paper. Involuntary memory is triggered by sensory impressions (a taste, a texture) more than by active recall. taodb's `senses` index is a software analogue of that metaphor.

---

## FAQ

**Q: Doesn't "search by similarity" beat "filter by metadata"?**
A: For "find similar text," similarity is strong. For "find the decision in this project from this period, and know whether it's still valid," similarity alone is the wrong primary index. They answer different questions. taodb adds a lightweight deterministic lexical overlap feature to structural filters; it does not claim semantic equivalence.

**Q: What if I want both — semantic similarity _and_ time filters?**
A: Run taodb and a vector DB side by side. Use taodb for project continuity and explicit rules, the vector DB for corpus RAG. This is the architecture we recommend. v2.0 ships an optional `hybrid` lane (hashed n-gram vectors, default off, lexical — not semantic); external embedding providers are deferred, not part of the Core default.

**Q: But doesn't keyword / metadata search miss relevant content?**
A: Yes, purely structural/lexical retrieval can miss paraphrases and synonyms — that's a real limitation, not a hidden strength. taodb's answer is (a) explicit containers/time/anchors set by the writing agent, (b) a deterministic lexical auxiliary feature, (c) keeping raw evidence so the host LLM can judge, and (d) a bounded window rather than an exhaustive corpus. Optional semantic providers are how that gap would be closed later, without making the default path depend on them.

**Q: Why not just dump everything into the context window?**
A: At 200K tokens (current frontier), an 8-month project easily exceeds this. Even when it doesn't, attention quality degrades on long contexts. Bounded recall + LLM judgment scales.

**Q: What about embedding-based hybrid retrieval?**
A: We consider it a legitimate **optional** extension, not the Core default: an embedding lane could add candidates while the structural lanes keep time/validity/container guarantees, and results would still be explainable. v2.0 ships only a local hashed n-gram `hybrid` lane (default off; lexical, not semantic); an external embedding provider is deferred and, when it arrives, must be default-off, rebuildable, and versioned by model id.
