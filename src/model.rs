//! taodb 道家版核心数据模型
//!
//! 5 层结构（道/天/地/人/物）
//! 道生天，天生地，地生人，人生物。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Memory {
    pub id: ulid::Ulid,
    pub time: TimeStamp,
    pub space: SpatialCoord,
    pub events: Vec<Event>,
    pub bodies: Vec<BodyState>,
    pub emotion: Vec<EmotionalMark>,
    pub potential: Vec<PotentialField>,
    pub potential_energy: f32,
    /// 永久记忆下限 (0.0=正常衰减, 0.5=永久不会降到0.5以下)
    pub energy_floor: f32,
    /// 记忆类型: Constraint(约束/规则) | Narrative(叙事事件) | Supersession(失效声明)
    #[serde(default)]
    pub memory_type: MemoryType,
    /// 叙事呈现顺序索引 (syuzhet): "卷二/第152回" (仅 Narrative)
    #[serde(default)]
    pub chapter_index: String,
    /// 从叙事中提取的感官锚点 (Proust: 感官触发召回)
    #[serde(default)]
    pub senses: Vec<SenseAnchor>,
}
// 注：v1.2 的失效指向（supersedes / superseded_by）**不放在 Memory 结构里** ——
// bincode 是位置编码的，给 Memory 增字段会让既有 v1.1 数据库无法反序列化。
// 失效关系改由独立索引表维护（`Store::superseded_map`），零迁移、零兼容风险。

/// 记忆类型 (v1.2 起三层)
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub enum MemoryType {
    /// 约束层: 世界规则、角色感知框架、物件链 —— 永不衰减，永远在上下文
    #[serde(rename = "constraint")]
    Constraint,
    /// 叙事层: 章回事件、感官描写 —— 随时间/叙事距离衰减
    #[serde(rename = "narrative")]
    #[default]
    Narrative,
    /// 失效层 (v1.2): supersession 声明 —— 不进约束层，只用于给被取代的记忆降权
    #[serde(rename = "supersession")]
    Supersession,
}

impl MemoryType {
    /// Parse the explicit memory type accepted by MCP/HTTP inputs.
    /// Supersession is engine-internal and cannot be written directly.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "constraint" => Some(MemoryType::Constraint),
            "narrative" => Some(MemoryType::Narrative),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            MemoryType::Constraint => "constraint",
            MemoryType::Narrative => "narrative",
            MemoryType::Supersession => "supersession",
        }
    }
}

/// Hard limits shared by the MCP/HTTP adapters and the domain layer.
pub const MAX_TOP_K: usize = 100;
pub const MAX_RECENT: usize = 100;
/// 约束层可返回更多条目（默认 64），上限 256。
pub const MAX_CONSTRAINT_TOP_K: usize = 256;
pub const MAX_NARRATIVE_SPAN_DAYS: i64 = 36_500;
pub const MAX_TEXT_BYTES: usize = 64 * 1024;
pub const MAX_CONTAINERS: usize = 64;
pub const MAX_SENSES: usize = 64;

// ── 数据格式版本化 (v1.10 · B-8) ──
//
// 背景：`Memory` 由 bincode 位置编码序列化 —— **字节流里既没有字段名，
// 也没有长度或类型校验**。实测（`examples/codec_probe.rs`，可复现）：
//
//   ① 枚举按 **u32 变体索引**编码（Constraint=0 / Narrative=1 / Supersession=2），
//      `#[serde(rename)]` 对 bincode 完全无效；
//   ② 尾部追加 8 字节 → **解析成功**（多余字节被静默忽略）；
//   ③ 20 个偏移的中间插入 → 19 报错 / **1 例静默通过**；
//   ④ 「枚举中间插入变体」→ 索引 1 从 `Narrative` 变成 `Injected`，**零报错**。
//
// 结论：**不能寄望于反序列化失败来发现版本不兼容**。格式必须被主动声明。

/// 数据格式版本 —— 与 crate 版本（`CARGO_PKG_VERSION`）**无关**。
///
/// 只要下列任一项变化，本值必须递增：
///   · `Memory` 或任何参与序列化的结构的字段增删 / 类型变化 / 顺序调整
///   · `MemoryType` 等参与序列化的枚举的变体增删 / 重排
///   · 编码方式（bincode 配置、`encode_with_crc` 的包装格式）变化
///
/// 版本语义（v2.0 起）：
///   · 库内版本 == 本值 → 正常（v2 JSON envelope）
///   · 库内版本 >  本值 → **拒绝打开**（库由更新的 taodb 写入）
///   · 库内版本 == 1  → 旧 v1 库：自动备份（taodb.redb.v1.bak）后迁移到 records（v2），保留旧 memories 表
///   · 库内版本 == 0 或无法解析 → **拒绝打开**
pub const DATA_FORMAT_VERSION: u32 = 2;

/// 旧 v1（bincode）格式版本与编码标识，仅用于 v1→v2 迁移校验。
pub const LEGACY_DATA_FORMAT_VERSION: u32 = 1;
pub const LEGACY_CODEC_ID: &str = "bincode-1.3-fixint+crc32";

/// 编码标识。bincode 的位置编码方式一旦改变（例如换成 varint / 带字段名），
/// 本值必须变 —— 否则同一个 `DATA_FORMAT_VERSION` 下会存在两种字节布局。
pub const CODEC_ID: &str = "json-envelope-v2+crc32";

/// 枚举布局指纹。
///
/// ⚠️ **修改 `MemoryType`（或其它参与序列化的枚举）时必须同步更新本常量** ——
/// 这是防漂移的硬编码点。Rust 没有运行期反射，无法自动枚举变体的索引，
/// 因此这里用显式声明换取可校验性。
///
/// 格式：`变体名=索引`，以 `|` 分隔。索引即 bincode 写入的 u32 值。
pub const ENUM_LAYOUT: &str = "Constraint=0|Narrative=1|Supersession=2";

/// 库内记录的枚举布局是否与当前代码兼容。
///
/// 规则：`recorded` 中的**每一对** `名=索引`，都必须在 `current` 中存在且索引相同。
///
/// - **允许**末尾追加变体：老数据的索引含义不变，老库仍能被正确读取
/// - **拒绝**中间插入或重排：老数据的索引会静默指向别的变体
///   （`codec_probe` ⑨ 实测：`Narrative`(1) 被读成 `Injected`，零报错）
/// - **拒绝**删除或改名：老数据里的该索引变成非法或含义不明
///
/// 纯字符串比对，不做任何语义推断。
pub fn enum_layout_is_compatible(recorded: &str, current: &str) -> Result<(), String> {
    fn parse(s: &str) -> Vec<(String, u32)> {
        s.split('|')
            .filter_map(|kv| {
                let (name, idx) = kv.split_once('=')?;
                let name = name.trim();
                if name.is_empty() {
                    return None;
                }
                Some((name.to_string(), idx.trim().parse::<u32>().ok()?))
            })
            .collect()
    }

    let rec = parse(recorded);
    if rec.is_empty() {
        return Err("库内记录的枚举布局为空或无法解析".to_string());
    }
    let cur = parse(current);
    if cur.is_empty() {
        return Err("当前代码的枚举布局常量为空 —— 这本身是缺陷".to_string());
    }

    for (name, idx) in &rec {
        match cur.iter().find(|(n, _)| n == name) {
            None => {
                return Err(format!("变体 `{name}` 在当前代码中已不存在（被删除或改名）"));
            }
            Some((_, now)) if now != idx => {
                return Err(format!(
                    "变体 `{name}` 的索引已变：库内记录为 {idx}，当前代码为 {now}。\
                     中间插入或重排会让老数据的索引静默指向别的变体。"
                ));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

// ── 时间来源标记 (v1.2) ──
//
// `TimeStamp.precision` 从自由文本升级为「时间来源」标记。
// 只有 `narrative` 来源的记忆参与叙事锚点推导 —— 这阻止了墙上时钟
// （如 world_doc 导入、supersede 事件）把锚点拉到故事时间线之外。

/// 由 `第N回` 风格容器推导，或调用方显式传入 time_ns。
pub const PRECISION_NARRATIVE: &str = "narrative";
/// 未提供叙事时间，落墙上时钟。不参与锚点推导。
pub const PRECISION_WALLCLOCK: &str = "wallclock";
/// 召回时构造的查询时间戳（不落盘）。
pub const PRECISION_CONTEXT: &str = "context";

/// 判定该时间戳是否可作为叙事锚点候选。
/// 兼容 v1.1 及更早的取值（`秒` / `second` / `回` / `年`）—— 它们一律视为叙事来源，
/// 唯一被排除的是显式的 [`PRECISION_WALLCLOCK`]。
pub fn is_narrative_time(precision: &str) -> bool {
    precision != PRECISION_WALLCLOCK && precision != PRECISION_CONTEXT
}

/// 衰减强度兜底值 (v1.2)
///
/// v1.1 及更早：衰减强度**唯一**来源是 `emotion[].intensity`，为空则公式恒等于 0，
/// 且无任何告警 —— 记忆衰减静默失效。v1.2 起改用本常量兜底。
pub const DECAY_BASE_DEFAULT: f32 = 0.5;

/// 计算一条记忆的衰减强度：情绪强度优先，缺失时落 [`DECAY_BASE_DEFAULT`]。
/// 设置 `TAODB_DECAY_LEGACY=1` 可恢复 v1.1 行为（缺失即 0）。
pub fn decay_intensity(memory: &Memory) -> f32 {
    let emotional = memory.emotion.iter().map(|e| e.intensity).fold(0.0_f32, f32::max);
    if std::env::var("TAODB_DECAY_LEGACY").is_ok() {
        return emotional;
    }
    if emotional > 0.0 { emotional } else { DECAY_BASE_DEFAULT }
}

/// 感官锚点 (Proust 无意记忆: 感官触发比主动检索更强)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SenseAnchor {
    /// 感官类型: 触觉/视觉/听觉/嗅觉/味觉/温度/动作
    pub kind: String,
    /// 具体感觉: 涩/凉/重/颤/跳/酸/紧/滑/糙
    pub impression: String,
    /// 强度 0.0-1.0
    pub intensity: f32,
    /// 感觉来源的物件或身体部位
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TimeStamp {
    pub absolute_ns: i64,
    pub era: String,
    pub relative: Vec<String>,
    pub cycle: Option<String>,
    pub subjective: Option<String>,
    pub precision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SpatialCoord {
    pub containers: Vec<String>,
    pub topology: Vec<TopoRel>,
    pub shape: Option<String>,
    pub orientation: Option<String>,
    pub geo: Option<(f64, f64)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopoRel {
    #[serde(default)]
    pub direction: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub distance: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub time_offset_ns: i64,
    pub what: String,
    pub who: Option<String>,
    pub to: Option<String>,
    pub with: Option<String>,
    pub senses: Vec<SenseFrame>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SenseFrame {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub impression: String,
    #[serde(default)]
    pub intensity: f32,
}

// v1.3: 这些结构由**调用方手写 JSON**（`body_state` / `emotional_mark` /
// `potential_field` / `topology` 参数）。此前所有字段都是必填，而没人会写
// `time_offset_ns` / `actions` 之类的内部字段 —— 于是 `serde_json::from_str` 失败，
// 调用点用 `if let Ok(..)` 静默跳过，字段永远是空的。
// （这正是"真实语料中 emotional_mark / body_state 全空"的另一半原因。）
// `#[serde(default)]` 让缺省字段落 Default；对 bincode 存储无影响（位置编码，字段恒全）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BodyState {
    #[serde(default)]
    pub time_offset_ns: i64,
    #[serde(default)]
    pub posture: Option<String>,
    #[serde(default)]
    pub sensations: Vec<String>,
    #[serde(default)]
    pub actions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmotionalMark {
    #[serde(default)]
    pub time_offset_ns: i64,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub intensity: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PotentialField {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub direction: [f32; 3],
    #[serde(default)]
    pub strength: f32,
    #[serde(default)]
    pub scope: String,
}

/// 衰减计算：使用叙事锚点时间而非墙上时钟
///
/// `anchor_ns` — 叙事上下文的"现在"（最新匹配记忆的时间）
/// `time_ns` — 被评估记忆的时间
/// 半衰期 30 叙事日，衰减到 energy_floor 为止
pub fn potential_energy_narrative(anchor_ns: i64, time_ns: i64, intensity: f32, association: f32) -> f32 {
    // i128 avoids overflow for extreme (malicious/legacy) timestamps.
    let dt_seconds = (anchor_ns as i128 - time_ns as i128).abs() as f64 / 1e9;
    let half_life = 30.0 * 24.0 * 3600.0; // 30 叙事日半衰
    let decay = 1.0 / (1.0 + dt_seconds / half_life);
    intensity * association * decay as f32
}

/// 旧版墙上时钟衰减（保留兼容）
pub fn potential_energy(time_ns: i64, intensity: f32, association: f32) -> f32 {
    let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    potential_energy_narrative(now, time_ns, intensity, association)
}

/// 以叙事锚点执行衰减
pub fn decay_narrative(memory: &mut Memory, anchor_ns: i64) {
    memory.potential_energy =
        potential_energy_narrative(anchor_ns, memory.time.absolute_ns, decay_intensity(memory), 1.0);
    // floor 保护
    if memory.potential_energy < memory.energy_floor {
        memory.potential_energy = memory.energy_floor;
    }
}

pub fn decay(memory: &mut Memory) {
    memory.potential_energy = potential_energy(memory.time.absolute_ns, decay_intensity(memory), 1.0);
}

/// 召回请求 — LLM 驱动（旧版兼容，内部路由到三层召回）
///
/// `containers` — 空间过滤锚点 (人物:桑安歌, 场景:邯郸酒肆, …)
/// `narrative_span_days` — 沿叙事时间轴前后展开的天数
/// `dimensions` — 激活的展开维度 (天/地/人/物/道)，空 = 全部
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecallRequest {
    pub query_text: String,       // LLM 意图描述（用于返回后的语义理解）
    pub containers: Vec<String>,  // 空间过滤
    pub narrative_span_days: i64, // 叙事时间窗口（天）
    pub min_energy: f32,          // 高能记忆阈值
    pub top_k: usize,             // 返回上限
    pub dimensions: Vec<String>,  // 激活维度: "天"/"地"/"人"/"物"/"道"
}

impl Default for RecallRequest {
    fn default() -> Self {
        Self {
            query_text: String::new(),
            containers: vec![],
            narrative_span_days: 30,
            min_energy: 0.0,
            top_k: 10,
            dimensions: vec![],
        }
    }
}

/// 约束层召回 — 返回所有 energy_floor >= min_floor 的记忆
/// 用于会话启动时自动注入 LLM 系统提示词 (Shadow-Loom: WorldModel constraints)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConstraintRecallRequest {
    pub min_floor: f32, // 能量下限，默认 0.5
    pub top_k: usize,   // 返回上限
}

impl Default for ConstraintRecallRequest {
    fn default() -> Self {
        Self {
            min_floor: 0.5,
            top_k: 64,
        }
    }
}

/// 感官触发召回 — 用感官锚点触发共享记忆 (Proust: involuntary memory)
/// 不依赖关键词，不依赖人物/场景标签
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SensoryRecallRequest {
    pub senses: Vec<String>,      // 感官锚点: ["涩","凉","颤","跳"]
    pub top_k: usize,             // 返回上限
    pub narrative_span_days: i64, // 时间窗 (0 = 不限)
}

impl Default for SensoryRecallRequest {
    fn default() -> Self {
        Self {
            senses: vec![],
            top_k: 10,
            narrative_span_days: 0,
        }
    }
}

/// 叙事时空召回 — 多维并行 (天/地/人/物)
/// 不含约束层记忆 (约束层由 recall_constraints 单独返回)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NarrativeRecallRequest {
    pub persons: Vec<String>,     // 人物过滤
    pub locations: Vec<String>,   // 空间过滤
    pub objects: Vec<String>,     // 物件链
    pub narrative_span_days: i64, // fabula 时间窗
    pub chapter_span: usize,      // syuzhet 叙事窗 (前N回, 0=不限)
    pub top_k: usize,             // 返回上限
    pub dimensions: Vec<String>,  // 激活维度: "天"/"地"/"人"/"物"
}

impl Default for NarrativeRecallRequest {
    fn default() -> Self {
        Self {
            persons: vec![],
            locations: vec![],
            objects: vec![],
            narrative_span_days: 30,
            chapter_span: 0,
            top_k: 10,
            dimensions: vec![],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Query {
    pub text: String,
    pub context_time: TimeStamp,
    pub context_space: SpatialCoord,
    pub body_state: Option<BodyState>,
}

/// 召回结果的返回顺序 (v1.2)
///
/// 排序键是**时间**，不是相关性 —— 由调用者选择方向。
/// v1.1 及更早的返回顺序取自 `HashSet` 迭代，是不可复现的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Order {
    /// 按叙事时间升序（默认）—— 顺序即因果
    #[default]
    #[serde(rename = "chronological")]
    Chronological,
    /// 按叙事时间降序 —— 最近优先
    #[serde(rename = "recent_first")]
    RecentFirst,
}

impl Order {
    pub fn parse(s: &str) -> Self {
        match s {
            "recent_first" | "recent" | "desc" => Order::RecentFirst,
            _ => Order::Chronological,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Order::Chronological => "chronological",
            Order::RecentFirst => "recent_first",
        }
    }
}

/// 约束层召回结果（带截断元信息）— v1.2
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConstraintRecallResult {
    pub memories: Vec<Memory>,
    /// 库内满足 min_floor 的约束层总数
    pub total: usize,
    /// 本次 top_k 上限
    pub top_k: usize,
    /// 是否发生截断（total > memories.len()）
    pub truncated: bool,
}

/// v1.12: 合法的**召回维度** —— 能沿该维度展开候选记忆。
///
/// 注意与 [`WEIGHTED_DIMENSIONS`] 的区别：`dimensions` 参数接受这 5 个值，
/// 但只有 4 个维度拥有独立的打分权重。「物」能展开物件链候选，
/// **却没有对应的打分分量** —— 传 `dimensions=["物"]` 不会让物件记忆获得加权，
/// 只会让其余维度的权重落到默认值。
pub const RECALL_DIMENSIONS: [&str; 5] = ["天", "地", "道", "人", "物"];

/// v1.12: 拥有**打分权重**的维度。
///
/// v1.21 起权重**固定**（天 3.0 / 地 2.0 / 道 2.0 / 人 2.0 / 文本 0.5），
/// `dimensions` 只控制候选展开，传入子集不再降低未列出维度的权重。
pub const WEIGHTED_DIMENSIONS: [&str; 4] = ["天", "地", "道", "人"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecallWindow {
    pub memories: Vec<Memory>,
    pub time_range: Option<(TimeStamp, TimeStamp)>,
    pub space_scope: Option<Vec<String>>,
    pub field_density: f32,
    pub emergent_associations: Vec<String>,
    /// 召回路径说明（LLM 可视化）
    pub recall_paths: Vec<String>,
    /// 每条记忆的评分明细（LLM 理解为何返回这些）
    pub scoring_breakdown: Vec<MemoryScore>,
    /// v1.12: `dimensions` 里未识别的值（合法值见 [`RECALL_DIMENSIONS`]）。
    ///
    /// 非空 = 调用方传了拼错或未实现的维度名。这些值**不产生任何候选**，
    /// 并且因为"未被列入"会让其他维度的权重落到默认值 —— 此前这是静默的，
    /// 调用方只会看到空结果而不知原因。
    #[serde(default)]
    pub unknown_dimensions: Vec<String>,
    /// v1.21: 本次打分/时间窗实际使用的锚点（纳秒）。无锚点时 0。
    #[serde(default)]
    pub anchor_ns: i64,
    /// v1.21: 锚点来源（`narrative` / `global` / `context_time` / `wall_clock` / `none`）。
    #[serde(default)]
    pub anchor_source: String,
}

/// 单条记忆的多维评分明细（LLM 可视化召回原因）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryScore {
    pub memory_id: String,
    pub total_score: f32,
    pub narrative_proximity: f32, // 天: 时间距离分
    pub container_overlap: f32,   // 地: 空间重合分
    pub energy_score: f32,        // 道: 能量分
    pub body_emotion_bonus: f32,  // 人: 身体/情感丰富度
    pub text_match_score: f32,    // query 文本匹配分
    pub why: String,              // LLM 可读的召回原因
}

/// 容器统计（LLM schema 感知）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContainerStats {
    pub name: String,
    pub count: usize,
    pub latest_time_ns: i64,
}

/// 扩展统计信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtendedStats {
    pub memory_count: usize,
    pub user_id: String,
    pub project_id: String,
    pub container_distribution: Vec<ContainerStats>,
    pub time_range_ns: Option<(i64, i64)>,
    pub energy_floor_distribution: Vec<EnergyFloorBucket>,
    pub recent_containers: Vec<String>, // 最近 10 条记忆使用的 containers
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnergyFloorBucket {
    pub floor: f32,
    pub count: usize,
}

impl Memory {
    /// 从一段纯文本快速构造 Memory（用于离线 / 不调 LLM 的场景）
    pub fn from_text(text: &str) -> Self {
        let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
        Self {
            id: ulid::Ulid::new(),
            time: TimeStamp {
                absolute_ns: now,
                era: "present".into(),
                relative: vec![],
                cycle: None,
                subjective: None,
                precision: "second".into(),
            },
            space: SpatialCoord::default(),
            events: vec![Event {
                time_offset_ns: 0,
                what: text.to_string(),
                who: None,
                to: None,
                with: None,
                senses: vec![],
            }],
            bodies: vec![],
            emotion: vec![],
            potential: vec![],
            potential_energy: 0.0,
            energy_floor: 0.0,
            memory_type: MemoryType::Narrative,
            chapter_index: String::new(),
            senses: vec![],
        }
    }

    /// 是否为约束层记忆。
    ///
    /// B-lite v1.21: only the explicit kind decides. energy_floor is a
    /// retention/priority axis and must NOT silently turn a narrative memory
    /// into a never-decaying constraint. Legacy databases created before
    /// v1.21 may still contain memories whose type was auto-promoted; those
    /// already carry MemoryType::Constraint in storage and keep working.
    pub fn is_constraint(&self) -> bool {
        self.memory_type == MemoryType::Constraint
    }

    /// 是否为失效声明 (v1.2)
    pub fn is_supersession(&self) -> bool {
        self.memory_type == MemoryType::Supersession || self.space.containers.iter().any(|c| c == "__supersession__")
    }

    /// 是否带叙事位置标记（`第N回` 风格容器）。v1.2 锚点推导用。
    pub fn has_narrative_marker(&self) -> bool {
        self.space.containers.iter().any(|c| parse_chapter_number(c).is_some())
    }

    /// Chapter number for syuzhet filtering: prefer explicit chapter_index,
    /// then fall back to a 第N回 container.
    pub fn chapter_number(&self) -> Option<i64> {
        if !self.chapter_index.is_empty()
            && let Some(n) = parse_chapter_number(&self.chapter_index)
        {
            return Some(n);
        }
        self.space.containers.iter().find_map(|c| parse_chapter_number(c))
    }

    /// 是否可作为叙事锚点候选 (v1.2)
    ///
    /// 三条排除规则，全部是结构判定，不涉及语义：
    /// 1. 显式标记为墙上时钟的记忆
    /// 2. 失效声明（它继承原记忆的时间，不自行定义位置）
    /// 3. 无叙事位置标记的约束层记忆（world_doc / 卷规划 / 感知框架）
    pub fn anchors_narrative_time(&self) -> bool {
        is_narrative_time(&self.time.precision)
            && !self.is_supersession()
            && (!self.is_constraint() || self.has_narrative_marker())
    }
}

/// 从 container 字符串解析章回编号
/// 匹配 "第148回"、"第148回_无声张嘴" 等模式
pub fn parse_chapter_number(s: &str) -> Option<i64> {
    let after_di = s.find('第')?;
    let num_start = after_di + '第'.len_utf8();
    let rest = &s[num_start..];
    let num_end = rest.find(|c: char| !c.is_ascii_digit())?;
    let n: i64 = rest[..num_end].parse().ok()?;
    let after_num = &rest[num_end..];
    if after_num.starts_with('回') { Some(n) } else { None }
}

// ── 结构化容器前缀投影 (v1.2) ──
//
// 引擎同时提供两套感官/身体机制：
//   容器通道：`感官:凉` / `身体标记:虎口茧` —— 走 `地` 维度，靠容器重叠召回
//   字段通道：`senses` → sense_index → `recall_sensory`；
//             `body_state.sensations` → `人` 维度
//
// v1.1 及更早二者互不相通：权威用法只写容器，于是 sense_index 永远为空、
// `recall_sensory` 恒返回 0、`人` 维度恒 0 命中。
//
// 投影是**纯字符串复制**：容器名本身已经是 LLM 在写入时做出的显式声明，
// 这里只把它复制到另一个索引，不做任何语义判断。

/// 感官容器前缀。`感官:凉` → `senses` 字段 + sense_index
pub const SENSE_CONTAINER_PREFIX: &str = "感官:";
/// 身体标记容器前缀。`身体标记:虎口茧` → `body_state.sensations`
pub const BODY_CONTAINER_PREFIX: &str = "身体标记:";
/// 情绪容器前缀。`情绪:哑` → `emotion` 字段（记忆衰减强度的来源）
pub const EMOTION_CONTAINER_PREFIX: &str = "情绪:";

/// 由 `情绪:` 容器投影出的情绪标注强度（v1.3）。
///
/// 容器名只携带标签、不携带数值，这里的默认值只保证"衰减强度不再恒等于兜底值"。
/// 需要精细区分时显式传 `emotional_mark`（JSON，含 intensity）——显式优先。
pub const PROJECTED_EMOTION_INTENSITY: f32 = 0.6;

/// 投影结果计数
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProjectionStats {
    pub senses: usize,
    pub body: usize,
    pub emotion: usize,
}

impl ProjectionStats {
    pub fn total(self) -> usize {
        self.senses + self.body + self.emotion
    }
}

/// 把结构化容器前缀投影到对应字段。显式传入的 `senses` / `body_state` 优先，
/// 投影只补齐缺失项（按值去重）。
pub fn project_structural_containers(mem: &mut Memory) -> ProjectionStats {
    let mut stats = ProjectionStats::default();
    for c in &mem.space.containers {
        if let Some(v) = c.strip_prefix(SENSE_CONTAINER_PREFIX) {
            let v = v.trim();
            if !v.is_empty() && !mem.senses.iter().any(|s| s.impression == v) {
                mem.senses.push(SenseAnchor {
                    kind: "容器投影".into(),
                    impression: v.to_string(),
                    intensity: 0.5,
                    source: Some(c.clone()),
                });
                stats.senses += 1;
            }
        } else if let Some(v) = c.strip_prefix(BODY_CONTAINER_PREFIX) {
            let v = v.trim();
            if v.is_empty() {
                continue;
            }
            if mem.bodies.is_empty() {
                mem.bodies.push(BodyState {
                    time_offset_ns: 0,
                    posture: None,
                    sensations: vec![],
                    actions: vec![],
                });
            }
            if !mem.bodies[0].sensations.iter().any(|s| s == v) {
                mem.bodies[0].sensations.push(v.to_string());
                stats.body += 1;
            }
        } else if let Some(v) = c.strip_prefix(EMOTION_CONTAINER_PREFIX) {
            let v = v.trim();
            if v.is_empty() {
                continue;
            }
            // v1.3: 情绪走同一条投影路径。此前衰减强度的唯一来源是显式
            // `emotional_mark`，而真实用法只写容器 → 594 条记忆强度全部相同。
            // 容器名给不出数值，用统一默认强度；显式 `emotional_mark` 的条目优先保留。
            if !mem.emotion.iter().any(|e| e.label == v) {
                mem.emotion.push(EmotionalMark {
                    time_offset_ns: 0,
                    label: v.to_string(),
                    intensity: PROJECTED_EMOTION_INTENSITY,
                });
                stats.emotion += 1;
            }
        }
    }
    stats
}

impl TimeStamp {
    /// 当前墙上时间
    pub fn now() -> Self {
        let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
        Self {
            absolute_ns: now,
            era: "现代".into(),
            relative: vec![],
            cycle: None,
            subjective: None,
            precision: "秒".into(),
        }
    }
}

impl RecallWindow {
    pub fn empty() -> Self {
        Self {
            memories: vec![],
            time_range: None,
            space_scope: None,
            field_density: 0.0,
            emergent_associations: vec![],
            recall_paths: vec![],
            scoring_breakdown: vec![],
            unknown_dimensions: vec![],
            anchor_ns: 0,
            anchor_source: "none".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn potential_energy_decay_test() {
        let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
        let e1 = potential_energy(now, 1.0, 1.0);
        let e2 = potential_energy(now - 30_i64 * 24 * 3600 * 1_000_000_000, 1.0, 1.0);
        let e3 = potential_energy(now - 365_i64 * 24 * 3600 * 1_000_000_000, 1.0, 1.0);
        assert!(e1 > e2);
        assert!(e2 > e3);
    }

    #[test]
    fn narrative_decay_uses_anchor() {
        let anchor = 1701302400000000000;
        // 同一叙事时刻的记忆应该能量最高
        let e_same = potential_energy_narrative(anchor, anchor, 1.0, 1.0);
        // 5 叙事日前的记忆
        let e_5d = potential_energy_narrative(anchor, anchor - 5 * 86400 * 1_000_000_000_i64, 1.0, 1.0);
        assert!(e_same > e_5d);
    }

    #[test]
    fn floor_protection() {
        let anchor = 1701302400000000000;
        // 很远的时间，但 floor=0.5 保护
        let far = anchor - 365 * 86400 * 1_000_000_000_i64;
        let e = potential_energy_narrative(anchor, far, 1.0, 1.0);
        assert!(e < 0.5); // 低于 floor
    }

    #[test]
    fn memory_construction() {
        let mem = Memory {
            id: ulid::Ulid::new(),
            time: TimeStamp {
                absolute_ns: -8_000_000_000_000_000_000,
                era: "present".into(),
                relative: vec!["3 岁那年".into()],
                cycle: None,
                subjective: Some("遥远的童年".into()),
                precision: "年".into(),
            },
            space: SpatialCoord {
                containers: vec!["厨房".into(), "家".into()],
                topology: vec![],
                shape: Some("长方形".into()),
                orientation: None,
                geo: None,
            },
            events: vec![Event {
                time_offset_ns: 0,
                what: "妈妈把苹果递给我".into(),
                who: Some("妈妈".into()),
                to: Some("我".into()),
                with: Some("苹果".into()),
                senses: vec![],
            }],
            bodies: vec![],
            emotion: vec![EmotionalMark {
                time_offset_ns: 0,
                label: "温暖".into(),
                intensity: 0.9,
            }],
            potential: vec![],
            potential_energy: 1.0,
            energy_floor: 0.0,
            memory_type: MemoryType::Narrative,
            chapter_index: String::new(),
            senses: vec![],
        };
        assert_eq!(mem.events.len(), 1);
    }
}
