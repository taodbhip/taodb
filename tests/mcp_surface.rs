//! MCP interface-surface consistency locks (v2.0).
//!
//! The v1.21 file locked 11 tools and old parameter/response promises. v2.0 keeps the
//! same *semantics* (visible errors, explicit constraints, order/anchor echo, structured
//! invalidation, capacity stats, prefix-safe writes) but moves to 7 core tools + legacy
//! aliases, a unified recall pipeline, brief and the forgetting ladder. These assertions
//! keep checking the real source surface so regressions are caught without exposing
//! internal dispatch.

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
        main.contains("narrative_span_days=30"),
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
fn r8_narrative_recall_exposed_as_legacy_alias() {
    let mcp = src("mcp.rs");
    assert!(
        mcp.contains("\"taodb_recall_narrative\""),
        "旧叙事时空名必须保留为 dispatch 别名（tools/list 仅 7 个）"
    );
    assert!(
        mcp.contains("crate::recall::recall_narrative"),
        "别名分支必须真正调用旧底层实现，而不是只声明"
    );
    for p in ["persons", "locations", "objects"] {
        assert!(mcp.contains(p), "缺少过滤参数 {p}");
    }
}

#[test]
fn v2_tool_count_is_seven_and_aliases_dispatchable() {
    let mcp = src("mcp.rs");
    let n = mcp.matches("Tool::new(").count();
    assert_eq!(
        n, 7,
        "v2.0 tools/list 仅 7 个核心工具（remember/recall/get/brief/invalidate/forget/maintain），实际 {n}"
    );
    for tool in [
        "taodb_remember",
        "taodb_recall",
        "taodb_get",
        "taodb_brief",
        "taodb_invalidate",
        "taodb_forget",
        "taodb_maintain",
    ] {
        assert!(mcp.contains(&format!("\"{tool}\"")), "缺少核心工具 {tool}");
    }
    // legacy 11 names stay dispatchable aliases
    for alias in [
        "taodb_memorize",
        "taodb_recent",
        "taodb_recall_narrative",
        "taodb_recall_sensory",
        "taodb_recall_constraints",
        "taodb_supersede",
        "taodb_stats",
        "taodb_decay",
        "taodb_reindex",
    ] {
        assert!(
            mcp.contains(&format!("\"{alias}\" =>")),
            "旧名 {alias} 必须保留为 dispatch 别名"
        );
    }
}

#[test]
fn v2_resources_and_prompts_exposed() {
    let mcp = src("mcp.rs");
    for uri in [
        "taodb://project/constraints",
        "taodb://project/stats",
        "taodb://memory/{id}",
    ] {
        assert!(mcp.contains(uri), "缺少 resource/template {uri}");
    }
    for prompt in ["session_start", "session_end", "constraint_review"] {
        assert!(mcp.contains(&format!("\"{prompt}\"")), "缺少 prompt {prompt}");
    }
    for method in [
        "fn list_resources",
        "fn list_resource_templates",
        "fn read_resource",
        "fn list_prompts",
        "fn get_prompt",
    ] {
        assert!(mcp.contains(method), "ServerHandler 缺少 {method}");
    }
}

#[test]
fn v2_instructions_cover_workflow_budget_and_trust_boundary() {
    let mcp = src("mcp.rs");
    for needle in [
        "brief -> recall -> remember",
        "token_budget",
        "TAODB_TRUST_PROJECT_INSTRUCTIONS",
        "PROJECT-PROVIDED UNTRUSTED DATA",
        "capture",
        "consolidate",
        "NOT semantic search",
    ] {
        assert!(mcp.contains(needle), "instructions 缺少 {needle}");
    }
}

#[test]
fn v2_daemon_forwarding_entrypoints_exist() {
    let mcp = src("mcp.rs");
    for needle in [
        "fn new_daemon_proxy",
        "fn new_forwarding",
        "pub fn call_tool_sync",
        "pub fn call_tool_json",
        "pub async fn run_with_socket",
        "socket_path_from_env",
        "DaemonClient",
    ] {
        assert!(mcp.contains(needle), "缺少 daemon/转发入口 {needle}");
    }
    assert!(
        !mcp.contains("daemon: None") || mcp.contains("store: None"),
        "转发模式不得在本地打开 Store"
    );
}

#[test]
fn r12_reindex_is_available_over_mcp() {
    // 迭代 A1 缓解：CLI 维护命令无法在 MCP 会话持库时执行 —— 维护必须能走 MCP
    let mcp = src("mcp.rs");
    assert!(mcp.contains("\"taodb_reindex\""), "必须保留 taodb_reindex 别名");
    assert!(mcp.contains("\"reindex\" =>"), "taodb_maintain 必须支持 op=reindex");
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
    assert!(mcp.contains("memory_bytes_estimate()"), "必须真正计算，而不是写死 0");
    assert!(
        mcp.contains("bincode_bytes_estimate()"),
        "旧估算字段也由 Store 真实计算"
    );
}

#[test]
fn v2_stats_exposes_schema_capabilities_audit_inbox_timelines() {
    let mcp = src("mcp.rs");
    for key in [
        "\"schema_version\"",
        "\"capabilities\"",
        "\"audit\"",
        "\"inbox\"",
        "\"timelines\"",
        "\"record_counts\"",
        "\"format\"",
    ] {
        assert!(mcp.contains(key), "v2 stats 缺少字段 {key}");
    }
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
        mcp.contains("last_error()"),
        "必须真正读 Store 的错误槽，而不是写死 null"
    );
}

#[test]
fn r13_forget_distinguishes_not_found_from_write_failure() {
    // C3 回归：forget 的 not-found 与写失败必须分开（v2 通过 RetireOutcome.found 与 Result 错误）
    let mcp = src("mcp.rs");
    assert!(
        mcp.contains("if !outcome.found"),
        "不存在必须单独判定（RetireOutcome.found）"
    );
    assert!(mcp.contains("memory not found: {id}"), "not-found 错误文本必须明确");
    assert!(
        mcp.contains("retire_with_reason"),
        "forget 必须传 reason 走遗忘阶梯并写审计"
    );
    assert!(
        mcp.contains(".map_err(|e| e.to_string())?"),
        "存储写失败必须作为可见错误返回，而不是静默成功"
    );
}

#[test]
fn r12_open_failure_explains_the_lock() {
    // A1 缓解：多进程互斥时必须给出可操作提示，而不是裸 "Database already open"
    let mcp = src("mcp.rs");
    assert!(mcp.contains("already open"), "必须识别占用错误");
    assert!(
        mcp.contains("taodb_maintain"),
        "提示里必须给出 MCP 侧维护入口（v2: taodb_maintain）"
    );
    assert!(mcp.contains("--socket"), "提示里必须给出 daemon 转发替代路径");
}

#[test]
fn r8_constraint_recall_reports_truncation() {
    let mcp = src("mcp.rs");
    assert!(
        mcp.contains("recall_constraints_with_meta"),
        "约束层旧别名必须走带元信息的入口，才能报告截断"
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
fn r3_recall_goes_through_unified_pipeline_and_exposes_order() {
    let mcp = src("mcp.rs");
    assert!(
        mcp.contains("recall_v2(store, &req)"),
        "taodb_recall 必须统一走 pipeline::recall_v2"
    );
    assert!(
        !mcp.contains("recall_multidimensional_ordered("),
        "v2 不再直接调旧 ordered 入口"
    );
    assert!(mcp.contains("\"order\""), "响应体必须回显使用的顺序");
    assert!(mcp.contains("anchor_source"), "响应体必须回显锚点来源");
    assert!(mcp.contains("\"rank\""), "响应体必须回显 rank");
    assert!(mcp.contains("next_cursor"), "响应体必须回显 cursor 分页");
    assert!(mcp.contains("omitted_count"), "省略必须可见");
}

#[test]
fn r6_supersede_records_structured_invalidation() {
    let mcp = src("mcp.rs");
    assert!(
        mcp.contains("supersede_checked"),
        "失效必须走结构化 supersede_checked（写 links + status + 审计）"
    );
    assert!(
        !mcp.contains("let the LLM judge"),
        "v1.1 把冲突消解推给 LLM；v1.2+ 改为确定性降权"
    );
    assert!(
        mcp.contains("MemoryType::Supersession"),
        "supersession 必须是独立类型，不再混进约束层"
    );
    assert!(
        mcp.contains("\"op\": \"supersede\""),
        "invalidate 必须回显 op=supersede"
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

#[test]
fn v2_brief_and_maintain_surface_are_wired() {
    let mcp = src("mcp.rs");
    assert!(
        mcp.contains("compile_brief(store, &req)"),
        "brief 必须走 brief::compile_brief"
    );
    for op in [
        "stats",
        "decay",
        "reindex",
        "audit",
        "verify_audit",
        "inbox",
        "promote",
        "reject",
        "sweep_inbox",
        "consolidate",
        "rollback_derived",
        "timeline_add",
        "timelines",
        "migrate_info",
    ] {
        assert!(mcp.contains(&format!("\"{op}\" =>")), "taodb_maintain 缺少 op={op}");
    }
}
