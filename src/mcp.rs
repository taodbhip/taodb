//! MCP Server — 多维度时空接口
//!
//! memorize: 接受道/天/地/人/物五维锚点
//! recall:   构建 context_space 从 containers，锚点从数据内部推导
//! recent / stats / forget / decay: 不变

use rmcp::{ErrorData as McpError, RoleServer, ServerHandler, ServiceExt, model::*, service::RequestContext};
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::Arc;

use crate::model::{BodyState, EmotionalMark, Memory, PotentialField, Query, SpatialCoord, TimeStamp, TopoRel};
use crate::store::Store;

fn to_content(s: impl Into<String>) -> Content {
    Annotated::new(
        RawContent::Text(RawTextContent {
            text: s.into(),
            meta: None,
        }),
        None,
    )
}

fn schema(v: Value) -> Arc<Map<String, Value>> {
    Arc::new(v.as_object().unwrap().clone())
}

#[derive(Clone)]
pub struct TaodbMcp {
    store: Arc<Store>,
    user_id: String,
    project_id: String,
    project_instructions: String,
}

impl TaodbMcp {
    pub fn new(data_dir: PathBuf, user_id: String, project_id: String) -> anyhow::Result<Self> {
        let project_path = data_dir
            .join("users")
            .join(&user_id)
            .join("projects")
            .join(&project_id)
            .join("db");
        std::fs::create_dir_all(&project_path)?;
        let store = Store::open(&project_path).map_err(|e| {
            let msg = e.to_string();
            if msg.contains("already open") {
                anyhow::anyhow!(
                    "无法打开 taodb 库：{msg}\n\
                     原因：该库已被另一个 taodb 进程占用（另一个 MCP 会话、HTTP server，或 reindex/decay 等 CLI 命令）。\n\
                     处理：关闭其它 taodb 会话后重试。维护操作请改用 MCP 工具 taodb_reindex / taodb_decay，无需另起进程。\n\
                     库路径：{}",
                    project_path.display()
                )
            } else {
                e
            }
        })?;

        let project_instructions = Self::load_project_instructions();

        eprintln!(
            "[mcp] taodb ready: user={user_id}, project={project_id}, memories={}",
            store.count()
        );
        Ok(Self {
            store: Arc::new(store),
            user_id,
            project_id,
            project_instructions,
        })
    }

    fn load_project_instructions() -> String {
        let path = std::env::current_dir()
            .unwrap_or_default()
            .join(".taodb")
            .join("instructions.md");
        match std::fs::read_to_string(&path) {
            Ok(content) => {
                let trimmed = content.trim();
                if trimmed.is_empty() {
                    String::new()
                } else {
                    eprintln!("[mcp] loaded project instructions from {}", path.display());
                    format!("\n\n── PROJECT INSTRUCTIONS ({}) ──\n\n{}", path.display(), trimmed)
                }
            }
            Err(_) => String::new(),
        }
    }

    fn tools(&self) -> Vec<Tool> {
        vec![
            Tool::new(
                "taodb_stats",
                "Check memory engine state. Call at session START: if count=0, prompt user to import project content. If count>0, read container_distribution to align with existing schema, then proceed to taodb_recent.",
                schema(json!({"type":"object","properties":{}})),
            ),
            Tool::new(
                "taodb_recent",
                "Return N most recent memories by insertion order. Call after taodb_stats to find last position. No time window expansion — pure chronological tail.",
                schema(json!({"type":"object","properties":{"n":{"type":"integer"}}})),
            ),
            Tool::new(
                "taodb_recall",
                "Multi-dimensional spatiotemporal recall. containers=['<spatial tags>'] for spatial filtering (containers are auto-expanded to all sibling variants — '物件:筑' also matches '物件:筑弦'), narrative_span_days=5 for near-current context, min_energy=0.3 for permanent knowledge. dimensions=['天','地','道','人'] (all optional, default ['天','地','道'] when containers are given): listed dimensions get HIGHER scoring weight (天 3.0 / 地 2.0 / 道 2.0 / 人 2.0), unlisted ones drop to default (1.0 / 0.5 / 1.0 / 0.5) — so listing a subset DOWNGRADES the rest, and omitting the parameter entirely is the strongest configuration. '物' is a valid value that expands object-chain candidates but has NO scoring weight of its own; unrecognised values (typos) expand nothing and are reported back in 'unknown_dimensions'. order='chronological' (default, 顺序即因果) | 'recent_first'. Anchor time is derived from narrative-time memories only — wall-clock memories (world docs, legacy supersessions) never pull the anchor. Returns per-memory 'why', 'score', and 'superseded_by', plus 'scoring_breakdown' with the five score components.",
                schema(json!({"type":"object","properties":{
                    "query":{"type":"string"},
                    "containers":{"type":"array","items":{"type":"string"}},
                    "narrative_span_days":{"type":"integer"},
                    "within_days":{"type":"integer","description":"Deprecated alias of narrative_span_days"},
                    "min_energy":{"type":"number"},
                    "top_k":{"type":"integer"},
                    "dimensions":{"type":"array","items":{"type":"string"}},
                    "order":{"type":"string","enum":["chronological","recent_first"]}
                },"required":["query"]})),
            ),
            Tool::new(
                "taodb_memorize",
                "Store a memory with multi-dimensional anchors. Use AFTER completing work. time_ns is auto-derived from containers matching time patterns. containers for spatial tags. energy_floor=0.7 for permanent knowledge, 0.5 for semi-permanent, 0.0 for ordinary context. Optional dimensional anchors: era, relative_time, body_state (JSON), emotional_mark (JSON), potential_field (JSON), topology (JSON). Two structural container prefixes are auto-projected into fields: '感官:<词>' -> senses (activates taodb_recall_sensory), '身体标记:<词>' -> body_state.sensations (activates the '人' axis). Returns warnings and suggestions when key fields are missing.",
                schema(json!({"type":"object","properties":{
                    "text":{"type":"string"},
                    "time_ns":{"type":"integer"},
                    "containers":{"type":"array","items":{"type":"string"}},
                    "energy_floor":{"type":"number"},
                    "era":{"type":"string"},
                    "relative_time":{"type":"string"},
                    "body_state":{"type":"string"},
                    "emotional_mark":{"type":"string"},
                    "potential_field":{"type":"string"},
                    "topology":{"type":"string"},
                    "senses":{"type":"array","items":{"type":"string"}}
                },"required":["text"]})),
            ),
            Tool::new(
                "taodb_forget",
                "Delete a memory by its ULID. Use to remove incorrect or duplicate memories.",
                schema(json!({"type":"object","properties":{"memory_id":{"type":"string"}},"required":["memory_id"]})),
            ),
            Tool::new(
                "taodb_supersede",
                "Invalidate a memory WITHOUT deleting it. Writes a new permanent supersession event referencing the original memory_id + reason. The original memory is preserved as historical record; the supersession event is what tells future recalls 'this was invalidated.' Use when a decision/rule changed but you want the history kept. ADD-only by default — call this explicitly when you want explicit invalidation.",
                schema(json!({"type":"object","properties":{
                    "memory_id":{"type":"string"},
                    "reason":{"type":"string"}
                },"required":["memory_id","reason"]})),
            ),
            Tool::new(
                "taodb_decay",
                "Trigger potential energy decay across all memories using narrative time anchor. Memories below their energy_floor are protected. Run periodically.",
                schema(json!({"type":"object","properties":{}})),
            ),
            Tool::new(
                "taodb_reindex",
                "Backfill structured container prefixes ('感官:' / '身体标记:' / '情绪:') into the field indexes (senses / body_state.sensations / emotion) and rebuild the sense index. Idempotent. (v1.4) Prefer this over the `taodb reindex` CLI while an MCP session is active — the CLI cannot open the database that this session already holds. Run after upgrading, or when taodb_stats reports a 0% field fill.",
                schema(json!({"type":"object","properties":{}})),
            ),
            // ── v2: 三层召回 ──
            Tool::new(
                "taodb_recall_constraints",
                "Recall ALL constraint-layer memories (energy_floor>=0.5). Call at session START to load world rules, character perception frameworks, and object chains into LLM context. These memories never decay — they are the world model. Returns a flat list sorted by energy_floor DESC, plus `total` / `truncated` so silent truncation is visible (v1.2). Supersession records are NOT included (use taodb_recall for those).",
                schema(
                    json!({"type":"object","properties":{"min_floor":{"type":"number"},"top_k":{"type":"integer"}}}),
                ),
            ),
            Tool::new(
                "taodb_recall_sensory",
                "Sensory-triggered recall (Proust: involuntary memory). Input sensory impressions like ['涩','凉','颤'] and TaoDB returns ALL memories sharing those senses — regardless of character, scene, or time. Senses are cross-container, cross-temporal index keys. Note (v1.2): memories written with a '感官:<词>' container are auto-projected into the sense index, so this call also finds them.",
                schema(
                    json!({"type":"object","properties":{"senses":{"type":"array","items":{"type":"string"}},"top_k":{"type":"integer"},"narrative_span_days":{"type":"integer"}},"required":["senses"]}),
                ),
            ),
            Tool::new(
                "taodb_recall_narrative",
                "Narrative-layer recall with structured filters (v1.2, new). Use when you need 'everything about X in this scene / for these characters / involving these objects' rather than a free-form recall. persons/locations/objects are intersected across types and unioned within a type. Constraints are excluded (use taodb_recall_constraints). Returns chronological order.",
                schema(json!({"type":"object","properties":{
                    "persons":{"type":"array","items":{"type":"string"}},
                    "locations":{"type":"array","items":{"type":"string"}},
                    "objects":{"type":"array","items":{"type":"string"}},
                    "narrative_span_days":{"type":"integer"},
                    "top_k":{"type":"integer"},
                    "dimensions":{"type":"array","items":{"type":"string"}}
                }})),
            ),
        ]
    }

    fn s<'a>(args: &'a Map<String, Value>, key: &str) -> &'a str {
        args.get(key).and_then(|v| v.as_str()).unwrap_or("")
    }
    fn n(args: &Map<String, Value>, key: &str, d: usize) -> usize {
        args.get(key).and_then(|v| v.as_u64()).unwrap_or(d as u64) as usize
    }
    fn n_i64(args: &Map<String, Value>, key: &str, d: i64) -> i64 {
        args.get(key).and_then(|v| v.as_i64()).unwrap_or(d)
    }
    fn n_f32(args: &Map<String, Value>, key: &str, d: f32) -> f32 {
        args.get(key).and_then(|v| v.as_f64()).unwrap_or(d as f64) as f32
    }
    fn str_list(args: &Map<String, Value>, key: &str) -> Vec<String> {
        args.get(key)
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default()
    }

    fn dispatch(&self, name: &str, args: Option<Map<String, Value>>) -> CallToolResult {
        let args = args.unwrap_or_default();
        let ok =
            |v: serde_json::Value| CallToolResult::success(vec![to_content(serde_json::to_string_pretty(&v).unwrap())]);
        let err = |m: &str| CallToolResult::error(vec![to_content(m)]);
        match name {
            "taodb_memorize" => {
                let mut mem = Memory::from_text(Self::s(&args, "text"));
                let mut warnings: Vec<String> = Vec::new();
                let mut suggestions: Vec<String> = Vec::new();

                // ── 天: 时间维度 ──
                // v1.2: 同时标记时间来源（precision）—— 只有 narrative 来源参与锚点推导
                if let Some(t) = args.get("time_ns").and_then(|v| v.as_i64()) {
                    mem.time.absolute_ns = t;
                    mem.time.precision = crate::model::PRECISION_NARRATIVE.into();
                } else {
                    // 尝试从 containers 自动推导 time_ns
                    let container_strs: Vec<String> = args
                        .get("containers")
                        .and_then(|v| v.as_array())
                        .map(|cs| cs.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
                        .unwrap_or_default();
                    match self.store.derive_time_ns_from_containers(&container_strs) {
                        Some(derived_ns) => {
                            mem.time.absolute_ns = derived_ns;
                            mem.time.precision = crate::model::PRECISION_NARRATIVE.into();
                            suggestions.push(format!("time_ns 已从 containers 自动推导: {}", derived_ns));
                        }
                        None => {
                            mem.time.precision = crate::model::PRECISION_WALLCLOCK.into();
                            warnings.push(
                                "time_ns 未设置，落墙上时钟（precision=wallclock）。该记忆不参与叙事锚点推导；如有叙事时间请传入 time_ns 或使用 '第N回' 风格容器。".into(),
                            );
                        }
                    }
                }
                if let Some(era) = args.get("era").and_then(|v| v.as_str()) {
                    mem.time.era = era.to_string();
                }
                if let Some(rel) = args.get("relative_time").and_then(|v| v.as_str()) {
                    mem.time.relative = vec![rel.to_string()];
                }

                // ── 地: 空间维度 ──
                if let Some(cs) = args.get("containers").and_then(|v| v.as_array()) {
                    let raw_containers: Vec<String> =
                        cs.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect();
                    // v1.3: 写路径只做**无损纠错**（精确 / 仅大小写差异）。
                    // 前缀族命中不再改写容器 —— v1.2 会取字典序第一个同族名，
                    // 把 `物件:筑` 写成 `物件:两根弦的筑`（语义可能是错的）。
                    // 改为保留原值 + 在响应里提示同族命名，由调用方决定是否统一。
                    let mut normalized = Vec::with_capacity(raw_containers.len());
                    let mut family_hints: Vec<String> = Vec::new();
                    for c in &raw_containers {
                        match self.store.normalize_container_for_write(c) {
                            Some(fixed) => {
                                suggestions.push(format!("container '{c}' 已规范化为 '{fixed}'"));
                                normalized.push(fixed);
                            }
                            None => normalized.push(c.clone()),
                        }
                        let siblings = self.store.sibling_containers(c);
                        if !siblings.is_empty() {
                            let shown: Vec<&str> = siblings.iter().take(3).map(|s| s.as_str()).collect();
                            family_hints.push(format!(
                                "'{c}' 在库中有 {} 个同族命名（{}{}）。已按原值写入，召回时按同族一并命中。",
                                siblings.len(),
                                shown.join("、"),
                                if siblings.len() > shown.len() { "…" } else { "" }
                            ));
                        }
                    }
                    mem.space.containers = normalized;
                    suggestions.extend(family_hints.into_iter().take(3));
                }
                if let Some(topo_json) = args.get("topology").and_then(|v| v.as_str())
                    && let Ok(parsed) = serde_json::from_str::<Vec<TopoRel>>(topo_json)
                {
                    mem.space.topology = parsed;
                }

                // ── 人: 身体/情感维度 ──
                if let Some(body_json) = args.get("body_state").and_then(|v| v.as_str()) {
                    if let Ok(parsed) = serde_json::from_str::<BodyState>(body_json) {
                        mem.bodies = vec![parsed];
                    }
                } else if mem.energy_floor >= 0.3 {
                    // 重要记忆未设 body_state 时提示
                    suggestions.push("建议添加 body_state (JSON) 以激活'人'维度召回".into());
                }
                if let Some(emo_json) = args.get("emotional_mark").and_then(|v| v.as_str())
                    && let Ok(parsed) = serde_json::from_str::<EmotionalMark>(emo_json)
                {
                    mem.emotion = vec![parsed];
                }

                // ── 道: 规则/势场维度 ──
                if let Some(pf_json) = args.get("potential_field").and_then(|v| v.as_str())
                    && let Ok(parsed) = serde_json::from_str::<PotentialField>(pf_json)
                {
                    mem.potential = vec![parsed];
                }

                // ── 能量 ──
                if let Some(f) = args.get("energy_floor").and_then(|v| v.as_f64()) {
                    mem.energy_floor = f as f32;
                }

                // ── v2: 记忆类型 (约束层/叙事层) ──
                if let Some(mt) = args.get("memory_type").and_then(|v| v.as_str()) {
                    mem.memory_type = match mt {
                        "constraint" => crate::model::MemoryType::Constraint,
                        _ => crate::model::MemoryType::Narrative,
                    };
                } else if mem.energy_floor >= 0.5 {
                    mem.memory_type = crate::model::MemoryType::Constraint;
                }
                // ── v2: 叙事呈现顺序 (syuzhet) ──
                if let Some(ci) = args.get("chapter_index").and_then(|v| v.as_str()) {
                    mem.chapter_index = ci.to_string();
                }
                // ── v2: 感官锚点 (Proust: 感官触发召回) ──
                // schema: array of string (LLM 传 ["涩","凉"]), 内部自动构造 SenseAnchor
                if let Some(senses_val) = args.get("senses") {
                    if let Some(arr) = senses_val.as_array() {
                        mem.senses = arr
                            .iter()
                            .filter_map(|v| v.as_str())
                            .map(|s| crate::model::SenseAnchor {
                                kind: "未指定".into(),
                                impression: s.to_string(),
                                intensity: 0.5,
                                source: None,
                            })
                            .collect();
                    } else if let Some(s) = senses_val.as_str() {
                        // 兼容旧格式: JSON 字符串 Vec<SenseAnchor>
                        if let Ok(parsed) = serde_json::from_str::<Vec<crate::model::SenseAnchor>>(s) {
                            mem.senses = parsed;
                        }
                    }
                }

                // ── v1.2: 结构化容器前缀 → 字段投影（v1.3 起含情绪）──
                //
                // 让容器通道（走 `地` 维度）与字段通道（senses → sense_index →
                // recall_sensory；body_state.sensations → `人` 维度）互通。
                // 纯字符串复制，零语义判断；显式传入的字段优先。
                let projection = crate::model::project_structural_containers(&mut mem);
                if projection.senses > 0 {
                    suggestions.push(format!(
                        "{} 个 '{}' 容器已投影为 senses 字段（激活 taodb_recall_sensory）",
                        projection.senses,
                        crate::model::SENSE_CONTAINER_PREFIX
                    ));
                }
                if projection.body > 0 {
                    suggestions.push(format!(
                        "{} 个 '{}' 容器已投影为 body_state.sensations（激活'人'维度）",
                        projection.body,
                        crate::model::BODY_CONTAINER_PREFIX
                    ));
                }
                if projection.emotion > 0 {
                    suggestions.push(format!(
                        "{} 个 '{}' 容器已投影为 emotion 字段（衰减强度 {}）",
                        projection.emotion,
                        crate::model::EMOTION_CONTAINER_PREFIX,
                        crate::model::PROJECTED_EMOTION_INTENSITY
                    ));
                }

                // ── v1.2: 衰减强度兜底提示（v1.3: 情绪容器也算已设）──
                if mem.emotion.is_empty() {
                    warnings.push(format!(
                        "未设 emotional_mark / '{}' 容器：衰减将使用默认强度 {}。设置后可让本条记忆在能量排序中获得真实区分度。",
                        crate::model::EMOTION_CONTAINER_PREFIX,
                        crate::model::DECAY_BASE_DEFAULT
                    ));
                }

                if mem.potential_energy < mem.energy_floor {
                    mem.potential_energy = mem.energy_floor;
                }

                match self.store.put(&mem) {
                    Ok(()) => {
                        let mut resp = json!({
                            "ok": true,
                            "memory_id": mem.id.to_string(),
                            "energy_floor": mem.energy_floor,
                            "time_ns": mem.time.absolute_ns,
                            "time_precision": mem.time.precision,
                            "containers": mem.space.containers,
                            "senses_count": mem.senses.len(),
                            "body_sensations": mem.bodies.first().map(|b| b.sensations.len()).unwrap_or(0),
                        });
                        if !warnings.is_empty() {
                            resp["warnings"] = json!(warnings);
                        }
                        if !suggestions.is_empty() {
                            resp["suggestions"] = json!(suggestions);
                        }
                        ok(resp)
                    }
                    Err(e) => err(&e.to_string()),
                }
            }
            "taodb_recall" => {
                let query_text = Self::s(&args, "query").to_string();
                let containers = Self::str_list(&args, "containers");
                // v1.2: `within_days` 作为 `narrative_span_days` 的兼容别名
                //       （v1.1 的 instructions 模板与部分文档只教了 within_days，
                //        但 MCP schema 只有 narrative_span_days —— 参数被静默忽略）
                let narrative_span_days = args
                    .get("narrative_span_days")
                    .and_then(|v| v.as_i64())
                    .or_else(|| args.get("within_days").and_then(|v| v.as_i64()))
                    .unwrap_or(3650);
                let min_energy = Self::n_f32(&args, "min_energy", 0.0);
                let top_k = Self::n(&args, "top_k", 10);
                let dimensions = Self::str_list(&args, "dimensions");
                let order = crate::model::Order::parse(Self::s(&args, "order"));

                // ── 构建 context_space 从 containers（核心修复） ──
                let context_space = SpatialCoord {
                    containers: containers.clone(),
                    ..Default::default()
                };

                // ── context_time 从数据内部推导（不再用墙上时钟） ──
                let (anchor_ns, anchor_src) = crate::recall::derive_narrative_anchor_ex(&self.store, &containers);
                let context_time = TimeStamp {
                    absolute_ns: anchor_ns,
                    era: "叙事".into(),
                    precision: crate::model::PRECISION_CONTEXT.into(),
                    ..Default::default()
                };

                let query = Query {
                    text: query_text,
                    context_time,
                    context_space,
                    body_state: None,
                };

                let active_dims: Vec<String> = if dimensions.is_empty() {
                    // 默认：有 containers → 天+地+道；无 containers → 天+道
                    if containers.is_empty() {
                        vec!["天".into(), "道".into()]
                    } else {
                        vec!["天".into(), "地".into(), "道".into()]
                    }
                } else {
                    dimensions
                };

                let window = crate::recall::recall_multidimensional_ordered(
                    &self.store,
                    &query,
                    top_k,
                    narrative_span_days,
                    min_energy,
                    &active_dims,
                    order,
                );

                let superseded = self.store.superseded_map();
                let memories: Vec<Value> = window
                    .memories
                    .iter()
                    .map(|m| {
                        let txt: String = m.events.iter().map(|e| e.what.as_str()).collect::<Vec<_>>().join("; ");
                        // 查找对应的评分明细
                        let score_info = window
                            .scoring_breakdown
                            .iter()
                            .find(|s| s.memory_id == m.id.to_string());
                        json!({
                            "id": m.id.to_string(),
                            "text": txt,
                            "time_ns": m.time.absolute_ns,
                            "era": m.time.era,
                            "containers": m.space.containers,
                            "energy": m.potential_energy,
                            "energy_floor": m.energy_floor,
                            "has_body": !m.bodies.is_empty(),
                            "has_emotion": !m.emotion.is_empty(),
                            "has_potential": !m.potential.is_empty(),
                            "score": score_info.map(|s| s.total_score).unwrap_or(0.0),
                            "why": score_info.map(|s| s.why.clone()).unwrap_or_default(),
                            "superseded_by": superseded.get(&m.id.to_string()),
                        })
                    })
                    .collect();

                // v1.12: 未识别的维度值此前静默（空结果无从解释）—— 现在显式回报 + 告警
                let unknown_dims = window.unknown_dimensions.clone();
                let mut resp = json!({
                    "memories": memories,
                    "count": memories.len(),
                    "anchor_ns": anchor_ns,
                    "anchor_source": anchor_src.as_str(),
                    "order": order.as_str(),
                    "days": narrative_span_days,
                    "dimensions_used": active_dims,
                    "unknown_dimensions": unknown_dims,
                    "weighted_dimensions": crate::model::WEIGHTED_DIMENSIONS,
                    "recall_paths": window.recall_paths,
                    "scoring_breakdown": window.scoring_breakdown.iter().map(|s| json!({
                        "memory_id": s.memory_id,
                        "total": s.total_score,
                        "time": s.narrative_proximity,
                        "space": s.container_overlap,
                        "energy": s.energy_score,
                        "body_emotion": s.body_emotion_bonus,
                        "text_match": s.text_match_score,
                        "why": s.why,
                    })).collect::<Vec<Value>>(),
                });
                if !unknown_dims.is_empty() {
                    resp["warning"] = json!(format!(
                        "dimensions 中有 {} 个未识别的值 {:?}。合法值只有 {:?}；这些值不产生任何候选，\
                         且会让其余维度的权重落到默认值。请检查是否拼错，或该维度尚未实现。",
                        unknown_dims.len(),
                        unknown_dims,
                        crate::model::RECALL_DIMENSIONS
                    ));
                }
                ok(resp)
            }
            "taodb_recent" => {
                let n = Self::n(&args, "n", 10);
                let mems = self.store.indexed_recent(n);
                let items: Vec<Value> = mems.iter().map(|m| {
                    let txt: String = m.events.iter().map(|e| e.what.as_str()).collect::<Vec<_>>().join("; ");
                    json!({"id":m.id.to_string(),"time_ns":m.time.absolute_ns,"containers":m.space.containers,"text":txt,"energy":m.potential_energy})
                }).collect();
                ok(json!({"memories":items,"count":items.len()}))
            }
            "taodb_forget" => {
                let id = Self::s(&args, "memory_id");
                if id.is_empty() {
                    err("memory_id is required")
                } else {
                    // v1.4（C3）：forget 返回 Result —— "写入失败"与"不存在"必须区分开
                    match self.store.forget(id) {
                        Ok(true) => ok(json!({"ok":true,"deleted":id})),
                        Ok(false) => err(&format!("memory not found: {id}")),
                        Err(e) => err(&format!("forget failed (memory NOT deleted): {e}")),
                    }
                }
            }
            "taodb_supersede" => {
                let target_id = Self::s(&args, "memory_id");
                let reason = Self::s(&args, "reason");
                if target_id.is_empty() {
                    return err("memory_id is required");
                }
                if reason.is_empty() {
                    return err("reason is required");
                }
                // ── 1. 取出原记忆 (必须存在) ──
                let original = match self.store.get_by_id(target_id) {
                    Some(m) => m,
                    None => return err(&format!("memory not found: {target_id}")),
                };
                // ── 2. 构造 supersession 事件 (不修改原记忆) ──
                let original_text: String = original
                    .events
                    .iter()
                    .map(|e| e.what.as_str())
                    .collect::<Vec<_>>()
                    .join("; ");
                let mut supersession_containers: Vec<String> = vec!["__supersession__".to_string()];
                supersession_containers.extend(original.space.containers.iter().cloned());
                let target_ulid = target_id.parse::<ulid::Ulid>().ok();
                // v1.2: 继承原记忆的叙事时间，不再写墙上时钟。
                //       v1.1 的 Utc::now() + 复制原容器会把该容器的锚点拉到未来
                //       （实测：某 POV 的锚点被拉到第 1001 回，叙事窗口整个失效）。
                let supersession = Memory {
                    id: ulid::Ulid::new(),
                    time: TimeStamp {
                        absolute_ns: original.time.absolute_ns,
                        era: original.time.era.clone(),
                        relative: original.time.relative.clone(),
                        cycle: original.time.cycle.clone(),
                        subjective: original.time.subjective.clone(),
                        precision: original.time.precision.clone(),
                    },
                    space: SpatialCoord {
                        containers: supersession_containers,
                        topology: original.space.topology.clone(),
                        shape: None,
                        orientation: None,
                        geo: None,
                    },
                    events: vec![crate::model::Event {
                        time_offset_ns: 0,
                        what: format!("[SUPERSEDED {}] {} | REASON: {}", target_id, original_text, reason),
                        who: None,
                        to: None,
                        with: None,
                        senses: vec![],
                    }],
                    bodies: vec![],
                    emotion: vec![],
                    potential: vec![],
                    potential_energy: 0.3,
                    energy_floor: 0.3, // v1.2: 失效声明不是世界模型，不进约束层
                    memory_type: crate::model::MemoryType::Supersession,
                    chapter_index: String::new(),
                    senses: vec![],
                };
                // v1.2: 失效关系写入独立索引表（不进 Memory 结构，避免破坏老库反序列化）
                if let Err(e) = self.store.put(&supersession) {
                    return err(&e.to_string());
                }
                if let Some(t) = target_ulid
                    && let Err(e) = self
                        .store
                        .record_supersession(&t.to_string(), &supersession.id.to_string())
                {
                    return err(&e.to_string());
                }
                match Ok::<(), anyhow::Error>(()) {
                    Ok(()) => ok(json!({
                        "ok": true,
                        "supersession_id": supersession.id.to_string(),
                        "supersedes": target_id,
                        "reason": reason,
                        "original_preserved": true,
                        "energy_floor": 0.3,
                        "time_inherited_ns": supersession.time.absolute_ns,
                        "note": "v1.2: 失效关系升级为结构化字段 `supersedes`。原记忆保留为历史；未来召回时被取代的记忆按 SUPERSEDED_DISCOUNT 确定性降权（不再要求 LLM 自行判断）。Supersession 记忆不进约束层，也不参与叙事锚点推导。"
                    })),
                    Err(e) => err(&e.to_string()),
                }
            }
            "taodb_stats" => {
                let count = self.store.count();
                let container_dist: Vec<Value> = self
                    .store
                    .container_distribution()
                    .iter()
                    .map(|c| {
                        json!({
                            "name": c.name,
                            "count": c.count,
                            "latest_time_ns": c.latest_time_ns,
                        })
                    })
                    .collect();
                let time_span = self.store.time_span();
                let time_range = time_span.map(|(min, max)| json!({"min_ns": min, "max_ns": max}));
                let ef_dist: Vec<Value> = self
                    .store
                    .energy_floor_distribution()
                    .iter()
                    .map(|b| {
                        json!({
                            "floor": b.floor,
                            "count": b.count,
                        })
                    })
                    .collect();
                let recent_containers = self.store.recent_containers(10);
                // v1.2: 结构化字段填充率自检 —— 让"某些通道没在用"可见
                let all = self.store.all();
                let total = all.len().max(1);
                let fill = |f: &dyn Fn(&Memory) -> bool| -> String {
                    let n = all.iter().filter(|m| f(m)).count();
                    format!("{}/{} ({}%)", n, all.len(), n * 100 / total)
                };
                let senses_fill = fill(&|m: &Memory| !m.senses.is_empty());
                let body_fill = fill(&|m: &Memory| m.bodies.iter().any(|b| !b.sensations.is_empty()));
                let emotion_fill = fill(&|m: &Memory| !m.emotion.is_empty());
                let wallclock = all
                    .iter()
                    .filter(|m| m.time.precision == crate::model::PRECISION_WALLCLOCK)
                    .count();
                let label = |name: &str, v: &str| format!("{name}: {v}");
                ok(json!({
                    "memory_count": count,
                    "user_id": self.user_id,
                    "project_id": self.project_id,
                    "container_distribution": container_dist,
                    "time_range": time_range,
                    "energy_floor_distribution": ef_dist,
                    "recent_containers": recent_containers,
                    "structured_field_fill": [
                        label("senses", &senses_fill),
                        label("body_state.sensations", &body_fill),
                        label("emotional_mark", &emotion_fill),
                    ],
                    "wallclock_timed_count": wallclock,
                    // v1.4（C2）：只读路径失败时返回空结果，但原因留在这里 —— 若为 null 才表示"真的没有数据"
                    "last_error": self.store.last_error(),
                    // v1.6（A-4）：CRC32 校验失败计数。SECURITY.md 承诺"不静默返回坏数据"，
                    // 本字段是该承诺的可观测面：0 表示库内所有记录完整性校验通过。
                    "crc_mismatch_count": self.store.crc_mismatch_count(),
                    // v1.7（B-2）：因损坏而未加载的记录数。非零即表示库能打开但有数据被跳过。
                    "skipped_records": self.store.skipped_records(),
                    // v1.9（B-3）：启动时检测到的降级原因。非 null 表示库处在异常状态
                    // （当前唯一情形：文件存在但长度为 0 ⇒ 被截断/清空，被 redb 当新库初始化）。
                    "degraded_reason": self.store.degraded_reason(),
                    // v1.10（B-8）：数据格式元信息。
                    // `origin == "inferred-legacy"` 表示该库由 v1.9 及更早写入
                    // （当时没有格式声明），本版已补写 —— 不是异常，是首次升级的必然结果。
                    "format_info": {
                        "format": self.store.format_info().format,
                        "codec": self.store.format_info().codec,
                        "written_by": self.store.format_info().written_by,
                        "origin": self.store.format_info().origin,
                    },
                    "supported_format": crate::model::DATA_FORMAT_VERSION,
                    "db_path": self.store.db_path().display().to_string(),
                    // v1.7（E1）：容量可见性 —— load_all 无上限，至少让规模可见。
                    // v1.11 修正口径：memory_bytes_estimate 现在**含结构开销**（常驻估算，
                    // 边际口径，不含进程基线约 7.3 MB）；bincode_bytes_estimate 是磁盘字节口径。
                    // 两者实测相差约 10×，按常驻值做容量判断才是对的。
                    "memory_bytes_estimate": self.store.memory_bytes_estimate(),
                    "bincode_bytes_estimate": self.store.bincode_bytes_estimate(),
                    "distinct_container_count": self.store.distinct_container_count(),
                    "hint": if !all.is_empty() && all.iter().filter(|m| !m.senses.is_empty()).count() == 0 {
                        "senses 填充率为 0：taodb_recall_sensory 会恒返回空。用 '感官:<词>' 容器或 senses 参数写入（v1.2 起容器会自动投影）。"
                    } else {
                        ""
                    },
                }))
            }
            "taodb_decay" => {
                let anchor_ns = crate::recall::derive_narrative_anchor(&self.store, &[]);
                match self.store.decay_all_narrative(anchor_ns) {
                    Ok(()) => ok(json!({"ok":true,"memory_count":self.store.count(),"anchor_ns":anchor_ns})),
                    Err(e) => err(&e.to_string()),
                }
            }
            "taodb_reindex" => match self.store.backfill_structural_projection() {
                Ok((processed, senses, body, emotion)) => {
                    let all = self.store.all();
                    let senses_filled = all.iter().filter(|m| !m.senses.is_empty()).count();
                    let emotion_filled = all.iter().filter(|m| !m.emotion.is_empty()).count();
                    ok(json!({
                        "ok": true,
                        "scanned": processed,
                        "senses_projected": senses,
                        "body_projected": body,
                        "emotion_projected": emotion,
                        "senses_filled": senses_filled,
                        "emotion_filled": emotion_filled,
                        "memory_count": all.len(),
                        "note": "结构化容器前缀已回填进字段索引（幂等）。如需按叙事时间重算能量，接着调用 taodb_decay。",
                    }))
                }
                Err(e) => err(&e.to_string()),
            },
            // ── v2: 三层召回 ──
            "taodb_recall_constraints" => {
                let req = crate::model::ConstraintRecallRequest {
                    min_floor: Self::n_f32(&args, "min_floor", 0.5),
                    top_k: Self::n(&args, "top_k", 64),
                };
                // v1.2: 返回截断元信息，不再静默丢弃
                let result = crate::recall::recall_constraints_with_meta(&self.store, &req);
                let count = result.memories.len();
                let subset: Vec<serde_json::Value> = result
                    .memories
                    .iter()
                    .map(|m| {
                        json!({
                            "id": m.id.to_string(),
                            "text": m.events.first().map(|e| e.what.as_str()).unwrap_or(""),
                            "energy_floor": m.energy_floor,
                            "memory_type": m.memory_type,
                            "containers": m.space.containers,
                        })
                    })
                    .collect();
                let mut resp = json!({
                    "count": count,
                    "total": result.total,
                    "top_k": result.top_k,
                    "truncated": result.truncated,
                    "memories": subset,
                });
                if result.truncated {
                    resp["warning"] = json!(format!(
                        "约束层共 {} 条，本次返回 {} 条（top_k={}），已有 {} 条被截断。请提高 top_k 或对约束分层分级。",
                        result.total,
                        count,
                        result.top_k,
                        result.total - count
                    ));
                }
                ok(resp)
            }
            "taodb_recall_narrative" => {
                // v1.2: 叙事时空层召回接入 MCP。此前 `recall_narrative` 只在 HTTP
                //       `/v1/recall/narrative` 暴露，MCP 侧拿不到 —— 而它是唯一支持
                //       persons/locations/objects 结构化过滤的入口。
                let req = crate::model::NarrativeRecallRequest {
                    persons: Self::str_list(&args, "persons"),
                    locations: Self::str_list(&args, "locations"),
                    objects: Self::str_list(&args, "objects"),
                    narrative_span_days: Self::n_i64(&args, "narrative_span_days", 30),
                    chapter_span: 0,
                    top_k: Self::n(&args, "top_k", 10),
                    dimensions: Self::str_list(&args, "dimensions"),
                };
                let window = crate::recall::recall_narrative(&self.store, &req);
                let memories: Vec<Value> = window
                    .memories
                    .iter()
                    .map(|m| {
                        json!({
                            "id": m.id.to_string(),
                            "text": m.events.first().map(|e| e.what.as_str()).unwrap_or(""),
                            "time_ns": m.time.absolute_ns,
                            "energy": m.potential_energy,
                            "energy_floor": m.energy_floor,
                            "senses": m.senses.iter().map(|s| s.impression.as_str()).collect::<Vec<_>>(),
                            "containers": m.space.containers,
                        })
                    })
                    .collect();
                ok(json!({
                    "memories": memories,
                    "count": memories.len(),
                    "filter": {
                        "persons": req.persons,
                        "locations": req.locations,
                        "objects": req.objects,
                        "narrative_span_days": req.narrative_span_days,
                    },
                    "recall_paths": window.recall_paths,
                }))
            }
            "taodb_recall_sensory" => {
                let senses: Vec<String> = Self::str_list(&args, "senses");
                if senses.is_empty() {
                    return err("senses required (e.g. [\"涩\",\"凉\",\"颤\"])");
                }
                let req = crate::model::SensoryRecallRequest {
                    senses,
                    top_k: Self::n(&args, "top_k", 10),
                    narrative_span_days: Self::n_i64(&args, "narrative_span_days", 0),
                };
                let memories = crate::recall::recall_sensory(&self.store, &req);
                let count = memories.len();
                let subset: Vec<serde_json::Value> = memories
                    .into_iter()
                    .map(|m| {
                        json!({
                            "id": m.id.to_string(),
                            "text": m.events.first().map(|e| e.what.as_str()).unwrap_or(""),
                            "senses": m.senses.iter().map(|s| s.impression.as_str()).collect::<Vec<_>>(),
                            "containers": m.space.containers,
                        })
                    })
                    .collect();
                ok(json!({"count":count,"memories":subset}))
            }
            _ => err(&format!("unknown tool: {name}")),
        }
    }
}

impl ServerHandler for TaodbMcp {
    fn get_info(&self) -> ServerInfo {
        let caps = ServerCapabilities::builder().enable_tools().build();
        let mut info = InitializeResult::new(caps);
        let mut imp = Implementation::from_build_env();
        imp.name = "taodb".into();
        imp.version = env!("CARGO_PKG_VERSION").into();
        info.server_info = imp;
        let base_instructions = "\
taodb — LLM memory engine. Multi-dimensional spatiotemporal indexing (道/天/地/人/物).\n\
\n\
SESSION STARTUP (every session, before any other tool):\n\
  1. taodb_stats — check memory count AND container_distribution to align with existing schema.\n\
     Read recent_containers to see the project's naming conventions.\n\
  2. If count=0: tell user 'taodb memory is empty. Import project content?'\n\
     → Import priority: permanent rules/specs (energy_floor=0.7) → plans/architecture (0.5) → timeline content (0.0 + time_ns).\n\
  3. If count>0: taodb_recent(n=1) to find last position,\n\
     then taodb_recall(containers=['<current context tags>'], narrative_span_days=5) for recent context,\n\
     then taodb_recall(min_energy=0.3) for permanent knowledge (SEPARATE call).\n\
\n\
BEFORE WORK — two separate recalls:\n\
  taodb_recall(containers=['<spatial tags>'], narrative_span_days=<project_window>, dimensions=['天','地','人'])\n\
  taodb_recall(query='<knowledge topic>', min_energy=0.3, dimensions=['道'])\n\
\n\
AFTER WORK:\n\
  taodb_memorize(text='<key outcome>', containers=['<spatial tags>'], energy_floor=<0.0-0.7>)\n\
  time_ns is AUTO-DERIVED from containers matching time patterns (e.g. '第N回', 'sprint-N', 'day-N').\n\
  For permanent facts (rules, architecture decisions, world-building): energy_floor=0.7.\n\
  For semi-permanent (plans, profiles): energy_floor=0.5.\n\
  For important events: energy_floor=0.3.\n\
  For ordinary context: energy_floor=0.0 (default).\n\
  Add body_state, emotional_mark as JSON to activate '人' dimension for richer recall.\n\
\n\
CONTAINERS: your project's spatial anchors. Use consistent prefixes (e.g. 'feature:', 'module:', '人物:', '场景:').\n\
  The engine fuzzy-matches containers — 'feature:Auth' auto-corrects to 'feature:auth' if that exists.\n\
  Read taodb_stats.recent_containers to stay aligned with the project's naming conventions.\n\
\n\
RECALL returns per-memory 'why' and 'score' fields — read them to understand engine decisions.\n\
MEMORIZE returns 'warnings' and 'suggestions' when key fields are missing — use them to improve.\n\
\n\
DIMENSIONS — two different roles, do not mix them up:\n\
  WEIGHTED (listing one RAISES its score weight; unlisted ones drop to default, so passing a\n\
  subset downgrades everything else — omitting `dimensions` entirely is the strongest form):\n\
    道 — permanent knowledge, rules, principles (weights energy)\n\
    天 — temporal proximity (weights time distance)\n\
    地 — spatial/container overlap (weights container matching)\n\
    人 — body_state + emotional_mark (weights bodily/emotional richness)\n\
  RECALL-ONLY (expands candidates, but has NO score weight of its own):\n\
    物 — object chains, dependencies, artifacts\n\
  Unrecognised values expand nothing and are echoed back in 'unknown_dimensions'.\n\
\n\
ENERGY FLOOR: 0.0=normal | 0.3=important | 0.5=semi-permanent | 0.7=permanent (never fades)\n\
\n\
Your project's .taodb/instructions.md customizes the WHEN and WHAT — follow its domain-specific patterns.";

        info.instructions = Some(format!("{}{}", base_instructions, self.project_instructions));
        info
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        Ok(self.dispatch(&request.name, request.arguments))
    }
    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult {
            tools: self.tools(),
            next_cursor: None,
            meta: None,
        })
    }
}

pub async fn run(data_dir: PathBuf) -> anyhow::Result<()> {
    let user_id = std::env::var("TAODB_USER").unwrap_or_else(|_| "default".to_string());
    let project_id = std::env::var("TAODB_PROJECT").unwrap_or_else(|_| "default".to_string());
    let server = TaodbMcp::new(data_dir, user_id, project_id)?;
    let running = server
        .serve(rmcp::transport::io::stdio())
        .await
        .map_err(|e| anyhow::anyhow!("mcp: {e}"))?;
    running.waiting().await.map_err(|e| anyhow::anyhow!("mcp: {e}"))?;
    Ok(())
}
