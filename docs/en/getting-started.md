# Getting Started

> **30 seconds to give your AI a memory.**
>
> Status: v2.1 (schema 2). See [Design Philosophy](philosophy.md), [Architecture and Boundaries](b-lite.md), and [Migrating to v2.0](migration-v2.md) if you are upgrading from v1.21.

## Prerequisites

- A terminal (macOS or Linux)
- An MCP-compatible LLM agent: Claude Code, Cursor, Windsurf, DeepSeek Harness (DSH), or any MCP client
- No Rust toolchain needed. No API keys. No accounts.

> **You do NOT need to configure any server or API.** After `taodb init`, your agent discovers taodb via `.mcp.json` and communicates over local stdio — zero network, zero tokens.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/taodbhip/taodb/main/install.sh | bash
```

This downloads the prebuilt binary for your platform and installs it to `/usr/local/bin/taodb`.

Verify:

```bash
taodb --version   # → taodb 2.1.0
```

## Initialize Your Project

```bash
cd your-project
taodb init
```

What this creates:

```
your-project/
├── .mcp.json                  # agent auto-discovers taodb (includes the project-instructions opt-in)
├── .taodb/instructions.md     # project behavior guide (project-provided data; loaded only when opted in)
└── taodb-memory/              # where memories live (gitignored)
```

`.mcp.json` tells your agent "hey, there's a taodb MCP server here" and sets `TAODB_TRUST_PROJECT_INSTRUCTIONS=1` in the server environment. `.taodb/instructions.md` tells your agent *how* to use it — what to recall before working, what to memorize after.

**Trust boundary:** the project instructions file is loaded only because `taodb init` added that env var, and it is labelled as low-priority project-provided data. If you clone an untrusted repository, review `.mcp.json` and `.taodb/instructions.md` before starting your agent, or remove the env var / file.

You can customize `.taodb/instructions.md` for your project. It can be committed to git so your team shares the same workflow hints.

## First Session

Restart your agent (Claude Code, Cursor, Windsurf, DSH, etc.). The agent detects taodb via `.mcp.json` and follows the instructions flow:

**Step 1 — Agent checks memory state**

```
Agent calls: taodb_maintain(op="stats")   (legacy alias: taodb_stats)
Result: memory_count = 0
```

**Step 2 — Agent prompts you to import**

```
Agent says: "taodb memory is empty. Import project content?"
You say: yes
```

**Step 3 — Agent reads your files and memorizes key facts**

For each important file, the agent calls `taodb_remember()`:

```json
// Invariants (always-tier constraints) — requires confirmed authority
{
  "text": "Project uses Clean Architecture. Services never access DB directly.",
  "containers": ["architecture", "design-decision"],
  "kind": "constraint", "tier": "always", "memory_type": "constraint",
  "energy_floor": 0.7,
  "provenance": {"source": "user_confirmed", "authority": "user_confirmed"}
}

// Area rule (scoped constraint, default tier)
{
  "text": "Auth middleware runs before rate limiting.",
  "containers": ["module:auth", "rule:ordering"],
  "memory_type": "constraint", "energy_floor": 0.7
}

// Module descriptions / decisions (narrative, high retention priority)
{
  "text": "Auth module handles JWT tokens and OAuth2 flows. Located in src/auth/.",
  "containers": ["module:auth", "tech-stack"], "kind": "fact", "energy_floor": 0.5
}

// Existing chapters / code files (normal decay, time-indexed)
{
  "text": "Chapter 1: Protagonist enters the city, notices guild emblem on gate.",
  "containers": ["chapter", "chapter:1", "scene:city-gate"],
  "energy_floor": 0.0, "time_ns": 1700000000000000000
}
```

The agent passes these arguments to `taodb_remember(...)`. Note the explicit `memory_type`/`kind`: setting `energy_floor: 0.7` on a narrative memory does **not** make it a constraint. `always` tier is reserved for rules with confirmed authority; ordinary area rules default to `scoped`.

**Step 4 — Every session after, recall context**

```
Session start:
  taodb_maintain(op="stats")          → "224 memories, format, audit head, inbox, timelines"
  taodb_brief(scope_tags=["<tags>"])  → always → scoped rules within a token budget
  taodb_recall(containers=["<tags>"], narrative_span_days=30, top_k=10) → recent evidence
  taodb_recall(mode="recent", top_k=1) → last memory by insertion order
  taodb_get(ids=["01J..."])           → inspect a specific record
```

`taodb_brief` reports stale/omitted/truncated items and `expand` IDs, so nothing is silently dropped. `taodb_recall` defaults: `narrative_span_days=30` (0 = unbounded), `top_k=10` (max 100), chronological order, superseded/archived/derived/inbox records excluded. Pass the matching `include_*` flag to view history.

## Customize Agent Behavior

Edit `.taodb/instructions.md`. The template covers session startup, before-work recall, and after-work memorization. Adapt these sections for your workflow. Remember it is only loaded when `TAODB_TRUST_PROJECT_INSTRUCTIONS=1` is present in the MCP env.

Example for a coding project:

```markdown
## Session Startup
1. taodb_maintain(op="stats")
2. If count=0: prompt to import ARCHITECTURE.md, README files, key docs
3. If count>0: taodb_brief(scope_tags=['feature:x']); taodb_recall(mode="recent", top_k=1); taodb_recall(containers=['feature:x'], narrative_span_days=14)

## Before Coding
taodb_recall(containers=['module:x'], narrative_span_days=30)
taodb_recall(query='architecture', min_energy=0.5)

## After Coding
taodb_remember(
  text="key decision or change",
  containers=["affected module"],
  kind="decision",
  energy_floor=0.3 if important else 0.0
)
# For a rule that must never be violated:
# taodb_remember(text="rule text", containers=["architecture"], kind="constraint", tier="always", memory_type="constraint", energy_floor=0.7, provenance={"source":"user_confirmed","authority":"user_confirmed"})
# Invalidate without deleting:
# taodb_invalidate(op="supersede", memory_id="01J...", reason="replaced")
```

## Troubleshooting

**Agent doesn't use taodb tools**
- Check `.mcp.json` is valid JSON
- Check `taodb` is in PATH (`which taodb`)
- Restart the agent

**Agent ignores `.taodb/instructions.md`**
- Make sure `TAODB_TRUST_PROJECT_INSTRUCTIONS=1` is in the MCP server env (the `init` template sets it), then restart the agent.

**"taodb memory is empty" every session**
- Check `taodb-memory/` exists and has files
- Agent may not have permission to read the directory

**macOS Gatekeeper blocks the binary**
```bash
xattr -d com.apple.quarantine /usr/local/bin/taodb
```

---

**Next:** [Concepts](concepts.md) — understand the v2 memory model · [Usage Guide](usage.md) — workflows · [Migrating to v2.0](migration-v2.md).
