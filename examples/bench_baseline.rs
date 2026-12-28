//! B-lite 可复现基线基准（L2 组件级）—— 只使用 taodb 公开 API。
//!
//! 用法：
//!   cargo run --release --example bench_baseline -- [--date YYYY-MM-DD] [--out-dir DIR] [--iterations N] [--stdout] [--stdout-json]
//!
//! 产物：
//!   benchmarks/baseline-<date>.md + .json（默认写到 --out-dir，默认 benchmarks/）
//!   --stdout 只打印 Markdown；--stdout-json 只打印 JSON（都不写文件）
//!
//! 设计约束：
//!   - 语料完全确定性：固定时间戳、固定 ULID（确定性序号），无随机、无网络、无外部服务。
//!   - 只用公开 API：Store::open/put/supersede/forget/decay_all_narrative、recall_multidimensional_with_options、
//!     recall_constraints_with_meta_opts、recall_narrative_with_options、recall_sensory_with_options。
//!   - 结果诚实：每个查询都输出返回的标签、缺失的 gold、逐项 pass/fail；失败或 0 命中如实显示。
//!
//! 这不是语义检索/SOTA 评测：taodb Core 不做语义理解；相关性查询模拟 agent 给出作用域容器提示
//! （container hints）并显式使用 order=recent_first，gold 为对应作用域内最新的决策/结论证据。

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::Serialize;
use taodb::Store;
use taodb::model::{
    BodyState, ConstraintRecallRequest, Event, Memory, MemoryType, NarrativeRecallRequest, Order, PRECISION_CONTEXT,
    PRECISION_NARRATIVE, PRECISION_WALLCLOCK, Query, SenseAnchor, SensoryRecallRequest, SpatialCoord, TimeStamp,
};
use taodb::recall::{
    recall_constraints_with_meta_opts, recall_multidimensional_with_options, recall_narrative_with_options,
    recall_sensory_with_options,
};
use ulid::Ulid;

// ── 时间常量 ────────────────────────────────────────────────────────────────

const DAY: i64 = 86_400 * 1_000_000_000;
const HOUR: i64 = 3_600 * 1_000_000_000;
const MINUTE: i64 = 60 * 1_000_000_000;
/// 2026-12-01T00:00:00Z —— 编码/项目记忆的墙上时钟基准。
const WALL_BASE: i64 = 1_796_083_200 * 1_000_000_000;
/// 查询“现在”（2026-12-21T12:00:00Z），晚于所有墙上时钟记忆。
const WALL_NOW: i64 = WALL_BASE + 20 * DAY + 12 * HOUR;
/// 第 140 回的叙事时间基准（1_700_000_000e9 ns）。
const NARR_BASE: i64 = 1_700_000_000 * 1_000_000_000;

fn wall(day: i64, hour: i64) -> i64 {
    WALL_BASE + day * DAY + hour * HOUR
}

/// 第 chapter 回的叙事时间（每回相隔 7 叙事日）+ 回内偏移小时。
fn narr_time(chapter: i64, offset_hours: i64) -> i64 {
    NARR_BASE + (chapter - 140) * 7 * DAY + offset_hours * HOUR
}

const AUTH: [&str; 4] = ["project:taodb", "module:auth", "模块:认证模块", "topic:token-rotation"];
const EN_AUTH: [&str; 3] = ["project:taodb", "module:auth", "topic:token-rotation"];
const DS: [&str; 3] = ["project:taodb", "design-system", "模块:设计系统"];
const LIAN: [&str; 3] = ["项目:长篇小说", "卷三_鼓腔泛音", "第152回_鼓腔泛音"];

fn with(base: &[&'static str], extra: &[&'static str]) -> Vec<&'static str> {
    let mut v = base.to_vec();
    v.extend_from_slice(extra);
    v
}

// ── 语料定义 ────────────────────────────────────────────────────────────────

type SenseSpec = (&'static str, &'static str, f32, Option<&'static str>);

#[derive(Clone)]
struct Seed {
    label: &'static str,
    text: &'static str,
    containers: Vec<&'static str>,
    time_ns: i64,
    precision: &'static str,
    kind: MemoryType,
    floor: f32,
    energy: f32,
    chapter_index: &'static str,
    senses: Vec<SenseSpec>,
    body: Option<(&'static str, Vec<&'static str>)>,
}

#[allow(clippy::too_many_arguments)]
fn raw_seed(
    label: &'static str,
    text: &'static str,
    containers: Vec<&'static str>,
    time_ns: i64,
    precision: &'static str,
    kind: MemoryType,
    floor: f32,
    energy: f32,
) -> Seed {
    Seed {
        label,
        text,
        containers,
        time_ns,
        precision,
        kind,
        floor,
        energy,
        chapter_index: "",
        senses: Vec::new(),
        body: None,
    }
}

/// 叙事层 + 墙上时钟时间。
fn wl(label: &'static str, text: &'static str, containers: Vec<&'static str>, time_ns: i64, energy: f32) -> Seed {
    raw_seed(
        label,
        text,
        containers,
        time_ns,
        PRECISION_WALLCLOCK,
        MemoryType::Narrative,
        0.0,
        energy,
    )
}

/// 叙事层 + 叙事时间（第N回）。
fn nr(label: &'static str, text: &'static str, containers: Vec<&'static str>, time_ns: i64, energy: f32) -> Seed {
    raw_seed(
        label,
        text,
        containers,
        time_ns,
        PRECISION_NARRATIVE,
        MemoryType::Narrative,
        0.0,
        energy,
    )
}

/// 显式约束（MemoryType::Constraint），永不衰减；energy_floor 只表示优先级/下限。
fn cst(label: &'static str, text: &'static str, containers: Vec<&'static str>, time_ns: i64, floor: f32) -> Seed {
    raw_seed(
        label,
        text,
        containers,
        time_ns,
        PRECISION_WALLCLOCK,
        MemoryType::Constraint,
        floor,
        floor,
    )
}

impl Seed {
    fn senses(mut self, s: &[SenseSpec]) -> Self {
        self.senses = s.to_vec();
        self
    }
    fn body(mut self, posture: &'static str, sensations: &[&'static str]) -> Self {
        self.body = Some((posture, sensations.to_vec()));
        self
    }
    fn chapter(mut self, ch: &'static str) -> Self {
        self.chapter_index = ch;
        self
    }
}

/// 4 条 supersede 关系：(被取代目标, 新 supersession 记录标签, 原因)。
const SUPERSEDE_PLAN: [(&str, &str, &str); 4] = [
    (
        "auth_mutex_old",
        "sup_auth_mutex",
        "改用原子交换 atomic swap，禁止互斥锁",
    ),
    (
        "auth_deadlock_en_old",
        "sup_auth_deadlock_en",
        "fixed by atomic swap and CAS",
    ),
    ("c_navbar_44_old", "sup_navbar_44", "设计评审定稿改为 48px"),
    (
        "chu152_draft_old",
        "sup_chu152_draft",
        "重写为 鼓腔泛音 初现 与 余韵 两段",
    ),
];
const SUPERSEDED_TARGETS: [&str; 4] = [
    "auth_mutex_old",
    "auth_deadlock_en_old",
    "c_navbar_44_old",
    "chu152_draft_old",
];
const SUPERSESSION_RECORDS: [&str; 4] = [
    "sup_auth_mutex",
    "sup_auth_deadlock_en",
    "sup_navbar_44",
    "sup_chu152_draft",
];

fn auth_containers(extra: &[&'static str]) -> Vec<&'static str> {
    with(&AUTH, extra)
}

fn ch152_containers(extra: &[&'static str]) -> Vec<&'static str> {
    with(&LIAN, extra)
}

#[allow(clippy::vec_init_then_push)]
fn build_seeds() -> Vec<Seed> {
    let mut s: Vec<Seed> = Vec::new();

    // ── A. 认证 / token rotation（中英混合，同一容器作用域）────────────────
    s.push(wl(
        "auth_mutex_old",
        "认证模块 决策 旧版：token 轮换 用 互斥锁 保护刷新流程，保证同一时刻只有一个刷新。",
        auth_containers(&[]),
        wall(2, 10),
        0.55,
    ));
    s.push(wl(
        "auth_token_ttl",
        "token 轮换：access token 有效期 15 分钟，refresh token 有效期 7 天，轮换后旧 refresh token 立即作废。",
        auth_containers(&[]),
        wall(3, 9),
        0.45,
    ));
    s.push(wl(
        "auth_logout",
        "token 轮换：用户登出后必须立刻吊销 refresh token，并把 jti 加入黑名单。",
        auth_containers(&[]),
        wall(5, 14),
        0.50,
    ));
    s.push(wl(
        "auth_rotation_bug",
        "认证模块 排查：refresh token 并发轮换导致旧 token 二次使用，复现路径是双标签页同时刷新。",
        auth_containers(&[]),
        wall(7, 11),
        0.40,
    ));
    s.push(wl(
        "auth_deadlock_en_old",
        "English note: token rotation deadlock happened because the refresh path held a mutex across an await.",
        with(&EN_AUTH, &[]),
        wall(9, 16),
        0.55,
    ));
    s.push(wl(
        "auth_refresh_en",
        "English note: refresh token rotation stores the new jti before revoking the old one, so a retry is idempotent.",
        with(&EN_AUTH, &[]),
        wall(11, 10),
        0.50,
    ));
    s.push(wl(
        "auth_login_jitter",
        "认证模块 复盘：登录接口 p99 抖动来自日志同步刷盘，与 token 轮换 无关。",
        auth_containers(&[]),
        wall(13, 15),
        0.35,
    ));
    s.push(wl(
        "auth_audit_rotation",
        "认证模块 审计：每次 token 轮换 记录旧 jti 与新 jti，保留 30 天用于追踪重放。",
        auth_containers(&[]),
        wall(15, 10),
        0.40,
    ));
    s.push(wl(
        "auth_perf_zh",
        "认证模块 性能：原子交换 上线后 token 轮换 p95 从 42ms 降到 9ms。",
        auth_containers(&["topic:atomic-swap"]),
        wall(16, 11),
        0.50,
    ));
    s.push(wl(
        "auth_atomic_swap_zh",
        "认证模块 决策。为什么 不用 互斥锁。因为 token 轮换 改用 原子交换 atomic swap 与 CAS，避免持锁跨 await 造成死锁与尾延迟。",
        auth_containers(&["决策:认证模块", "topic:atomic-swap"]),
        wall(17, 14),
        0.70,
    ));
    s.push(wl(
        "auth_atomic_swap_en",
        "English note: token rotation deadlock fixed by atomic swap and CAS. No mutex is held across await anymore, and refresh p95 dropped to 9ms.",
        with(&EN_AUTH, &["topic:deadlock", "topic:atomic-swap"]),
        wall(18, 16),
        0.72,
    ));

    // ── B. 设计系统（12 条）──────────────────────────────────────────────
    s.push(wl(
        "design_color",
        "设计系统 色彩：主色 品牌靛蓝 #1F3A5F，辅助色 暖灰 #E8E2D6，禁用高饱和渐变。",
        with(&DS, &[]),
        wall(2, 14),
        0.45,
    ));
    s.push(wl(
        "design_type",
        "设计系统 字体：正文 思源宋体 15px，行高 1.7，标题 思源黑体 24px。",
        with(&DS, &[]),
        wall(4, 10),
        0.45,
    ));
    s.push(wl(
        "design_radius",
        "设计系统 组件：按钮圆角 6px，卡片圆角 10px，禁用 999px 胶囊圆角。",
        with(&DS, &[]),
        wall(6, 16),
        0.40,
    ));
    s.push(wl(
        "design_spacing",
        "设计系统 间距：卡片内边距 24px，栅格间距 16px，遵循 8px 网格。",
        with(&DS, &[]),
        wall(8, 10),
        0.45,
    ));
    s.push(wl(
        "design_icon",
        "设计系统 图标：导航栏 图标统一 20px 线性风格，描边 1.5px。",
        with(&DS, &[]),
        wall(10, 15),
        0.40,
    ));
    s.push(wl(
        "design_navbar_dark_issue",
        "设计系统 导航栏 暗色模式：边框对比度不足，已转交可访问性评审。",
        with(&DS, &[]),
        wall(12, 11),
        0.35,
    ));
    s.push(wl(
        "design_motion",
        "设计系统 动效：弹窗进入 180ms ease-out，减少动效模式下降级为淡入。",
        with(&DS, &[]),
        wall(13, 10),
        0.40,
    ));
    s.push(wl(
        "design_a11y",
        "设计系统 可访问性：正文对比度不低于 4.5:1，焦点环 2px 可见。",
        with(&DS, &[]),
        wall(15, 10),
        0.45,
    ));
    s.push(wl(
        "design_empty",
        "设计系统 空状态：列表为空时显示插画与一句操作引导，不显示错误码。",
        with(&DS, &[]),
        wall(16, 10),
        0.40,
    ));
    s.push(wl(
        "design_navbar_tokens",
        "设计系统 导航栏：背景使用暖白 #F7F4EE，激活态下划线 2px，文字 14px。",
        with(&DS, &[]),
        wall(17, 10),
        0.45,
    ));
    s.push(wl(
        "design_navbar_48",
        "设计系统 导航栏 定稿：2026-12-18 设计评审确认 48px 高度，桌面端与移动端一致，触控热区不小于 44px。",
        with(&DS, &["决策:导航栏"]),
        wall(18, 11),
        0.65,
    ));
    s.push(wl(
        "design_dark_mode",
        "设计系统 暗色模式：背景 #14161A，卡片 #1E2228，正文对比度不低于 4.5:1。",
        with(&DS, &[]),
        wall(14, 10),
        0.50,
    ));

    // ── C. 中文创作 / 第152回 鼓腔泛音（叙事时间）──────────────────────────
    s.push(
        nr(
            "chu152_arrive",
            "第152回 邯郸酒肆 初更：桑安歌 推门入肆，酒气混着炭火味扑面而来，她把手按在 筑 的弦上试音。",
            ch152_containers(&["人物:桑安歌", "场景:邯郸酒肆", "物件:筑"]),
            narr_time(152, 1),
            0.50,
        )
        .chapter("卷三/第152回")
        .senses(&[("触觉", "凉", 0.5, Some("筑弦")), ("触觉", "涩", 0.5, Some("筑弦"))])
        .body("手按筑弦", &["凉", "紧"]),
    );
    s.push(
        nr(
            "chu152_drum_1",
            "第152回 鼓腔泛音 初现：桑安歌 拨动 筑弦，鼓腔 里泛起一层 泛音，像有人在陶瓮深处轻轻应和。",
            ch152_containers(&["写作:鼓腔泛音", "人物:桑安歌", "场景:邯郸酒肆", "物件:筑"]),
            narr_time(152, 5),
            0.80,
        )
        .chapter("卷三/第152回")
        .senses(&[("听觉", "泛音", 0.9, Some("筑弦")), ("触觉", "颤", 0.6, Some("筑弦"))])
        .body("指压筑弦", &["颤", "涩"]),
    );
    s.push(
        nr(
            "chu152_drum_2",
            "第152回 鼓腔泛音 余韵：筑弦 的 泛音 在 邯郸酒肆 的喧闹里反而更清，桑安歌 听见自己心跳与鼓腔同拍。",
            ch152_containers(&["写作:鼓腔泛音", "人物:桑安歌", "场景:邯郸酒肆", "物件:筑"]),
            narr_time(152, 6),
            0.75,
        )
        .chapter("卷三/第152回")
        .senses(&[("听觉", "泛音", 0.8, Some("筑弦")), ("听觉", "鼓腔", 0.7, Some("鼓腔"))])
        .body("屏息听音", &["颤", "紧"]),
    );
    s.push(
        nr(
            "chu152_ashina",
            "第152回 邯郸酒肆：阿史那 坐在二楼栏杆边，把 酒盏 推到 桑安歌 面前，问她 筑弦 为何只响了一声。",
            ch152_containers(&["人物:阿史那", "场景:邯郸酒肆", "物件:酒盏"]),
            narr_time(152, 2),
            0.45,
        )
        .chapter("卷三/第152回")
        .body("倚栏", &["懒", "沉"]),
    );
    s.push(
        nr(
            "chu152_landlord",
            "第152回 邯郸酒肆：掌柜说，昨夜 鼓腔 自己响了一回，没人敢去碰。",
            ch152_containers(&["场景:邯郸酒肆", "物件:鼓腔"]),
            narr_time(152, 2) + 30 * MINUTE,
            0.45,
        )
        .chapter("卷三/第152回")
        .senses(&[("听觉", "鼓腔", 0.6, Some("鼓腔"))]),
    );
    s.push(
        nr(
            "chu152_wine",
            "第152回 邯郸酒肆：酒保端来温酒，酒盏 边沿有一道细裂，桑安歌 用指腹摩挲那道 涩 痕。",
            ch152_containers(&["人物:桑安歌", "场景:邯郸酒肆", "物件:酒盏"]),
            narr_time(152, 3),
            0.50,
        )
        .chapter("卷三/第152回")
        .senses(&[("触觉", "涩", 0.7, Some("酒盏"))])
        .body("指腹摩挲酒盏", &["涩"]),
    );
    s.push(
        nr(
            "chu152_gucheng",
            "第152回 鼓腔：酒肆角落的 鼓腔 被人敲响三下，泛音 未散，桑安歌 已听出第三下力道有异。",
            ch152_containers(&["人物:桑安歌", "场景:邯郸酒肆", "物件:鼓腔"]),
            narr_time(152, 4),
            0.55,
        )
        .chapter("卷三/第152回")
        .senses(&[("听觉", "鼓腔", 0.9, Some("鼓腔")), ("听觉", "泛音", 0.6, Some("鼓腔"))])
        .body("侧耳听鼓", &["紧"]),
    );
    s.push(
        nr(
            "chu152_draft_old",
            "第152回 鼓腔泛音 草稿 旧版：只写了一句 泛音 很轻，桑安歌 没有听见回声。",
            ch152_containers(&["写作:鼓腔泛音", "人物:桑安歌", "场景:邯郸酒肆", "物件:筑"]),
            narr_time(152, 7),
            0.35,
        )
        .chapter("卷三/第152回"),
    );
    s.push(
        nr(
            "chu151_handan",
            "第151回 邯郸酒肆：桑安歌 独自坐在角落，听见隔壁桌议论 筑弦 的价格。",
            with(
                &["项目:长篇小说", "卷二_邯郸夜", "第151回_邯郸夜"],
                &["人物:桑安歌", "场景:邯郸酒肆", "物件:筑"],
            ),
            narr_time(151, 3),
            0.45,
        )
        .chapter("卷二/第151回")
        .senses(&[("触觉", "凉", 0.5, Some("筑弦"))]),
    );
    s.push(
        nr(
            "chu153_letter",
            "第153回 驿馆：桑安歌 收到一封没有落款的信，信纸带着 凉 意。",
            with(&["项目:长篇小说", "第153回_驿馆来信"], &["人物:桑安歌", "场景:驿馆"]),
            narr_time(153, 4),
            0.45,
        )
        .chapter("卷三/第153回")
        .senses(&[("触觉", "凉", 0.7, Some("信纸"))]),
    );
    s.push(
        nr(
            "chu154_rain",
            "第154回 渡口：雨落在 筑 的琴囊上，桑安歌 把 筑弦 擦干，听见远处 鼓腔 闷响。",
            with(
                &["项目:长篇小说", "第154回_渡口夜雨"],
                &["人物:桑安歌", "场景:渡口", "物件:筑"],
            ),
            narr_time(154, 5),
            0.45,
        )
        .chapter("卷三/第154回")
        .senses(&[("触觉", "凉", 0.6, Some("雨")), ("听觉", "鼓腔", 0.5, Some("鼓腔"))]),
    );
    s.push(
        nr(
            "chu155_ending",
            "第155回 尾声：桑安歌 把 筑 留在 邯郸酒肆，鼓腔泛音 成为她离开前最后的记忆。",
            with(
                &["项目:长篇小说", "第155回_尾声"],
                &["人物:桑安歌", "场景:邯郸酒肆", "物件:筑", "写作:鼓腔泛音"],
            ),
            narr_time(155, 6),
            0.50,
        )
        .chapter("卷三/第155回")
        .senses(&[("听觉", "泛音", 0.9, Some("筑弦"))]),
    );
    s.push(
        nr(
            "chu150_snow",
            "第150回 雪夜：桑安歌 在 驿馆 擦拭 筑弦，听见门外风雪。",
            with(
                &["项目:长篇小说", "第150回_雪夜"],
                &["人物:桑安歌", "场景:驿馆", "物件:筑"],
            ),
            narr_time(150, 4),
            0.40,
        )
        .chapter("卷一/第150回")
        .senses(&[("触觉", "凉", 0.8, Some("雪"))]),
    );

    // ── D. 显式约束（10 条；1 条被 supersede）──────────────────────────────
    s.push(cst(
        "c_navbar_44_old",
        "设计系统 规则：导航栏 高度固定 44px，任何页面不得改动。",
        with(&DS, &["约束:设计系统"]),
        wall(1, 10),
        0.82,
    ));
    s.push(cst(
        "c_navbar_48",
        "设计系统 规则：导航栏 高度固定 48px，桌面端与移动端一致，任何页面不得改动。",
        with(&DS, &["约束:设计系统"]),
        wall(17, 10),
        0.92,
    ));
    s.push(cst(
        "c_color",
        "设计系统 规则：主色使用品牌靛蓝 #1F3A5F，禁用高饱和渐变。",
        with(&DS, &["约束:设计系统"]),
        wall(2, 10),
        0.80,
    ));
    s.push(cst(
        "c_auth_atomic",
        "认证模块 规则：禁止使用互斥锁 Mutex，token 轮换 只允许原子交换 atomic swap 与 CAS。",
        auth_containers(&["约束:认证模块"]),
        wall(14, 10),
        0.90,
    ));
    s.push(cst(
        "c_auth_idempotent",
        "项目规则：任何 token 轮换 必须幂等，失败后按退避重试。",
        auth_containers(&["约束:认证模块"]),
        wall(6, 10),
        0.75,
    ));
    s.push(cst(
        "c_creative_style",
        "写作规则：第152回 不得出现现代词汇与商家行话，叙述只写身体可感之物。",
        with(&LIAN, &["写作:鼓腔泛音", "约束:写作"]),
        wall(3, 10),
        0.80,
    ));
    s.push(cst(
        "c_creative_world",
        "世界规则：鼓腔 泛音 只在 邯郸酒肆 喧闹处可闻，静室与荒野不得出现泛音。",
        with(&LIAN, &["写作:鼓腔泛音", "约束:写作"]),
        wall(3, 11),
        0.86,
    ));
    s.push(cst(
        "c_grid",
        "设计系统 规则：间距统一 8px 网格，卡片内边距 24px。",
        with(&DS, &["约束:设计系统"]),
        wall(4, 10),
        0.70,
    ));
    s.push(cst(
        "c_forget_supersede",
        "项目规则：删除记忆必须走 forget 硬删除，失效必须走 supersede 保留历史。",
        with(&["project:taodb"], &["约束:项目"]),
        wall(5, 10),
        0.60,
    ));
    s.push(cst(
        "c_test_isolation",
        "项目规则：所有测试必须可重复运行，不得依赖网络与当前时间。",
        with(&["project:taodb"], &["约束:项目"]),
        wall(6, 11),
        0.65,
    ));

    // ── E. 高 floor 叙事记忆（用于证明 energy_floor 不会自动变成约束）──────
    s.push(raw_seed(
        "highfloor_incident",
        "项目 事故记录：2026-12-02 数据库迁移中断 14 分钟，已回滚，无数据丢失。",
        with(&["project:taodb"], &["事故:迁移"]),
        wall(2, 12),
        PRECISION_WALLCLOCK,
        MemoryType::Narrative,
        0.70,
        0.70,
    ));
    s.push(raw_seed(
        "highfloor_worlddoc",
        "world_doc 导入：项目背景与术语表，涵盖导航、认证与设计系统基础介绍。",
        with(&["project:taodb"], &["world_doc"]),
        wall(1, 9),
        PRECISION_WALLCLOCK,
        MemoryType::Narrative,
        0.90,
        0.90,
    ));

    // ── F. 干扰项（其他模块/项目/生活/会议/创意其他章回）────────────────────
    s.push(wl(
        "deploy_v1201",
        "部署记录：2026-12-05 发布 v1.20.1，修复 CRC 校验与降级启动。",
        with(&["project:taodb"], &["ops:deploy"]),
        wall(5, 10),
        0.35,
    ));
    s.push(wl(
        "deploy_preprod",
        "部署记录：2026-12-19 预发环境切换新镜像，回滚脚本已验证。",
        with(&["project:taodb"], &["ops:deploy"]),
        wall(19, 9),
        0.35,
    ));
    s.push(wl(
        "perf_recall",
        "性能：recall 全库扫描在 200 条语料下 p95 为 3ms，缓存命中率 100%。",
        with(&["project:taodb"], &["module:recall"]),
        wall(12, 14),
        0.40,
    ));
    s.push(wl(
        "arch_redb",
        "架构：redb 表 memories timeline sense_index supersession，格式版本 v1。",
        with(&["project:taodb"], &["module:store"]),
        wall(3, 16),
        0.40,
    ));
    s.push(wl(
        "mcp_defaults",
        "MCP 工具：taodb_recall 默认返回 30 天窗口，top_k 默认 10。",
        with(&["project:taodb"], &["module:mcp"]),
        wall(14, 11),
        0.45,
    ));
    s.push(wl(
        "frontend_avatar",
        "前端：设置页头像上传限制 2MB，支持 JPEG 与 PNG。",
        with(&["project:taodb"], &["module:web"]),
        wall(7, 15),
        0.35,
    ));
    s.push(wl(
        "web_navbar_safari",
        "修复：移动端 导航栏 在 Safari 下高度塌陷，原因是 flex 子项缺少 min-height。",
        with(&["project:taodb"], &["module:web"]),
        wall(16, 9),
        0.40,
    ));
    s.push(wl(
        "auth_oauth_plan",
        "认证模块 规划：下季度接入 OAuth PKCE，与 token 轮换 解耦。",
        auth_containers(&["规划:oauth"]),
        wall(13, 14),
        0.40,
    ));
    s.push(wl(
        "auth_gateway",
        "网关：限流按 IP 每分钟 120 次，认证失败返回 401 且不泄露原因。",
        with(&["project:taodb"], &["module:gateway"]),
        wall(11, 11),
        0.40,
    ));
    s.push(wl(
        "auth_rate_limit",
        "认证模块：同一 refresh token 每分钟最多轮换 5 次，超出返回 429。",
        auth_containers(&[]),
        wall(10, 10),
        0.45,
    ));
    s.push(wl(
        "other_project_cache",
        "other-project：移动端离线缓存使用 SQLite，缓存上限 50MB。",
        with(&["project:other"], &["module:cache"]),
        wall(10, 12),
        0.35,
    ));
    s.push(wl(
        "other_project_navbar",
        "other-project：登录页改版使用 44px 导航栏，与 taodb 无关。",
        with(&["project:other"], &["module:web"]),
        wall(15, 13),
        0.35,
    ));
    s.push(wl(
        "garden_mint",
        "周末：阳台的薄荷长出新叶，浇水时闻到清凉气味。",
        with(&[], &["生活:阳台"]),
        wall(9, 8),
        0.30,
    ));
    s.push(wl(
        "meeting_1212",
        "会议：12 月 12 日评审确认召回默认 30 天、top_k 10、约束不自动晋升。",
        with(&["project:taodb"], &["会议"]),
        wall(12, 10),
        0.40,
    ));
    s.push(wl(
        "meeting_1219",
        "会议：12 月 19 日复盘决定把 导航栏 评审结论同步到设计系统文档。",
        with(&["project:taodb"], &["会议"]),
        wall(19, 10),
        0.40,
    ));
    s.push(wl(
        "habit_water",
        "健康：每天喝 2 升水，晚上 11 点前睡觉。",
        with(&[], &["生活:习惯"]),
        wall(4, 8),
        0.25,
    ));
    s.push(wl(
        "travel_yuandan",
        "旅行计划：元旦去邯郸，想去看看古酒肆遗址。",
        with(&[], &["生活:旅行"]),
        wall(18, 9),
        0.30,
    ));
    s.push(wl(
        "api_include_superseded",
        "API：/v1/recall 请求体新增 include_superseded 与 context_time_ns。",
        with(&["project:taodb"], &["module:api"]),
        wall(17, 11),
        0.40,
    ));
    s.push(wl(
        "api_error_envelope",
        "API：统一错误信封 error.code 与 error.message，鉴权失败返回 401。",
        with(&["project:taodb"], &["module:api"]),
        wall(15, 12),
        0.40,
    ));
    s.push(wl(
        "bench_fixed_corpus",
        "基准：bench_baseline 使用固定合成语料，不依赖网络与外部服务。",
        with(&["project:taodb"], &["module:bench"]),
        wall(18, 11),
        0.40,
    ));
    s.push(wl(
        "tenant_limits",
        "多租户：项目必须显式创建，store LRU 上限 64，单请求体 1MB。",
        with(&["project:taodb"], &["module:tenant"]),
        wall(13, 10),
        0.40,
    ));
    s.push(wl(
        "store_txn",
        "存储：put 与 supersede 各自单事务提交，失败不污染内存缓存。",
        with(&["project:taodb"], &["module:store"]),
        wall(16, 14),
        0.40,
    ));
    s.push(wl(
        "ci_release",
        "CI：cargo test 全绿后打 tag，发布前跑 clippy 与 fmt 检查。",
        with(&["project:taodb"], &["ops:ci"]),
        wall(6, 9),
        0.35,
    ));

    // ── G. Forget 目标（带感官锚点，用于验证 forget 后各索引都不再返回）────
    s.push(
        wl(
            "forget_target",
            "临时调试笔记：导航栏 48px 在 Safari 的截图待清理。",
            with(&["project:taodb"], &["tmp:forget"]),
            wall(19, 18),
            0.50,
        )
        .senses(&[("视觉", "待清理", 0.5, None)]),
    );

    s
}

fn deterministic_ulid(seq: u64) -> Ulid {
    let ms = 1_700_000_000_000u64 + seq;
    Ulid::from((ms << 16, seq))
}

fn build_memory(seed: &Seed, id: Ulid) -> Memory {
    let mut m = Memory::from_text(seed.text);
    m.id = id;
    m.time.absolute_ns = seed.time_ns;
    m.time.precision = seed.precision.to_string();
    m.time.era = if seed.precision == PRECISION_NARRATIVE {
        "卷三".into()
    } else {
        "现代".into()
    };
    m.space.containers = seed.containers.iter().map(|c| c.to_string()).collect();
    m.events = vec![Event {
        time_offset_ns: 0,
        what: seed.text.to_string(),
        who: None,
        to: None,
        with: None,
        senses: vec![],
    }];
    m.memory_type = seed.kind.clone();
    m.energy_floor = seed.floor;
    m.potential_energy = seed.energy;
    m.chapter_index = seed.chapter_index.to_string();
    m.senses = seed
        .senses
        .iter()
        .map(|(kind, impression, intensity, source)| SenseAnchor {
            kind: (*kind).to_string(),
            impression: (*impression).to_string(),
            intensity: *intensity,
            source: source.map(|s| s.to_string()),
        })
        .collect();
    if let Some((posture, sensations)) = &seed.body {
        m.bodies = vec![BodyState {
            time_offset_ns: 0,
            posture: Some((*posture).to_string()),
            sensations: sensations.iter().map(|s| s.to_string()).collect(),
            actions: vec![],
        }];
    }
    m
}

fn build_supersession_memory(label: &'static str, id: Ulid, target: &Memory, target_id: &str, reason: &str) -> Memory {
    let original_text: String = target
        .events
        .iter()
        .map(|e| e.what.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    let mut containers = vec!["__supersession__".to_string()];
    containers.extend(target.space.containers.iter().cloned());
    let text = format!("[SUPERSEDED {target_id}] {original_text} | REASON: {reason}");
    let mut m = Memory::from_text(&text);
    m.id = id;
    m.time = target.time.clone();
    m.space = SpatialCoord {
        containers,
        topology: target.space.topology.clone(),
        shape: None,
        orientation: None,
        geo: None,
    };
    m.events = vec![Event {
        time_offset_ns: 0,
        what: text,
        who: None,
        to: None,
        with: None,
        senses: vec![],
    }];
    m.bodies = vec![];
    m.emotion = vec![];
    m.potential = vec![];
    m.potential_energy = 0.3;
    m.energy_floor = 0.3;
    m.memory_type = MemoryType::Supersession;
    m.chapter_index = target.chapter_index.clone();
    m.senses = target.senses.clone();
    let _ = label;
    m
}

struct Corpus {
    store: Store,
    label_to_id: HashMap<&'static str, String>,
    id_to_label: HashMap<String, &'static str>,
}

fn build_corpus(dir: &Path) -> Corpus {
    let store = Store::open(dir).expect("open store");
    let seeds = build_seeds();
    let mut label_to_id: HashMap<&'static str, String> = HashMap::new();
    let mut id_to_label: HashMap<String, &'static str> = HashMap::new();
    let mut memories: HashMap<&'static str, Memory> = HashMap::new();
    let mut seq: u64 = 0;
    for seed in &seeds {
        seq += 1;
        let id = deterministic_ulid(seq);
        let mem = build_memory(seed, id);
        let id_s = id.to_string();
        store
            .put(&mem)
            .unwrap_or_else(|e| panic!("put {} failed: {e}", seed.label));
        label_to_id.insert(seed.label, id_s.clone());
        id_to_label.insert(id_s, seed.label);
        memories.insert(seed.label, mem);
    }
    for (target, sup_label, reason) in SUPERSEDE_PLAN {
        seq += 1;
        let id = deterministic_ulid(seq);
        let target_mem = memories
            .get(target)
            .unwrap_or_else(|| panic!("supersede target {target} missing"));
        let target_id = label_to_id
            .get(target)
            .unwrap_or_else(|| panic!("target label {target} missing"))
            .clone();
        let sup_mem = build_supersession_memory(sup_label, id, target_mem, &target_id, reason);
        let ok = store
            .supersede(&target_id, &sup_mem)
            .unwrap_or_else(|e| panic!("supersede {target} failed: {e}"));
        assert!(ok, "supersede target {target} not found");
        label_to_id.insert(sup_label, id.to_string());
        id_to_label.insert(id.to_string(), sup_label);
        memories.insert(sup_label, sup_mem);
    }
    Corpus {
        store,
        label_to_id,
        id_to_label,
    }
}

impl Corpus {
    fn label(&self, id: &str) -> String {
        self.id_to_label
            .get(id)
            .map(|l| (*l).to_string())
            .unwrap_or_else(|| format!("<unknown:{id}>"))
    }
    fn labels(&self, memories: &[Memory]) -> Vec<String> {
        memories.iter().map(|m| self.label(&m.id.to_string())).collect()
    }
    fn id(&self, label: &str) -> String {
        self.label_to_id
            .get(label)
            .unwrap_or_else(|| panic!("unknown label {label}"))
            .clone()
    }
}

// ── 指标计算 ────────────────────────────────────────────────────────────────

struct HitMetrics {
    gold_total: usize,
    hits_at_3: usize,
    hits_at_5: usize,
    recall_at_3: f64,
    recall_at_5: f64,
    coverage_at_k: f64,
    precision_at_k: f64,
    mrr: f64,
    missing_gold: Vec<String>,
}

fn eval_hits(returned: &[String], gold: &[&'static str], top_k: usize) -> HitMetrics {
    let gold_set: HashSet<&str> = gold.iter().copied().collect();
    let gold_total = gold_set.len();
    let mut hits_at_3 = 0usize;
    let mut hits_at_5 = 0usize;
    let mut hits_in_top_k = 0usize;
    let mut mrr = 0.0f64;
    let mut seen_gold: HashSet<&str> = HashSet::new();
    for (idx, label) in returned.iter().enumerate() {
        let rank = idx + 1;
        let is_gold = gold_set.contains(label.as_str());
        if is_gold {
            if mrr == 0.0 {
                mrr = 1.0 / rank as f64;
            }
            if seen_gold.insert(label.as_str()) {
                if rank <= 3 {
                    hits_at_3 += 1;
                }
                if rank <= 5 {
                    hits_at_5 += 1;
                }
                if rank <= top_k {
                    hits_in_top_k += 1;
                }
            }
        }
    }
    let returned_set: HashSet<&str> = returned.iter().map(|s| s.as_str()).collect();
    let missing_gold: Vec<String> = gold
        .iter()
        .filter(|l| !returned_set.contains(**l))
        .map(|l| (*l).to_string())
        .collect();
    let denom = gold_total.max(1) as f64;
    HitMetrics {
        gold_total,
        hits_at_3,
        hits_at_5,
        recall_at_3: hits_at_3 as f64 / denom,
        recall_at_5: hits_at_5 as f64 / denom,
        coverage_at_k: hits_in_top_k as f64 / denom,
        precision_at_k: if returned.is_empty() {
            0.0
        } else {
            hits_in_top_k as f64 / returned.len() as f64
        },
        mrr,
        missing_gold,
    }
}

fn leaked_superseded(returned: &[String]) -> Vec<String> {
    returned
        .iter()
        .filter(|l| SUPERSEDED_TARGETS.contains(&l.as_str()) || SUPERSESSION_RECORDS.contains(&l.as_str()))
        .cloned()
        .collect()
}

// ── 查询规格与执行 ──────────────────────────────────────────────────────────

#[derive(Clone)]
struct QuerySpec {
    id: &'static str,
    category: &'static str,
    description: &'static str,
    text: &'static str,
    containers: Vec<&'static str>,
    dimensions: Vec<&'static str>,
    span_days: i64,
    top_k: usize,
    order: Order,
    anchor_ns: Option<i64>,
    gold: Vec<&'static str>,
    coverage_check: bool,
    note: &'static str,
}

const CH152_ACTIVE: [&str; 7] = [
    "chu152_arrive",
    "chu152_drum_1",
    "chu152_drum_2",
    "chu152_wine",
    "chu152_gucheng",
    "chu152_ashina",
    "chu152_landlord",
];
const HANDAN_ACTIVE: [&str; 9] = [
    "chu152_arrive",
    "chu152_drum_1",
    "chu152_drum_2",
    "chu152_wine",
    "chu152_gucheng",
    "chu152_ashina",
    "chu152_landlord",
    "chu151_handan",
    "chu155_ending",
];
const NARRATIVE_HANDAN: [&str; 7] = [
    "chu152_arrive",
    "chu152_drum_1",
    "chu152_drum_2",
    "chu152_wine",
    "chu152_gucheng",
    "chu151_handan",
    "chu155_ending",
];
const FANYIN_GOLD: [&str; 4] = ["chu152_drum_1", "chu152_drum_2", "chu152_gucheng", "chu155_ending"];
const SE_GOLD: [&str; 2] = ["chu152_arrive", "chu152_wine"];

const CONSTRAINTS_ACTIVE: [&str; 9] = [
    "c_navbar_48",
    "c_auth_atomic",
    "c_creative_world",
    "c_color",
    "c_creative_style",
    "c_auth_idempotent",
    "c_grid",
    "c_test_isolation",
    "c_forget_supersede",
];
const CONSTRAINTS_WITH_SUPERSEDED: [&str; 10] = [
    "c_navbar_48",
    "c_auth_atomic",
    "c_creative_world",
    "c_navbar_44_old",
    "c_color",
    "c_creative_style",
    "c_auth_idempotent",
    "c_grid",
    "c_test_isolation",
    "c_forget_supersede",
];
const CONSTRAINTS_FLOOR_085: [&str; 3] = ["c_navbar_48", "c_auth_atomic", "c_creative_world"];

fn build_query_specs() -> Vec<QuerySpec> {
    let t152 = narr_time(152, 0);
    vec![
        QuerySpec {
            id: "zh_auth_why_atomic",
            category: "zh-coding",
            description: "认证模块为什么不用互斥锁",
            text: "认证模块 为什么 不用 互斥锁",
            containers: auth_containers(&["决策:认证模块"]),
            dimensions: vec!["地"],
            span_days: 0,
            top_k: 5,
            order: Order::RecentFirst,
            anchor_ns: Some(WALL_NOW),
            gold: vec!["auth_atomic_swap_zh"],
            coverage_check: false,
            note: "gold=作用域内最新决策（原子交换）",
        },
        QuerySpec {
            id: "zh_design_navbar",
            category: "zh-coding",
            description: "设计系统 导航栏 高度",
            text: "设计系统 导航栏",
            containers: with(&DS, &["决策:导航栏"]),
            dimensions: vec!["地"],
            span_days: 0,
            top_k: 5,
            order: Order::RecentFirst,
            anchor_ns: Some(WALL_NOW),
            gold: vec!["design_navbar_48"],
            coverage_check: false,
            note: "gold=设计评审定稿 48px 决策",
        },
        QuerySpec {
            id: "zh_creative_drum",
            category: "zh-creative",
            description: "第152回 鼓腔泛音",
            text: "鼓腔泛音",
            containers: with(&["项目:长篇小说", "第152回_鼓腔泛音"], &["写作:鼓腔泛音"]),
            dimensions: vec!["地"],
            span_days: 0,
            top_k: 5,
            order: Order::RecentFirst,
            anchor_ns: Some(t152),
            gold: vec!["chu152_drum_1", "chu152_drum_2"],
            coverage_check: false,
            note: "gold=鼓腔泛音初现+余韵两条",
        },
        QuerySpec {
            id: "en_auth_deadlock",
            category: "en-coding",
            description: "token rotation deadlock",
            text: "token rotation deadlock",
            containers: auth_containers(&["topic:deadlock"]),
            dimensions: vec!["地"],
            span_days: 0,
            top_k: 5,
            order: Order::RecentFirst,
            anchor_ns: Some(WALL_NOW),
            gold: vec!["auth_atomic_swap_en"],
            coverage_check: false,
            note: "gold=英文 token rotation deadlock 结论",
        },
        QuerySpec {
            id: "en_auth_atomic",
            category: "en-coding",
            description: "atomic swap",
            text: "atomic swap",
            containers: auth_containers(&["topic:atomic-swap"]),
            dimensions: vec!["地"],
            span_days: 0,
            top_k: 5,
            order: Order::RecentFirst,
            anchor_ns: Some(WALL_NOW),
            gold: vec!["auth_atomic_swap_en"],
            coverage_check: false,
            note: "gold=英文 atomic swap 结论（中文决策为相关干扰）",
        },
        QuerySpec {
            id: "zh_creative_drum_chrono",
            category: "control-order",
            description: "鼓腔泛音（默认 chronological 对照）",
            text: "鼓腔泛音",
            containers: with(&["项目:长篇小说", "第152回_鼓腔泛音"], &["写作:鼓腔泛音"]),
            dimensions: vec!["地"],
            span_days: 0,
            top_k: 5,
            order: Order::Chronological,
            anchor_ns: Some(t152),
            gold: vec!["chu152_drum_1", "chu152_drum_2"],
            coverage_check: false,
            note: "同一查询改用默认时间序：展示顺序对 MRR 的影响",
        },
        QuerySpec {
            id: "container_handan",
            category: "container",
            description: "容器 场景:邯郸酒肆（top_k=10）",
            text: "",
            containers: vec!["场景:邯郸酒肆"],
            dimensions: vec!["地"],
            span_days: 0,
            top_k: 10,
            order: Order::Chronological,
            anchor_ns: Some(t152),
            gold: HANDAN_ACTIVE.to_vec(),
            coverage_check: true,
            note: "gold=该容器下全部 9 条有效记忆（含 ch151/ch155）",
        },
        QuerySpec {
            id: "time_chu152",
            category: "time",
            description: "第152回 ±2 叙事日（top_k=10）",
            text: "",
            containers: vec![],
            dimensions: vec!["天"],
            span_days: 2,
            top_k: 10,
            order: Order::Chronological,
            anchor_ns: Some(t152),
            gold: CH152_ACTIVE.to_vec(),
            coverage_check: true,
            note: "gold=第152回全部 7 条有效记忆",
        },
    ]
}

#[derive(Serialize)]
struct QueryResult {
    id: &'static str,
    category: &'static str,
    description: &'static str,
    query_text: &'static str,
    containers: Vec<&'static str>,
    dimensions: Vec<&'static str>,
    span_days: i64,
    top_k: usize,
    order: &'static str,
    gold: Vec<&'static str>,
    returned: Vec<String>,
    gold_total: usize,
    hits_at_3: usize,
    hits_at_5: usize,
    recall_at_3: f64,
    recall_at_5: f64,
    coverage_at_k: f64,
    precision_at_k: f64,
    mrr: f64,
    missing_gold: Vec<String>,
    superseded_leaks: Vec<String>,
    pass: bool,
    note: &'static str,
}

fn run_query(corpus: &Corpus, spec: &QuerySpec) -> QueryResult {
    corpus.store.clear_recall_boost();
    let query = Query {
        text: spec.text.to_string(),
        context_time: TimeStamp {
            absolute_ns: spec.anchor_ns.unwrap_or(WALL_NOW),
            precision: PRECISION_CONTEXT.to_string(),
            ..Default::default()
        },
        context_space: SpatialCoord {
            containers: spec.containers.iter().map(|c| c.to_string()).collect(),
            ..Default::default()
        },
        body_state: None,
    };
    let dims: Vec<String> = spec.dimensions.iter().map(|d| d.to_string()).collect();
    let window = recall_multidimensional_with_options(
        &corpus.store,
        &query,
        spec.top_k,
        spec.span_days,
        0.0,
        &dims,
        spec.order,
        spec.anchor_ns,
        false,
    );
    let returned = corpus.labels(&window.memories);
    let m = eval_hits(&returned, &spec.gold, spec.top_k);
    let leaks = leaked_superseded(&returned);
    let pass = leaks.is_empty()
        && if spec.coverage_check {
            m.coverage_at_k >= 1.0 - 1e-9
        } else {
            m.recall_at_5 >= 1.0 - 1e-9
        };
    QueryResult {
        id: spec.id,
        category: spec.category,
        description: spec.description,
        query_text: spec.text,
        containers: spec.containers.clone(),
        dimensions: spec.dimensions.clone(),
        span_days: spec.span_days,
        top_k: spec.top_k,
        order: spec.order.as_str(),
        gold: spec.gold.clone(),
        returned,
        gold_total: m.gold_total,
        hits_at_3: m.hits_at_3,
        hits_at_5: m.hits_at_5,
        recall_at_3: m.recall_at_3,
        recall_at_5: m.recall_at_5,
        coverage_at_k: m.coverage_at_k,
        precision_at_k: m.precision_at_k,
        mrr: m.mrr,
        missing_gold: m.missing_gold,
        superseded_leaks: leaks,
        pass,
        note: spec.note,
    }
}

// ── 约束层召回 ──────────────────────────────────────────────────────────────

#[derive(Clone)]
struct ConstraintSpec {
    id: &'static str,
    description: &'static str,
    min_floor: f32,
    top_k: usize,
    include_superseded: bool,
    expected_returned: usize,
    expected_total: usize,
    expected_truncated: bool,
    expect_superseded_present: bool,
    gold: Vec<&'static str>,
}

fn build_constraint_specs() -> Vec<ConstraintSpec> {
    vec![
        ConstraintSpec {
            id: "constraints_default",
            description: "默认约束召回（min_floor=0.5, top_k=64, 排除 superseded）",
            min_floor: 0.5,
            top_k: 64,
            include_superseded: false,
            expected_returned: 9,
            expected_total: 9,
            expected_truncated: false,
            expect_superseded_present: false,
            gold: CONSTRAINTS_ACTIVE.to_vec(),
        },
        ConstraintSpec {
            id: "constraints_include_superseded",
            description: "约束召回 include_superseded=true（含被取代的 44px 旧规则）",
            min_floor: 0.5,
            top_k: 64,
            include_superseded: true,
            expected_returned: 10,
            expected_total: 10,
            expected_truncated: false,
            expect_superseded_present: true,
            gold: CONSTRAINTS_WITH_SUPERSEDED.to_vec(),
        },
        ConstraintSpec {
            id: "constraints_min_floor_085",
            description: "min_floor=0.85 过滤（仅高优先级约束）",
            min_floor: 0.85,
            top_k: 64,
            include_superseded: false,
            expected_returned: 3,
            expected_total: 3,
            expected_truncated: false,
            expect_superseded_present: false,
            gold: CONSTRAINTS_FLOOR_085.to_vec(),
        },
        ConstraintSpec {
            id: "constraints_top_k_3",
            description: "top_k=3 截断：截断元信息可见（total=9, truncated=true）",
            min_floor: 0.5,
            top_k: 3,
            include_superseded: false,
            expected_returned: 3,
            expected_total: 9,
            expected_truncated: true,
            expect_superseded_present: false,
            gold: CONSTRAINTS_FLOOR_085.to_vec(),
        },
    ]
}

#[derive(Serialize)]
struct ConstraintCase {
    id: &'static str,
    description: &'static str,
    min_floor: f32,
    top_k: usize,
    include_superseded: bool,
    returned: Vec<String>,
    returned_count: usize,
    total: usize,
    truncated: bool,
    expected_returned: usize,
    expected_total: usize,
    expected_truncated: bool,
    all_constraints: bool,
    non_constraint_leaks: Vec<String>,
    superseded_returned: Vec<String>,
    gold_total: usize,
    gold_recall: f64,
    missing_gold: Vec<String>,
    omitted: usize,
    pass: bool,
}

fn run_constraint_case(corpus: &Corpus, spec: &ConstraintSpec) -> ConstraintCase {
    let req = ConstraintRecallRequest {
        min_floor: spec.min_floor,
        top_k: spec.top_k,
    };
    let result = recall_constraints_with_meta_opts(&corpus.store, &req, spec.include_superseded);
    let returned = corpus.labels(&result.memories);
    let non_constraint_leaks: Vec<String> = result
        .memories
        .iter()
        .filter(|m| !m.is_constraint())
        .map(|m| corpus.label(&m.id.to_string()))
        .collect();
    let superseded_returned: Vec<String> = returned
        .iter()
        .filter(|l| SUPERSEDED_TARGETS.contains(&l.as_str()))
        .cloned()
        .collect();
    let m = eval_hits(&returned, &spec.gold, spec.top_k);
    let counts_ok = returned.len() == spec.expected_returned
        && result.total == spec.expected_total
        && result.truncated == spec.expected_truncated;
    let superseded_ok = if spec.expect_superseded_present {
        superseded_returned.iter().any(|l| l == "c_navbar_44_old")
    } else {
        superseded_returned.is_empty()
    };
    let pass = counts_ok && non_constraint_leaks.is_empty() && superseded_ok && m.coverage_at_k >= 1.0 - 1e-9;
    let omitted = result.total.saturating_sub(returned.len());
    ConstraintCase {
        id: spec.id,
        description: spec.description,
        min_floor: spec.min_floor,
        top_k: spec.top_k,
        include_superseded: spec.include_superseded,
        returned_count: returned.len(),
        returned,
        total: result.total,
        truncated: result.truncated,
        expected_returned: spec.expected_returned,
        expected_total: spec.expected_total,
        expected_truncated: spec.expected_truncated,
        all_constraints: non_constraint_leaks.is_empty(),
        non_constraint_leaks,
        superseded_returned,
        gold_total: m.gold_total,
        gold_recall: m.coverage_at_k,
        missing_gold: m.missing_gold,
        omitted,
        pass,
    }
}

// ── Supersession 默认排除 / include_superseded ─────────────────────────────

#[derive(Clone)]
struct SupersessionSpec {
    id: &'static str,
    description: &'static str,
    containers: Vec<&'static str>,
    top_k: usize,
    anchor_ns: i64,
    include_superseded: bool,
    expected_targets: Vec<&'static str>,
    expected_records: Vec<&'static str>,
}

fn build_supersession_specs() -> Vec<SupersessionSpec> {
    vec![
        SupersessionSpec {
            id: "auth_default_excludes",
            description: "认证容器召回默认排除被取代目标与 supersession 记录",
            containers: with(&["module:auth", "topic:token-rotation"], &[]),
            top_k: 30,
            anchor_ns: WALL_NOW,
            include_superseded: false,
            expected_targets: vec![],
            expected_records: vec![],
        },
        SupersessionSpec {
            id: "auth_include_superseded",
            description: "认证容器召回 include_superseded=true 返回历史目标与记录",
            containers: with(&["module:auth", "topic:token-rotation"], &[]),
            top_k: 30,
            anchor_ns: WALL_NOW,
            include_superseded: true,
            expected_targets: vec!["auth_mutex_old", "auth_deadlock_en_old"],
            expected_records: vec!["sup_auth_mutex", "sup_auth_deadlock_en"],
        },
        SupersessionSpec {
            id: "creative_default_excludes",
            description: "第152回容器召回默认排除旧稿与 supersession 记录",
            containers: vec!["第152回_鼓腔泛音"],
            top_k: 30,
            anchor_ns: narr_time(152, 0),
            include_superseded: false,
            expected_targets: vec![],
            expected_records: vec![],
        },
        SupersessionSpec {
            id: "creative_include_superseded",
            description: "第152回容器 include_superseded=true 返回旧稿与记录",
            containers: vec!["第152回_鼓腔泛音"],
            top_k: 30,
            anchor_ns: narr_time(152, 0),
            include_superseded: true,
            expected_targets: vec!["chu152_draft_old"],
            expected_records: vec!["sup_chu152_draft"],
        },
    ]
}

#[derive(Serialize)]
struct SupersessionCase {
    id: &'static str,
    description: &'static str,
    include_superseded: bool,
    top_k: usize,
    returned_count: usize,
    targets_present: Vec<&'static str>,
    records_present: Vec<&'static str>,
    expected_targets: Vec<&'static str>,
    expected_records: Vec<&'static str>,
    pass: bool,
}

fn run_supersession_case(corpus: &Corpus, spec: &SupersessionSpec) -> SupersessionCase {
    corpus.store.clear_recall_boost();
    let query = Query {
        text: String::new(),
        context_time: TimeStamp {
            absolute_ns: spec.anchor_ns,
            precision: PRECISION_CONTEXT.to_string(),
            ..Default::default()
        },
        context_space: SpatialCoord {
            containers: spec.containers.iter().map(|c| c.to_string()).collect(),
            ..Default::default()
        },
        body_state: None,
    };
    let dims = vec!["地".to_string()];
    let window = recall_multidimensional_with_options(
        &corpus.store,
        &query,
        spec.top_k,
        0,
        0.0,
        &dims,
        Order::Chronological,
        Some(spec.anchor_ns),
        spec.include_superseded,
    );
    let returned = corpus.labels(&window.memories);
    let targets_present: Vec<&'static str> = SUPERSEDED_TARGETS
        .iter()
        .filter(|l| returned.iter().any(|r| r == *l))
        .copied()
        .collect();
    let records_present: Vec<&'static str> = SUPERSESSION_RECORDS
        .iter()
        .filter(|l| returned.iter().any(|r| r == *l))
        .copied()
        .collect();
    let pass = if spec.include_superseded {
        spec.expected_targets.iter().all(|l| targets_present.contains(l))
            && spec.expected_records.iter().all(|l| records_present.contains(l))
    } else {
        targets_present.is_empty() && records_present.is_empty()
    };
    SupersessionCase {
        id: spec.id,
        description: spec.description,
        include_superseded: spec.include_superseded,
        top_k: spec.top_k,
        returned_count: returned.len(),
        targets_present,
        records_present,
        expected_targets: spec.expected_targets.clone(),
        expected_records: spec.expected_records.clone(),
        pass,
    }
}

// ── 叙事 / 感官 / top_k / forget / decay / supersede API / 确定性 ───────────

#[derive(Serialize)]
struct NarrativeResult {
    id: &'static str,
    api: &'static str,
    description: &'static str,
    persons: Vec<&'static str>,
    locations: Vec<&'static str>,
    narrative_span_days: i64,
    top_k: usize,
    gold: Vec<&'static str>,
    returned: Vec<String>,
    gold_total: usize,
    recall_at_3: f64,
    recall_at_5: f64,
    coverage_at_k: f64,
    mrr: f64,
    missing_gold: Vec<String>,
    superseded_leaks: Vec<String>,
    constraint_leaks: Vec<String>,
    pass: bool,
}

fn run_narrative(corpus: &Corpus) -> NarrativeResult {
    corpus.store.clear_recall_boost();
    let req = NarrativeRecallRequest {
        persons: vec!["桑安歌".into()],
        locations: vec!["邯郸酒肆".into()],
        objects: vec![],
        narrative_span_days: 30,
        chapter_span: 0,
        top_k: 10,
        dimensions: vec!["地".into()],
    };
    let window = recall_narrative_with_options(&corpus.store, &req, false);
    let returned = corpus.labels(&window.memories);
    let gold = NARRATIVE_HANDAN.to_vec();
    let m = eval_hits(&returned, &gold, 10);
    let leaks = leaked_superseded(&returned);
    let constraint_leaks: Vec<String> = window
        .memories
        .iter()
        .filter(|mem| mem.is_constraint())
        .map(|mem| corpus.label(&mem.id.to_string()))
        .collect();
    let pass = leaks.is_empty() && constraint_leaks.is_empty() && m.coverage_at_k >= 1.0 - 1e-9;
    NarrativeResult {
        id: "narrative_handan",
        api: "recall_narrative_with_options",
        description: "叙事召回：人物=桑安歌 场景=邯郸酒肆 ±30 叙事日",
        persons: vec!["桑安歌"],
        locations: vec!["邯郸酒肆"],
        narrative_span_days: 30,
        top_k: 10,
        gold,
        returned,
        gold_total: m.gold_total,
        recall_at_3: m.recall_at_3,
        recall_at_5: m.recall_at_5,
        coverage_at_k: m.coverage_at_k,
        mrr: m.mrr,
        missing_gold: m.missing_gold,
        superseded_leaks: leaks,
        constraint_leaks,
        pass,
    }
}

#[derive(Serialize)]
struct SensoryResult {
    id: &'static str,
    api: &'static str,
    description: &'static str,
    senses: Vec<&'static str>,
    top_k: usize,
    gold: Vec<&'static str>,
    returned: Vec<String>,
    gold_total: usize,
    recall_at_3: f64,
    recall_at_5: f64,
    coverage_at_k: f64,
    mrr: f64,
    missing_gold: Vec<String>,
    superseded_leaks: Vec<String>,
    pass: bool,
}

fn run_sensory(
    corpus: &Corpus,
    id: &'static str,
    description: &'static str,
    senses: &[&'static str],
    gold: &[&'static str],
) -> SensoryResult {
    corpus.store.clear_recall_boost();
    let req = SensoryRecallRequest {
        senses: senses.iter().map(|s| s.to_string()).collect(),
        top_k: 5,
        narrative_span_days: 0,
    };
    let hits = recall_sensory_with_options(&corpus.store, &req, false);
    let returned = corpus.labels(&hits);
    let m = eval_hits(&returned, gold, 5);
    let leaks = leaked_superseded(&returned);
    let pass = leaks.is_empty() && m.recall_at_5 >= 1.0 - 1e-9;
    SensoryResult {
        id,
        api: "recall_sensory_with_options",
        description,
        senses: senses.to_vec(),
        top_k: 5,
        gold: gold.to_vec(),
        returned,
        gold_total: m.gold_total,
        recall_at_3: m.recall_at_3,
        recall_at_5: m.recall_at_5,
        coverage_at_k: m.coverage_at_k,
        mrr: m.mrr,
        missing_gold: m.missing_gold,
        superseded_leaks: leaks,
        pass,
    }
}

#[derive(Serialize)]
struct TopKResult {
    requested_top_k: usize,
    returned: usize,
    candidates_at_top_k_64: usize,
    returned_labels: Vec<String>,
    pass: bool,
}

fn run_top_k(corpus: &Corpus) -> TopKResult {
    corpus.store.clear_recall_boost();
    let query = Query {
        text: String::new(),
        context_time: TimeStamp {
            absolute_ns: WALL_NOW,
            precision: PRECISION_CONTEXT.to_string(),
            ..Default::default()
        },
        context_space: SpatialCoord {
            containers: DS.iter().map(|c| c.to_string()).collect(),
            ..Default::default()
        },
        body_state: None,
    };
    let dims = vec!["地".to_string()];
    let w3 = recall_multidimensional_with_options(
        &corpus.store,
        &query,
        3,
        0,
        0.0,
        &dims,
        Order::RecentFirst,
        Some(WALL_NOW),
        false,
    );
    let w64 = recall_multidimensional_with_options(
        &corpus.store,
        &query,
        64,
        0,
        0.0,
        &dims,
        Order::RecentFirst,
        Some(WALL_NOW),
        false,
    );
    let returned_labels = corpus.labels(&w3.memories);
    let returned = returned_labels.len();
    let candidates = w64.memories.len();
    TopKResult {
        requested_top_k: 3,
        returned,
        candidates_at_top_k_64: candidates,
        returned_labels,
        pass: returned == 3 && candidates > 3,
    }
}

#[derive(Serialize)]
struct ForgetResult {
    target: &'static str,
    before_count: usize,
    after_count: usize,
    found_before: bool,
    forget_returned_true: bool,
    found_after: bool,
    recall_before: Vec<String>,
    recall_after: Vec<String>,
    sensory_before: Vec<String>,
    sensory_after: Vec<String>,
    second_forget_returned: bool,
    pass: bool,
}

fn run_forget(corpus: &Corpus) -> ForgetResult {
    let target = "forget_target";
    let id = corpus.id(target);
    corpus.store.clear_recall_boost();
    let before_count = corpus.store.count();
    let found_before = corpus.store.get_by_id(&id).is_some();
    let container_ids = |store: &Store| -> Vec<String> {
        let q = Query {
            text: String::new(),
            context_time: TimeStamp {
                absolute_ns: WALL_NOW,
                precision: PRECISION_CONTEXT.to_string(),
                ..Default::default()
            },
            context_space: SpatialCoord {
                containers: vec!["tmp:forget".into()],
                ..Default::default()
            },
            body_state: None,
        };
        let w = recall_multidimensional_with_options(
            store,
            &q,
            5,
            0,
            0.0,
            &["地".to_string()],
            Order::RecentFirst,
            Some(WALL_NOW),
            false,
        );
        w.memories.iter().map(|m| m.id.to_string()).collect()
    };
    let sensory_ids = |store: &Store| -> Vec<String> {
        let req = SensoryRecallRequest {
            senses: vec!["待清理".into()],
            top_k: 5,
            narrative_span_days: 0,
        };
        recall_sensory_with_options(store, &req, false)
            .iter()
            .map(|m| m.id.to_string())
            .collect()
    };
    let labels_of = |ids: Vec<String>| -> Vec<String> {
        corpus.labels(
            &ids.iter()
                .filter_map(|id| corpus.store.get_by_id(id))
                .collect::<Vec<_>>(),
        )
    };
    let recall_before = labels_of(container_ids(&corpus.store));
    let sensory_before = labels_of(sensory_ids(&corpus.store));
    let forget_returned_true = corpus.store.forget(&id).unwrap_or(false);
    let after_count = corpus.store.count();
    let found_after = corpus.store.get_by_id(&id).is_some();
    let recall_after = labels_of(container_ids(&corpus.store));
    let sensory_after = labels_of(sensory_ids(&corpus.store));
    let second_forget_returned = corpus.store.forget(&id).unwrap_or(false);
    let pass = found_before
        && forget_returned_true
        && !found_after
        && !second_forget_returned
        && after_count + 1 == before_count
        && recall_before.iter().any(|l| l == target)
        && !recall_after.iter().any(|l| l == target)
        && recall_after.is_empty()
        && sensory_before.iter().any(|l| l == target)
        && !sensory_after.iter().any(|l| l == target);
    ForgetResult {
        target,
        before_count,
        after_count,
        found_before,
        forget_returned_true,
        found_after,
        recall_before,
        recall_after,
        sensory_before,
        sensory_after,
        second_forget_returned,
        pass,
    }
}

#[derive(Serialize)]
struct DecayResult {
    constraint_label: &'static str,
    constraint_floor: f32,
    constraint_energy_before: f32,
    constraint_energy_after: f32,
    constraint_type_preserved: bool,
    narrative_label: &'static str,
    narrative_energy_before: f32,
    narrative_energy_after: f32,
    pass: bool,
}

fn run_decay(corpus: &Corpus) -> DecayResult {
    let c_label = "c_navbar_48";
    let n_label = "auth_atomic_swap_zh";
    let c_id = corpus.id(c_label);
    let n_id = corpus.id(n_label);
    let c_before = corpus.store.get_by_id(&c_id).expect("constraint exists");
    let n_before = corpus.store.get_by_id(&n_id).expect("narrative exists");
    let constraint_energy_before = c_before.potential_energy;
    let constraint_floor = c_before.energy_floor;
    let narrative_energy_before = n_before.potential_energy;
    corpus.store.decay_all_narrative(WALL_NOW).expect("decay_all_narrative");
    let c_after = corpus.store.get_by_id(&c_id).expect("constraint still exists");
    let n_after = corpus.store.get_by_id(&n_id).expect("narrative still exists");
    let constraint_energy_after = c_after.potential_energy;
    let narrative_energy_after = n_after.potential_energy;
    let constraint_type_preserved = c_after.memory_type == MemoryType::Constraint;
    let pass = constraint_type_preserved
        && constraint_energy_after + 1e-6 >= constraint_floor
        && (narrative_energy_after - narrative_energy_before).abs() > 1e-4
        && narrative_energy_after < narrative_energy_before;
    DecayResult {
        constraint_label: c_label,
        constraint_floor,
        constraint_energy_before,
        constraint_energy_after,
        constraint_type_preserved,
        narrative_label: n_label,
        narrative_energy_before,
        narrative_energy_after,
        pass,
    }
}

#[derive(Serialize, Clone)]
struct Check {
    name: &'static str,
    passed: bool,
    detail: String,
}

fn check_supersede_api(corpus: &Corpus) -> Vec<Check> {
    let mut checks = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for (target, sup_label, _reason) in SUPERSEDE_PLAN {
        let target_id = corpus.id(target);
        let expected_sup_id = corpus.id(sup_label);
        match corpus.store.superseded_by(&target_id) {
            Some(sid) if sid == expected_sup_id => {}
            other => missing.push(format!("{target} -> {other:?} (expected {expected_sup_id})")),
        }
        if corpus.store.get_by_id(&expected_sup_id).is_none() {
            missing.push(format!("supersession record {sup_label} not stored"));
        }
    }
    checks.push(Check {
        name: "supersede_map_and_records",
        passed: missing.is_empty(),
        detail: if missing.is_empty() {
            format!("{} 条 supersede 关系与记录均已原子写入", SUPERSEDE_PLAN.len())
        } else {
            missing.join("; ")
        },
    });
    let fake_id = deterministic_ulid(90_000).to_string();
    let mut fake_sup = Memory::from_text("[SUPERSEDED missing] dummy");
    fake_sup.id = deterministic_ulid(90_001);
    fake_sup.memory_type = MemoryType::Supersession;
    fake_sup.space.containers = vec!["__supersession__".into()];
    let before = corpus.store.count();
    let res = corpus.store.supersede(&fake_id, &fake_sup);
    let after = corpus.store.count();
    let passed = matches!(res, Ok(false)) && before == after;
    checks.push(Check {
        name: "supersede_missing_target_returns_false",
        passed,
        detail: format!(
            "result_is_ok_false={}, count {} -> {}",
            matches!(res, Ok(false)),
            before,
            after
        ),
    });
    checks
}

#[derive(Serialize)]
struct DeterminismResult {
    pass: bool,
    compared: usize,
    mismatches: Vec<String>,
}

fn snapshot(corpus: &Corpus, qspecs: &[QuerySpec], cspecs: &[ConstraintSpec]) -> Vec<String> {
    let mut out = Vec::new();
    for s in qspecs {
        let r = run_query(corpus, s);
        out.push(format!(
            "query:{}|{}|{:.6}|{:.6}",
            r.id,
            r.returned.join(","),
            r.recall_at_5,
            r.mrr
        ));
    }
    for s in cspecs {
        let r = run_constraint_case(corpus, s);
        out.push(format!(
            "constraints:{}|{}|{}|{}",
            r.id,
            r.returned.join(","),
            r.total,
            r.truncated
        ));
    }
    let n = run_narrative(corpus);
    out.push(format!("narrative|{}", n.returned.join(",")));
    let f = run_sensory(corpus, "sensory_fanyin", "泛音", &["泛音"], &FANYIN_GOLD);
    out.push(format!("sensory:{}|{}", f.id, f.returned.join(",")));
    let se = run_sensory(corpus, "sensory_se", "涩", &["涩"], &SE_GOLD);
    out.push(format!("sensory:{}|{}", se.id, se.returned.join(",")));
    out
}

fn check_determinism(corpus: &Corpus, qspecs: &[QuerySpec], cspecs: &[ConstraintSpec]) -> DeterminismResult {
    let first = snapshot(corpus, qspecs, cspecs);
    let second = snapshot(corpus, qspecs, cspecs);
    let mut mismatches = Vec::new();
    for (i, (a, b)) in first.iter().zip(second.iter()).enumerate() {
        if a != b {
            mismatches.push(format!("#{i}: first={a} second={b}"));
        }
    }
    if first.len() != second.len() {
        mismatches.push(format!("length differs: {} vs {}", first.len(), second.len()));
    }
    DeterminismResult {
        pass: mismatches.is_empty(),
        compared: first.len(),
        mismatches,
    }
}

// ── 语料统计 ────────────────────────────────────────────────────────────────

#[derive(Serialize, Clone)]
struct ContainerRow {
    name: String,
    count: usize,
}

#[derive(Serialize)]
struct CorpusStats {
    total: usize,
    constraint_count: usize,
    narrative_count: usize,
    supersession_count: usize,
    highfloor_narrative_count: usize,
    precision_narrative_count: usize,
    precision_wallclock_count: usize,
    distinct_containers: usize,
    db_file_bytes: u64,
    bincode_bytes_estimate: usize,
    memory_bytes_estimate: usize,
    count_after_forget: usize,
    top_containers: Vec<ContainerRow>,
}

fn corpus_stats(corpus: &Corpus) -> CorpusStats {
    let all = corpus.store.all();
    let constraint_count = all.iter().filter(|m| m.memory_type == MemoryType::Constraint).count();
    let narrative_count = all.iter().filter(|m| m.memory_type == MemoryType::Narrative).count();
    let supersession_count = all.iter().filter(|m| m.memory_type == MemoryType::Supersession).count();
    let highfloor_narrative_count = all
        .iter()
        .filter(|m| m.memory_type == MemoryType::Narrative && m.energy_floor >= 0.5)
        .count();
    let precision_narrative_count = all.iter().filter(|m| m.time.precision == PRECISION_NARRATIVE).count();
    let precision_wallclock_count = all.iter().filter(|m| m.time.precision == PRECISION_WALLCLOCK).count();
    let mut containers = corpus.store.container_distribution();
    containers.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    let top_containers = containers
        .iter()
        .take(10)
        .map(|c| ContainerRow {
            name: c.name.clone(),
            count: c.count,
        })
        .collect();
    let db_file_bytes = fs::metadata(corpus.store.db_path()).map(|m| m.len()).unwrap_or(0);
    CorpusStats {
        total: all.len(),
        constraint_count,
        narrative_count,
        supersession_count,
        highfloor_narrative_count,
        precision_narrative_count,
        precision_wallclock_count,
        distinct_containers: corpus.store.distinct_container_count(),
        db_file_bytes,
        bincode_bytes_estimate: corpus.store.bincode_bytes_estimate(),
        memory_bytes_estimate: corpus.store.memory_bytes_estimate(),
        count_after_forget: all.len(),
        top_containers,
    }
}

// ── 延迟测量 ────────────────────────────────────────────────────────────────

#[derive(Serialize, Clone)]
struct LatencyStats {
    op: &'static str,
    iterations: usize,
    p50_us: f64,
    p95_us: f64,
    mean_us: f64,
    min_us: f64,
    max_us: f64,
}

fn summarize_latency(op: &'static str, mut samples: Vec<u64>) -> LatencyStats {
    samples.sort_unstable();
    let n = samples.len();
    let pct = |p: f64| -> f64 {
        if n == 0 {
            return 0.0;
        }
        let idx = (((n - 1) as f64) * p).round() as usize;
        samples[idx.min(n - 1)] as f64 / 1000.0
    };
    let mean_ns = if n == 0 {
        0.0
    } else {
        samples.iter().map(|x| *x as f64).sum::<f64>() / n as f64
    };
    LatencyStats {
        op,
        iterations: n,
        p50_us: pct(0.50),
        p95_us: pct(0.95),
        mean_us: mean_ns / 1000.0,
        min_us: samples.first().copied().unwrap_or(0) as f64 / 1000.0,
        max_us: samples.last().copied().unwrap_or(0) as f64 / 1000.0,
    }
}

fn run_latency(root: &Path, iterations: usize) -> Vec<LatencyStats> {
    let dir = root.join("latency");
    let corpus = build_corpus(&dir);
    let store = &corpus.store;
    let mut out = Vec::new();

    // 1) memorize (Store::put)
    let n_put = iterations;
    let mut put_mems: Vec<Memory> = Vec::with_capacity(n_put);
    for i in 0..n_put {
        let mut m = Memory::from_text(&format!("latency memorize item {i}：认证模块 token 轮换 观测记录。"));
        m.id = deterministic_ulid(10_000 + i as u64);
        m.time.absolute_ns = WALL_BASE + (i as i64 % 20) * DAY + 2 * HOUR;
        m.time.precision = PRECISION_WALLCLOCK.to_string();
        m.space.containers = vec!["bench:latency".into(), "project:taodb".into()];
        m.potential_energy = 0.4;
        m.memory_type = MemoryType::Narrative;
        put_mems.push(m);
    }
    let mut samples = Vec::with_capacity(n_put);
    for m in &put_mems {
        let t = Instant::now();
        store.put(m).expect("latency put");
        samples.push(t.elapsed().as_nanos() as u64);
    }
    out.push(summarize_latency("memorize (Store::put)", samples));

    // 2) recall
    let latency_query = Query {
        text: "认证模块 为什么 不用 互斥锁".into(),
        context_time: TimeStamp {
            absolute_ns: WALL_NOW,
            precision: PRECISION_CONTEXT.to_string(),
            ..Default::default()
        },
        context_space: SpatialCoord {
            containers: auth_containers(&["决策:认证模块"])
                .into_iter()
                .map(|c| c.to_string())
                .collect(),
            ..Default::default()
        },
        body_state: None,
    };
    let dims = vec!["地".to_string()];
    let mut samples = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        store.clear_recall_boost();
        let t = Instant::now();
        let w = recall_multidimensional_with_options(
            store,
            &latency_query,
            5,
            0,
            0.0,
            &dims,
            Order::RecentFirst,
            Some(WALL_NOW),
            false,
        );
        black_box(&w);
        samples.push(t.elapsed().as_nanos() as u64);
    }
    out.push(summarize_latency(
        "recall (recall_multidimensional_with_options)",
        samples,
    ));

    // 3) constraints
    let creq = ConstraintRecallRequest {
        min_floor: 0.5,
        top_k: 64,
    };
    let mut samples = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let t = Instant::now();
        let r = recall_constraints_with_meta_opts(store, &creq, false);
        black_box(&r);
        samples.push(t.elapsed().as_nanos() as u64);
    }
    out.push(summarize_latency(
        "constraints (recall_constraints_with_meta_opts)",
        samples,
    ));

    // 4) sensory
    let sreq = SensoryRecallRequest {
        senses: vec!["泛音".into()],
        top_k: 5,
        narrative_span_days: 0,
    };
    let mut samples = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let t = Instant::now();
        let r = recall_sensory_with_options(store, &sreq, false);
        black_box(&r);
        samples.push(t.elapsed().as_nanos() as u64);
    }
    out.push(summarize_latency("sensory (recall_sensory_with_options)", samples));

    // 5) forget
    let n_forget = (iterations / 2).max(1);
    let mut forget_ids: Vec<String> = Vec::with_capacity(n_forget);
    for i in 0..n_forget {
        let mut m = Memory::from_text(&format!("latency forget target {i}"));
        m.id = deterministic_ulid(20_000 + i as u64);
        m.time.absolute_ns = WALL_BASE + DAY;
        m.time.precision = PRECISION_WALLCLOCK.to_string();
        m.space.containers = vec!["bench:latency".into()];
        m.senses = vec![SenseAnchor {
            kind: "触觉".into(),
            impression: "待删".into(),
            intensity: 0.5,
            source: None,
        }];
        m.potential_energy = 0.4;
        store.put(&m).expect("latency forget seed");
        forget_ids.push(m.id.to_string());
    }
    let mut samples = Vec::with_capacity(n_forget);
    let mut forget_ok = true;
    for id in &forget_ids {
        let t = Instant::now();
        let ok = store.forget(id).expect("latency forget");
        black_box(ok);
        samples.push(t.elapsed().as_nanos() as u64);
        forget_ok &= ok;
    }
    if !forget_ok {
        eprintln!("[bench] warning: some latency forget calls returned false");
    }
    out.push(summarize_latency("forget (Store::forget)", samples));

    // 6) supersede（附加观察）
    let n_sup = (iterations / 2).max(1);
    let mut sup_pairs: Vec<(String, Memory)> = Vec::with_capacity(n_sup);
    for i in 0..n_sup {
        let mut m = Memory::from_text(&format!("latency supersede target {i}"));
        m.id = deterministic_ulid(30_000 + i as u64);
        m.time.absolute_ns = WALL_BASE + 2 * DAY;
        m.time.precision = PRECISION_WALLCLOCK.to_string();
        m.space.containers = vec!["bench:latency".into()];
        m.potential_energy = 0.4;
        let target_id = m.id.to_string();
        let mut sup = Memory::from_text(&format!(
            "[SUPERSEDED {target_id}] latency supersede target {i} | REASON: bench"
        ));
        sup.id = deterministic_ulid(40_000 + i as u64);
        sup.time = m.time.clone();
        sup.space.containers = vec!["__supersession__".into(), "bench:latency".into()];
        sup.memory_type = MemoryType::Supersession;
        sup.potential_energy = 0.3;
        sup.energy_floor = 0.3;
        store.put(&m).expect("latency supersede seed");
        sup_pairs.push((target_id, sup));
    }
    let mut samples = Vec::with_capacity(n_sup);
    let mut sup_ok = true;
    for (target_id, sup) in &sup_pairs {
        let t = Instant::now();
        let ok = store.supersede(target_id, sup).expect("latency supersede");
        black_box(ok);
        samples.push(t.elapsed().as_nanos() as u64);
        sup_ok &= ok;
    }
    if !sup_ok {
        eprintln!("[bench] warning: some latency supersede calls returned false");
    }
    out.push(summarize_latency("supersede (Store::supersede, 附加)", samples));

    // 7) decay_all_narrative（附加观察）
    let n_decay = (iterations / 10).max(1);
    let mut samples = Vec::with_capacity(n_decay);
    for _ in 0..n_decay {
        let t = Instant::now();
        store.decay_all_narrative(WALL_NOW).expect("latency decay");
        samples.push(t.elapsed().as_nanos() as u64);
    }
    out.push(summarize_latency("decay (Store::decay_all_narrative, 附加)", samples));

    out
}

// ── CLI / 输出 ──────────────────────────────────────────────────────────────

struct Args {
    date: String,
    out_dir: PathBuf,
    stdout: bool,
    stdout_json: bool,
    iterations: usize,
    help: bool,
}

fn parse_args() -> Args {
    let mut a = Args {
        date: std::env::var("TAODB_BENCH_DATE")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| chrono::Local::now().format("%Y-%m-%d").to_string()),
        out_dir: PathBuf::from("benchmarks"),
        stdout: false,
        stdout_json: false,
        iterations: 200,
        help: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--date" => {
                a.date = it.next().expect("--date requires YYYY-MM-DD");
            }
            "--out-dir" => {
                a.out_dir = PathBuf::from(it.next().expect("--out-dir requires a path"));
            }
            "--stdout" => a.stdout = true,
            "--stdout-json" => a.stdout_json = true,
            "--iterations" => {
                a.iterations = it
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .filter(|n| *n > 0)
                    .expect("--iterations requires a positive integer");
            }
            "--help" | "-h" => a.help = true,
            other => {
                eprintln!("unknown argument: {other}");
                a.help = true;
            }
        }
    }
    a
}

fn print_help() {
    println!(
        "
bench_baseline — taodb B-lite 可复现基线基准（L2 组件级）

用法：
  cargo run --release --example bench_baseline -- [选项]

选项：
  --date YYYY-MM-DD     输出文件名中的日期（默认今天；也可用 TAODB_BENCH_DATE）
  --out-dir DIR         输出目录（默认 benchmarks）
  --iterations N        延迟测量基础迭代次数（默认 200；forget/supersede=N/2，decay=N/10）
  --stdout              只把 Markdown 打印到 stdout（不写文件）
  --stdout-json         只把 JSON 打印到 stdout（不写文件）
  --help, -h            显示本帮助

默认产物：
  benchmarks/baseline-<date>.md
  benchmarks/baseline-<date>.json
"
    );
}

#[derive(Serialize)]
struct Meta {
    date: String,
    tool_version: &'static str,
    profile: &'static str,
    command: String,
    iterations: usize,
    platform: String,
    kind: &'static str,
}

#[derive(Serialize)]
struct Summary {
    checks_total: usize,
    checks_passed: usize,
    checks_failed: usize,
    failed: Vec<String>,
    all_passed: bool,
}

#[derive(Serialize)]
struct Report {
    meta: Meta,
    summary: Summary,
    corpus: CorpusStats,
    queries: Vec<QueryResult>,
    narrative: NarrativeResult,
    sensory: Vec<SensoryResult>,
    constraints: Vec<ConstraintCase>,
    supersession: Vec<SupersessionCase>,
    top_k: TopKResult,
    forget: ForgetResult,
    decay: DecayResult,
    determinism: DeterminismResult,
    latency: Vec<LatencyStats>,
    checks: Vec<Check>,
    notes: Vec<&'static str>,
}

const NOTES: [&str; 10] = [
    "语料为固定合成数据：时间戳与 ULID 均为常量/确定性序号，无随机数、无网络、无外部服务。",
    "相关性查询（中文/英文/创作）模拟 agent 携带作用域容器提示（containers）并显式使用 order=recent_first；gold 为对应作用域内最新的决策/结论证据。",
    "taodb Core 不做语义理解；这些指标衡量当前公开 API 的容器/时间/轻量词法组合检索，不代表通用语义 QA、不是 SOTA，也不可与 LoCoMo/LongMemEval 等端到端基准直接比较。",
    "默认输出顺序为 chronological（顺序即因果）；control-order 查询展示同一查询在默认时间序下 MRR 的变化。",
    "control-order 查询（默认 chronological）仅用于对照展示时间序对 MRR/Recall@3 的影响；其 PASS 仅表示 gold 仍在 top5 内，不代表排序质量。",
    "supersede 默认排除被取代目标与 supersession 记录；include_superseded=true 才可见历史（约束层仅返回被取代的 Constraint 目标）。",
    "延迟为本机同进程多次迭代的墙钟测量（p50/p95 采用最近秩近似：round((n-1)*p)），随硬件/负载/构建 profile 变化；release 模式更有参考意义。",
    "Markdown 与 JSON 由同一次运行生成；JSON 含完整明细，Markdown 为摘要表格。",
    "每个查询/检查的 pass 判定见源码：相关性查询要求 gold 全部进入 top5 且无 superseded 泄漏；容器/时间查询要求覆盖全部 gold；约束查询要求计数、截断元信息与 gold 全部匹配。",
    "未覆盖/已知局限：纯文本改写且无容器/时间提示的语义检索；Core 不做语义理解，该设置下不保证命中。",
];

fn fmt_f3(v: f64) -> String {
    format!("{v:.3}")
}

fn fmt_f1(v: f64) -> String {
    format!("{v:.1}")
}

fn fmt_bool(b: bool) -> &'static str {
    if b { "PASS" } else { "FAIL" }
}

fn render_markdown(r: &Report) -> String {
    let mut out = String::new();
    out.push_str("# taodb B-lite 可复现基线（L2 组件基准）\n\n");
    writeln!(out, "- 日期：{}", r.meta.date).unwrap();
    writeln!(out, "- 版本：taodb {}（{} 构建）", r.meta.tool_version, r.meta.profile).unwrap();
    writeln!(out, "- 命令：`{}`", r.meta.command).unwrap();
    writeln!(out, "- 平台：{}；延迟基础迭代：{}", r.meta.platform, r.meta.iterations).unwrap();
    writeln!(
        out,
        "- 类型：{}（合成语料、固定种子；非语义 QA / 非 SOTA）",
        r.meta.kind
    )
    .unwrap();
    writeln!(
        out,
        "- 自动检查：{}/{} 通过，{} 失败（{}）",
        r.summary.checks_passed,
        r.summary.checks_total,
        r.summary.checks_failed,
        if r.summary.all_passed {
            "全部通过"
        } else {
            "见下方失败项"
        }
    )
    .unwrap();
    if !r.summary.failed.is_empty() {
        out.push_str("\n### 失败项（如实列出）\n\n");
        for f in &r.summary.failed {
            writeln!(out, "- {f}").unwrap();
        }
    }
    out.push('\n');

    // 语料
    out.push_str("## 1. 语料与存储\n\n");
    out.push_str("| 指标 | 值 |\n|---|---|\n");
    writeln!(out, "| 记忆总数（forget 前） | {} |", r.corpus.total).unwrap();
    writeln!(out, "| 显式 Constraint | {} |", r.corpus.constraint_count).unwrap();
    writeln!(out, "| Narrative | {} |", r.corpus.narrative_count).unwrap();
    writeln!(out, "| Supersession 记录 | {} |", r.corpus.supersession_count).unwrap();
    writeln!(
        out,
        "| 高 floor 叙事记忆（floor≥0.5，非约束） | {} |",
        r.corpus.highfloor_narrative_count
    )
    .unwrap();
    writeln!(
        out,
        "| 叙事时间精度（precision=narrative） | {} |",
        r.corpus.precision_narrative_count
    )
    .unwrap();
    writeln!(
        out,
        "| 墙上时钟精度（precision=wallclock） | {} |",
        r.corpus.precision_wallclock_count
    )
    .unwrap();
    writeln!(out, "| 不同容器数 | {} |", r.corpus.distinct_containers).unwrap();
    writeln!(out, "| taodb.redb 文件大小 | {} bytes |", r.corpus.db_file_bytes).unwrap();
    writeln!(
        out,
        "| bincode_bytes_estimate | {} bytes |",
        r.corpus.bincode_bytes_estimate
    )
    .unwrap();
    writeln!(
        out,
        "| memory_bytes_estimate | {} bytes |",
        r.corpus.memory_bytes_estimate
    )
    .unwrap();
    writeln!(out, "| forget 后记忆数 | {} |", r.corpus.count_after_forget).unwrap();
    out.push_str("\n主要容器（按条数）：\n\n| 容器 | 条数 |\n|---|---|\n");
    for c in &r.corpus.top_containers {
        writeln!(out, "| `{}` | {} |", c.name, c.count).unwrap();
    }
    out.push('\n');

    // 检索质量
    out.push_str("## 2. 检索质量（中文 / 英文 / 创作 / 容器 / 时间）\n\n");
    out.push_str(
        "| 查询 ID | 类别 | 查询文本 | top_k | order | gold 数 | Recall@3 | Recall@5 | Coverage@k | MRR | 结果 |\n",
    );
    out.push_str("|---|---|---|---:|---|---:|---:|---:|---:|---:|---|\n");
    for q in &r.queries {
        writeln!(
            out,
            "| `{}` | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            q.id,
            q.category,
            if q.query_text.is_empty() {
                "（空文本）"
            } else {
                q.query_text
            },
            q.top_k,
            q.order,
            q.gold_total,
            fmt_f3(q.recall_at_3),
            fmt_f3(q.recall_at_5),
            fmt_f3(q.coverage_at_k),
            fmt_f3(q.mrr),
            fmt_bool(q.pass)
        )
        .unwrap();
    }
    out.push_str("\n容器/时间查询的 pass 判定 = gold 全覆盖（Coverage@k=1）且无 superseded 泄漏；\n");
    out.push_str("相关性查询（zh/en/creative/control）的 pass 判定 = Recall@5=1 且无 superseded 泄漏。\n\n");
    out.push_str("### 查询返回明细（可核验/含失败）\n\n");
    out.push_str("| 查询 ID | gold | 返回 | 缺失 gold | superseded 泄漏 | 备注 |\n|---|---|---|---|---|---|\n");
    for q in &r.queries {
        writeln!(
            out,
            "| `{}` | {} | {} | {} | {} | {} |",
            q.id,
            q.gold.join(", "),
            if q.returned.is_empty() {
                "（空）".to_string()
            } else {
                q.returned.join(", ")
            },
            if q.missing_gold.is_empty() {
                "—".to_string()
            } else {
                q.missing_gold.join(", ")
            },
            if q.superseded_leaks.is_empty() {
                "—".to_string()
            } else {
                q.superseded_leaks.join(", ")
            },
            q.note
        )
        .unwrap();
    }
    out.push('\n');

    // 叙事 / 感官
    out.push_str("## 3. 叙事召回与感官触发\n\n");
    out.push_str("| ID | API | 输入 | gold 数 | 返回数 | Recall@3 | Recall@5 | Coverage@k | MRR | 结果 |\n");
    out.push_str("|---|---|---|---:|---:|---:|---:|---:|---:|---|\n");
    writeln!(
        out,
        "| `{}` | {} | 人物={:?} 场景={:?} ±{}叙事日 top_k={} | {} | {} | {} | {} | {} | {} | {} |",
        r.narrative.id,
        r.narrative.api,
        r.narrative.persons,
        r.narrative.locations,
        r.narrative.narrative_span_days,
        r.narrative.top_k,
        r.narrative.gold_total,
        r.narrative.returned.len(),
        fmt_f3(r.narrative.recall_at_3),
        fmt_f3(r.narrative.recall_at_5),
        fmt_f3(r.narrative.coverage_at_k),
        fmt_f3(r.narrative.mrr),
        fmt_bool(r.narrative.pass)
    )
    .unwrap();
    for s in &r.sensory {
        writeln!(
            out,
            "| `{}` | {} | 感官={:?} top_k={} span_days=0 | {} | {} | {} | {} | {} | {} | {} |",
            s.id,
            s.api,
            s.senses,
            s.top_k,
            s.gold_total,
            s.returned.len(),
            fmt_f3(s.recall_at_3),
            fmt_f3(s.recall_at_5),
            fmt_f3(s.coverage_at_k),
            fmt_f3(s.mrr),
            fmt_bool(s.pass)
        )
        .unwrap();
    }
    out.push_str("\n返回明细：\n\n");
    writeln!(
        out,
        "- narrative `{}` → returned: {}",
        r.narrative.id,
        if r.narrative.returned.is_empty() {
            "（空）".to_string()
        } else {
            r.narrative.returned.join(", ")
        }
    )
    .unwrap();
    writeln!(
        out,
        "  - 缺失 gold: {}；constraint 泄漏: {}；superseded 泄漏: {}",
        if r.narrative.missing_gold.is_empty() {
            "—".to_string()
        } else {
            r.narrative.missing_gold.join(", ")
        },
        if r.narrative.constraint_leaks.is_empty() {
            "—".to_string()
        } else {
            r.narrative.constraint_leaks.join(", ")
        },
        if r.narrative.superseded_leaks.is_empty() {
            "—".to_string()
        } else {
            r.narrative.superseded_leaks.join(", ")
        }
    )
    .unwrap();
    for s in &r.sensory {
        writeln!(
            out,
            "- sensory `{}` → returned: {}；缺失 gold: {}；superseded 泄漏: {}",
            s.id,
            if s.returned.is_empty() {
                "（空）".to_string()
            } else {
                s.returned.join(", ")
            },
            if s.missing_gold.is_empty() {
                "—".to_string()
            } else {
                s.missing_gold.join(", ")
            },
            if s.superseded_leaks.is_empty() {
                "—".to_string()
            } else {
                s.superseded_leaks.join(", ")
            }
        )
        .unwrap();
    }
    out.push('\n');

    // 约束
    out.push_str("## 4. 约束层召回（显式 MemoryType::Constraint）\n\n");
    out.push_str("| 用例 | min_floor | top_k | include_superseded | 返回/总数/截断 | 期望（返回/总数/截断） | 非约束泄漏 | 被取代目标出现 | gold 召回 | 结果 |\n");
    out.push_str("|---|---:|---:|---|---|---|---|---|---:|---|\n");
    for c in &r.constraints {
        writeln!(
            out,
            "| `{}` | {:.2} | {} | {} | {}/{}/{} | {}/{}/{} | {} | {} | {} | {} |",
            c.id,
            c.min_floor,
            c.top_k,
            c.include_superseded,
            c.returned_count,
            c.total,
            c.truncated,
            c.expected_returned,
            c.expected_total,
            c.expected_truncated,
            if c.non_constraint_leaks.is_empty() {
                "—".to_string()
            } else {
                c.non_constraint_leaks.join(", ")
            },
            if c.superseded_returned.is_empty() {
                "—".to_string()
            } else {
                c.superseded_returned.join(", ")
            },
            fmt_f3(c.gold_recall),
            fmt_bool(c.pass)
        )
        .unwrap();
    }
    out.push_str("\n说明：`constraints_top_k_3` 的 gold 为 top_k=3 应返回的 3 条最高优先级约束（C1/C3/C6）；\n");
    writeln!(
        out,
        "`omitted = total - returned_count` 在 `constraints_top_k_3` 中为 {}，截断元信息 `truncated={}` 必须可见。\n",
        r.constraints
            .iter()
            .find(|c| c.id == "constraints_top_k_3")
            .map(|c| c.omitted)
            .unwrap_or(0),
        r.constraints
            .iter()
            .find(|c| c.id == "constraints_top_k_3")
            .map(|c| c.truncated)
            .unwrap_or(false)
    )
    .unwrap();
    out.push_str(
        "高 floor 叙事记忆（`highfloor_incident` floor=0.70、`highfloor_worlddoc` floor=0.90）不属于约束层；\n",
    );
    out.push_str("若它们出现在 `non_constraint_leaks` 中即判定失败，用来验证 energy_floor 不再自动转 Constraint。\n\n");

    // supersession
    out.push_str("## 5. Supersession 默认排除与 include_superseded\n\n");
    out.push_str("| 用例 | include_superseded | 返回数 | 被取代目标出现 | supersession 记录出现 | 期望目标 | 期望记录 | 结果 |\n");
    out.push_str("|---|---|---:|---|---|---|---|---|\n");
    for s in &r.supersession {
        writeln!(
            out,
            "| `{}` | {} | {} | {} | {} | {} | {} | {} |",
            s.id,
            s.include_superseded,
            s.returned_count,
            if s.targets_present.is_empty() {
                "—".to_string()
            } else {
                s.targets_present.join(", ")
            },
            if s.records_present.is_empty() {
                "—".to_string()
            } else {
                s.records_present.join(", ")
            },
            if s.expected_targets.is_empty() {
                "—".to_string()
            } else {
                s.expected_targets.join(", ")
            },
            if s.expected_records.is_empty() {
                "—".to_string()
            } else {
                s.expected_records.join(", ")
            },
            fmt_bool(s.pass)
        )
        .unwrap();
    }
    out.push('\n');

    // 行为检查
    out.push_str("## 6. 行为检查（supersede API / top_k / forget / decay / 确定性）\n\n");
    out.push_str("| 检查项 | 详情 | 结果 |\n|---|---|---|\n");
    for c in &r.checks {
        writeln!(
            out,
            "| `{}` | {} | {} |",
            c.name,
            c.detail.replace('|', "\\|"),
            fmt_bool(c.passed)
        )
        .unwrap();
    }
    out.push_str("\n明细：\n\n");
    writeln!(
        out,
        "- `top_k_truncates`：请求 top_k={}，返回 {}，候选数（top_k=64）={}；返回：{}",
        r.top_k.requested_top_k,
        r.top_k.returned,
        r.top_k.candidates_at_top_k_64,
        r.top_k.returned_labels.join(", ")
    )
    .unwrap();
    writeln!(
        out,
        "- `forget_cascades`：target={}；count {}→{}；get_by_id before/after={}/{}；容器召回 before={:?} after={:?}；感官召回 before={:?} after={:?}；二次 forget={}",
        r.forget.target,
        r.forget.before_count,
        r.forget.after_count,
        r.forget.found_before,
        r.forget.found_after,
        r.forget.recall_before,
        r.forget.recall_after,
        r.forget.sensory_before,
        r.forget.sensory_after,
        r.forget.second_forget_returned
    )
    .unwrap();
    writeln!(
        out,
        "- `decay_protects_constraint`：{} floor={:.2}：{:.3}→{:.3}（type 保持={}）；叙事 {}：{:.3}→{:.3}",
        r.decay.constraint_label,
        r.decay.constraint_floor,
        r.decay.constraint_energy_before,
        r.decay.constraint_energy_after,
        r.decay.constraint_type_preserved,
        r.decay.narrative_label,
        r.decay.narrative_energy_before,
        r.decay.narrative_energy_after
    )
    .unwrap();
    writeln!(
        out,
        "- `deterministic_replay`：连续两次快照比较 {} 项（全部查询+约束+叙事+感官）；不一致 {} 项",
        r.determinism.compared,
        r.determinism.mismatches.len()
    )
    .unwrap();
    if !r.determinism.mismatches.is_empty() {
        out.push_str("\n确定性复放不一致明细：\n\n");
        for m in &r.determinism.mismatches {
            writeln!(out, "- {m}").unwrap();
        }
    }
    out.push('\n');

    // latency
    out.push_str("## 7. 延迟（微秒；多次迭代）\n\n");
    out.push_str("| 操作 | 迭代数 | p50 (µs) | p95 (µs) | mean (µs) | min (µs) | max (µs) |\n|---|---:|---:|---:|---:|---:|---:|\n");
    for l in &r.latency {
        writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} |",
            l.op,
            l.iterations,
            fmt_f1(l.p50_us),
            fmt_f1(l.p95_us),
            fmt_f1(l.mean_us),
            fmt_f1(l.min_us),
            fmt_f1(l.max_us)
        )
        .unwrap();
    }
    out.push_str(
        "\n延迟在独立临时库（同一语料 + 延迟测试条目）上测量；`forget`/`supersede` 迭代数为 N/2，`decay` 为 N/10。\n\n",
    );

    // notes
    out.push_str("## 8. 方法、可复现性与诚实声明\n\n");
    for n in &r.notes {
        writeln!(out, "- {n}").unwrap();
    }
    out.push_str("\n复现：`scripts/bench_baseline.sh`（等价于 `cargo run --release --example bench_baseline`）；\n");
    out.push_str("也支持 `--stdout`、`--stdout-json`、`--date YYYY-MM-DD`、`--out-dir DIR`、`--iterations N`。\n");
    out
}

fn main() {
    let args = parse_args();
    if args.help {
        print_help();
        return;
    }
    let root = std::env::temp_dir().join(format!("taodb-bench-baseline-{}", std::process::id()));
    if root.exists() {
        let _ = fs::remove_dir_all(&root);
    }
    fs::create_dir_all(&root).expect("create temp root");
    let main_dir = root.join("main");
    let corpus = build_corpus(&main_dir);

    let qspecs = build_query_specs();
    let cspecs = build_constraint_specs();
    let sspecs = build_supersession_specs();

    let mut corpus_stats = corpus_stats(&corpus);
    let queries: Vec<QueryResult> = qspecs.iter().map(|s| run_query(&corpus, s)).collect();
    let constraints: Vec<ConstraintCase> = cspecs.iter().map(|s| run_constraint_case(&corpus, s)).collect();
    let narrative = run_narrative(&corpus);
    let sensory = vec![
        run_sensory(&corpus, "sensory_fanyin", "感官触发：泛音", &["泛音"], &FANYIN_GOLD),
        run_sensory(&corpus, "sensory_se", "感官触发：涩", &["涩"], &SE_GOLD),
    ];
    let supersession: Vec<SupersessionCase> = sspecs.iter().map(|s| run_supersession_case(&corpus, s)).collect();
    let mut checks = check_supersede_api(&corpus);
    let determinism = check_determinism(&corpus, &qspecs, &cspecs);
    let top_k = run_top_k(&corpus);
    let forget = run_forget(&corpus);
    corpus_stats.count_after_forget = forget.after_count;
    let decay = run_decay(&corpus);

    checks.push(Check {
        name: "top_k_truncates",
        passed: top_k.pass,
        detail: format!(
            "requested={} returned={} candidates_at_64={}",
            top_k.requested_top_k, top_k.returned, top_k.candidates_at_top_k_64
        ),
    });
    checks.push(Check {
        name: "forget_cascades",
        passed: forget.pass,
        detail: format!(
            "count {} -> {}, found_after={}, recall_after_empty={}, sensory_after={:?}",
            forget.before_count,
            forget.after_count,
            forget.found_after,
            forget.recall_after.is_empty(),
            forget.sensory_after
        ),
    });
    checks.push(Check {
        name: "decay_protects_constraint",
        passed: decay.pass,
        detail: format!(
            "constraint {} {:.3}->{:.3} (floor {:.2}); narrative {} {:.3}->{:.3}",
            decay.constraint_label,
            decay.constraint_energy_before,
            decay.constraint_energy_after,
            decay.constraint_floor,
            decay.narrative_label,
            decay.narrative_energy_before,
            decay.narrative_energy_after
        ),
    });
    checks.push(Check {
        name: "deterministic_replay",
        passed: determinism.pass,
        detail: format!(
            "compared={} mismatches={}",
            determinism.compared,
            determinism.mismatches.len()
        ),
    });

    let latency = run_latency(&root, args.iterations);

    let mut failed: Vec<String> = Vec::new();
    for q in &queries {
        if !q.pass {
            failed.push(format!(
                "query:{} (recall@5={:.3}, coverage@k={:.3}, mrr={:.3}, missing=[{}], leaks=[{}])",
                q.id,
                q.recall_at_5,
                q.coverage_at_k,
                q.mrr,
                q.missing_gold.join(","),
                q.superseded_leaks.join(",")
            ));
        }
    }
    if !narrative.pass {
        failed.push(format!(
            "narrative:{} (missing=[{}], constraint_leaks=[{}], superseded_leaks=[{}])",
            narrative.id,
            narrative.missing_gold.join(","),
            narrative.constraint_leaks.join(","),
            narrative.superseded_leaks.join(",")
        ));
    }
    for s in &sensory {
        if !s.pass {
            failed.push(format!(
                "sensory:{} (recall@5={:.3}, missing=[{}], leaks=[{}])",
                s.id,
                s.recall_at_5,
                s.missing_gold.join(","),
                s.superseded_leaks.join(",")
            ));
        }
    }
    for c in &constraints {
        if !c.pass {
            failed.push(format!(
                "constraints:{} (returned {}/{}, total {}/{}, truncated {}/{}, leaks=[{}], superseded=[{}], missing=[{}])",
                c.id,
                c.returned_count,
                c.expected_returned,
                c.total,
                c.expected_total,
                c.truncated,
                c.expected_truncated,
                c.non_constraint_leaks.join(","),
                c.superseded_returned.join(","),
                c.missing_gold.join(",")
            ));
        }
    }
    for s in &supersession {
        if !s.pass {
            failed.push(format!(
                "supersession:{} (targets=[{}] records=[{}])",
                s.id,
                s.targets_present.join(","),
                s.records_present.join(",")
            ));
        }
    }
    for c in &checks {
        if !c.passed {
            failed.push(format!("check:{} ({})", c.name, c.detail));
        }
    }
    let checks_total = queries.len() + 1 + sensory.len() + constraints.len() + supersession.len() + checks.len();
    let checks_failed = failed.len();
    let checks_passed = checks_total.saturating_sub(checks_failed);
    let summary = Summary {
        checks_total,
        checks_passed,
        checks_failed,
        failed: failed.clone(),
        all_passed: checks_failed == 0,
    };
    let meta = Meta {
        date: args.date.clone(),
        tool_version: env!("CARGO_PKG_VERSION"),
        profile: if cfg!(debug_assertions) { "debug" } else { "release" },
        command: std::env::args().collect::<Vec<_>>().join(" "),
        iterations: args.iterations,
        platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        kind: "L2 component baseline (synthetic, deterministic corpus)",
    };
    let report = Report {
        meta,
        summary,
        corpus: corpus_stats,
        queries,
        narrative,
        sensory,
        constraints,
        supersession,
        top_k,
        forget,
        decay,
        determinism,
        latency,
        checks,
        notes: NOTES.to_vec(),
    };

    drop(corpus);
    let _ = fs::remove_dir_all(&root);

    let markdown = render_markdown(&report);
    let json_text = serde_json::to_string_pretty(&report).expect("serialize report");

    if args.stdout {
        print!("{markdown}");
        return;
    }
    if args.stdout_json {
        println!("{json_text}");
        return;
    }

    fs::create_dir_all(&args.out_dir).unwrap_or_else(|e| panic!("create out dir {:?}: {e}", args.out_dir));
    let md_path = args.out_dir.join(format!("baseline-{}.md", args.date));
    let json_path = args.out_dir.join(format!("baseline-{}.json", args.date));
    fs::write(&md_path, &markdown).unwrap_or_else(|e| panic!("write {:?}: {e}", md_path));
    fs::write(&json_path, &json_text).unwrap_or_else(|e| panic!("write {:?}: {e}", json_path));
    println!("wrote {}", md_path.display());
    println!("wrote {}", json_path.display());
    println!(
        "summary: {}/{} checks passed, {} failed",
        report.summary.checks_passed, report.summary.checks_total, report.summary.checks_failed
    );
    for f in &failed {
        eprintln!("FAILED: {f}");
    }
    if report.summary.checks_failed > 0 {
        std::process::exit(1);
    }
}
