//! R7 + R8 回归锁 — MCP 接口面一致性
//!
//! R7（缺陷 C1）：`main.rs` 生成的 instructions 模板与文档教 agent 用 `within_days`，
//!   但 MCP schema 只有 `narrative_span_days` → 参数被**静默忽略**，落到默认 3650 天，
//!   文档承诺的"近期上下文"退化为"全历史"。
//! R8（缺陷 A4）：叙事时空层 `recall_narrative` 只在 HTTP 暴露，9 个 MCP 工具里没有它 ——
//!   而它是唯一支持 persons/locations/objects 结构化过滤的入口。
//!
//! 沿用本仓库既有做法（见 `tests/deep_edge_cases.rs`）：对源文件做字符串断言，
//! 以锁定接口面，避免为了测试去公开内部 dispatch。

fn src(name: &str) -> String {
    std::fs::read_to_string(format!("{}/src/{}", env!("CARGO_MANIFEST_DIR"), name))
        .unwrap_or_else(|e| panic!("read src/{name}: {e}"))
}

#[test]
fn r7_mcp_schema_accepts_within_days_alias() {
    let mcp = src("mcp.rs");
    assert!(mcp.contains("\"narrative_span_days\""), "主参数名必须存在");
    assert!(
        mcp.contains("\"within_days\""),
        "v1.1 的 instructions 模板只教 within_days，schema 必须接受该别名"
    );
    assert!(
        mcp.contains(r#"args.get("within_days")"#),
        "别名必须被真正解析，而不只是出现在 schema 里"
    );
}

#[test]
fn r7_instructions_template_uses_canonical_param_and_containers() {
    let main = src("main.rs");
    assert!(
        main.contains("narrative_span_days=5"),
        "生成的 instructions 必须使用 MCP schema 里真实存在的参数名"
    );
    assert!(
        !main.contains("within_days=5"),
        "v1.1 模板教的 within_days=5 会被静默忽略，必须清除"
    );
    // v1.2 的另一个修复：不带 containers 的召回会 fallback 到全库锚点，必须带容器
    assert!(
        main.contains(r#"taodb_recall(containers=["<current context tags>"]"#),
        "写前召回必须带 containers（否则锚点退化为全库最晚叙事时间）"
    );
}

#[test]
fn r8_narrative_recall_exposed_as_mcp_tool() {
    let mcp = src("mcp.rs");
    assert!(
        mcp.contains("\"taodb_recall_narrative\""),
        "叙事时空层必须接入 MCP（v1.1 仅在 HTTP 暴露）"
    );
    assert!(
        mcp.contains("crate::recall::recall_narrative"),
        "工具必须真正调用底层实现，而不是只声明"
    );
    // 结构化过滤参数必须暴露
    for p in ["persons", "locations", "objects"] {
        assert!(mcp.contains(p), "缺少过滤参数 {p}");
    }
}

#[test]
fn r8_tool_count_is_eleven() {
    let mcp = src("mcp.rs");
    let n = mcp.matches("Tool::new(").count();
    assert_eq!(
        n, 11,
        "v1.1=9 · v1.2 新增 taodb_recall_narrative(10) · v1.4 新增 taodb_reindex(11)，实际 {n}"
    );
}

#[test]
fn r12_reindex_is_available_over_mcp() {
    // A1 缓解：CLI 维护命令无法在 MCP 会话持库时执行 —— 维护必须能走 MCP
    let mcp = src("mcp.rs");
    assert!(mcp.contains("\"taodb_reindex\""), "必须暴露 taodb_reindex 工具");
    assert!(
        mcp.contains("backfill_structural_projection"),
        "工具必须真正调用回填实现，而不是只声明"
    );
}

#[test]
fn r14_stats_exposes_capacity_and_container_index() {
    // D2 / E1 回归：容器索引与容量估算必须可观测
    let mcp = src("mcp.rs");
    assert!(
        mcp.contains("distinct_container_count"),
        "taodb_stats 必须暴露 distinct_container_count（D2 索引的观测面）"
    );
    assert!(
        mcp.contains("memory_bytes_estimate"),
        "taodb_stats 必须暴露 memory_bytes_estimate（E1 容量可见性）"
    );
    assert!(
        mcp.contains("self.store.memory_bytes_estimate()"),
        "必须真正计算，而不是写死 0"
    );
}

#[test]
fn r13_stats_exposes_last_error() {
    // C2 回归：只读路径失败返回空结果，但原因必须可见
    let mcp = src("mcp.rs");
    assert!(
        mcp.contains("\"last_error\""),
        "taodb_stats 必须暴露 last_error —— 否则'库损坏'与'没有数据'无法区分"
    );
    assert!(
        mcp.contains("self.store.last_error()"),
        "必须真正读 Store 的错误槽，而不是写死 null"
    );
}

#[test]
fn r13_forget_distinguishes_not_found_from_write_failure() {
    // C3 回归：forget 现在返回 Result —— 三种结果必须分开
    let mcp = src("mcp.rs");
    assert!(mcp.contains("Ok(true) => ok"), "删除成功");
    assert!(mcp.contains("Ok(false) => err"), "不存在");
    assert!(
        mcp.contains("memory NOT deleted"),
        "写入失败必须与'不存在'区分开（v1.3 会静默返回成功）"
    );
}

#[test]
fn r12_open_failure_explains_the_lock() {
    // A1 缓解：多进程互斥时必须给出可操作提示，而不是裸 "Database already open"
    let mcp = src("mcp.rs");
    assert!(mcp.contains("already open"), "必须识别占用错误");
    assert!(mcp.contains("taodb_reindex"), "提示里必须给出 MCP 侧的替代路径");
}

#[test]
fn r8_constraint_recall_reports_truncation() {
    let mcp = src("mcp.rs");
    assert!(
        mcp.contains("recall_constraints_with_meta"),
        "约束层召回必须走带元信息的入口，才能报告截断"
    );
    assert!(mcp.contains("\"truncated\""), "响应体必须包含截断标志");
    assert!(mcp.contains("\"total\""), "响应体必须包含真实总数");
}

#[test]
fn r2_stats_exposes_structured_field_fill() {
    let mcp = src("mcp.rs");
    assert!(
        mcp.contains("structured_field_fill"),
        "taodb_stats 必须让'某些通道没在用'可见（否则 R2/R4 的效果无从观测）"
    );
    assert!(mcp.contains("wallclock_timed_count"));
}

#[test]
fn r3_recall_exposes_order() {
    let mcp = src("mcp.rs");
    assert!(
        mcp.contains("recall_multidimensional_ordered"),
        "召回必须走带顺序控制的入口"
    );
    assert!(mcp.contains("\"order\""), "响应体必须回显使用的顺序");
    assert!(mcp.contains("anchor_source"), "响应体必须回显锚点来源");
}

#[test]
fn r6_supersede_records_structured_invalidation() {
    let mcp = src("mcp.rs");
    assert!(mcp.contains("record_supersession"), "失效关系必须写入结构化索引表");
    assert!(
        !mcp.contains("let the LLM judge"),
        "v1.1 把冲突消解推给 LLM；v1.2 改为确定性降权"
    );
    assert!(
        mcp.contains("MemoryType::Supersession"),
        "supersession 必须是独立类型，不再混进约束层"
    );
}

#[test]
fn r5_memorize_marks_time_provenance() {
    let mcp = src("mcp.rs");
    assert!(mcp.contains("PRECISION_NARRATIVE"), "写入时必须标记叙事来源");
    assert!(
        mcp.contains("PRECISION_WALLCLOCK"),
        "未提供叙事时间时必须显式标记墙钟来源"
    );
}

#[test]
fn r9_write_path_does_not_rewrite_prefix_family() {
    let mcp = src("mcp.rs");
    assert!(
        mcp.contains("normalize_container_for_write"),
        "写路径必须走无损规范化入口（v1.3）"
    );
    assert!(
        !mcp.contains("fuzzy_match_container"),
        "v1.2 的 fuzzy_match_container 取字典序第一个同族名改写容器，语义可能错"
    );
    assert!(
        mcp.contains("sibling_containers"),
        "前缀族命中必须转为提示，而不是静默改写"
    );
}

#[test]
fn r10_emotion_channel_is_projected() {
    let mcp = src("mcp.rs");
    assert!(mcp.contains("projection.emotion"), "投影响应必须报告情绪投影数");
    assert!(mcp.contains("EMOTION_CONTAINER_PREFIX"), "必须引用情绪容器前缀常量");
    assert!(
        mcp.contains("PROJECTED_EMOTION_INTENSITY"),
        "响应里必须回显投影强度，否则调用方无从判断强度来源"
    );
    let model = src("model.rs");
    assert!(model.contains("EMOTION_CONTAINER_PREFIX"));
    assert!(model.contains("pub const PROJECTED_EMOTION_INTENSITY"));
    assert!(
        model.contains("stats.emotion"),
        "情绪必须走与 senses / body 相同的投影路径"
    );
}
