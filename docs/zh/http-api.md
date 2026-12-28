# HTTP API —— 商业 / 团队通道（可选）

> **MCP 是个人 agent 的主入口。** 默认模式是 MCP stdio——agent 通过 `.mcp.json` 发现 taodb，走本地标准输入输出通信：零配置、零网络、零 token。大多数个人开发者不需要本页。
>
> **HTTP 是可选商业通道**，面向团队、远程访问、企业部署、多租户与系统集成——可作为**付费层基础设施**（托管多租户服务、团队空间/ACL、集中审计、配额、SSO/TLS/反向代理集成）。它**不是**个人开发者楔子，也**不是** taodb 的"核心"；默认路径从不启动服务器。
>
> **v2.0：** `/v2` 端点与 Team/ACL 现已是 HTTP v2.0 的一部分。旧 `/v1` 端点保持兼容。HTTP **不**代理本地 daemon——HTTP server 自己拥有 store（每个 store 一个进程）。
>
> **v2.1.0（已发布，tag `v2.1.0`）：** 新增离线商业许可（`taodb license ...`、`GET /v1/license`），Team 功能需要有效的 Team 或 Enterprise 许可，否则返回 **HTTP 402**。个人/自有项目、`/v2`、MCP 与 daemon 永不受门控。见 [许可端点与团队门控（v2.1.0）](#许可端点与团队门控v210) 与 [定价与许可](pricing.md)。

HTTP 模式用于：非 MCP agent 集成、自定义工具、多用户服务器部署。

## 启动 HTTP 服务

```bash
# 绑定 localhost（默认），由 taodb 自动生成 admin token（打印到 stderr）
taodb serve --data ./taodb-memory

# 或显式提供强 admin token
taodb serve --addr 127.0.0.1:8765 --data ./taodb-memory --admin-token "$STRONG_TOKEN"
```

- **默认绑定：** `127.0.0.1:8765`。不要直接暴露；远程访问请在前方加 TLS/反向代理。
- **无默认 admin token。** 省略 `--admin-token` 时随机生成并打印到 stderr。API 层拒绝空 token 或旧值 `tk_admin`，除非显式设置 `TAODB_ALLOW_INSECURE_DEFAULT_ADMIN=1`（仅限本地开发）。
- **项目必须已存在。** 写入记忆前先创建用户/项目；`x-project-id` 不再自动建项目。
- **限制：** 请求体默认上限 2 MB；限流 600 请求/分钟/token（可用 `TAODB_RATE_LIMIT_PER_MIN` 覆盖；0 = 关闭）；store 缓存 LRU 容量 32（可用 `TAODB_STORE_LRU_CAPACITY` 覆盖）。

## 认证

除 `/health` 外所有接口需要 token。

- **用户接口：** 通过 `Authorization: Bearer YOUR_TOKEN` 或 `x-api-token: YOUR_TOKEN` 传递用户 token；记忆操作还需要 `x-project-id: your-project`，指向你能访问的项目：自有、团队所有，或共享给你（有效角色由所有权、团队成员关系与 `shared_with` 解析；见 [团队与 ACL](#团队与-acl)）。越权访问私有项目返回 **404**（不泄露存在性）。读接口需 `reader+`；写（`POST`/`DELETE`/maintain 写操作）需 `editor+`；分享管理需项目 `admin+`；团队管理需团队 owner/admin。
- **管理员接口**（创建/列出用户）：使用 `--admin-token` 指定的 token（或启动时打印的生成 token）。合法用户 token 访问管理员接口返回 **403**；admin token 访问用户接口也返回 **403**。
- 用户 token 由 OS CSPRNG 生成，仅在创建用户时返回一次，磁盘只存 SHA-256 哈希（旧明文配置在首次成功认证后迁移）；token 比较使用常量时间。`GET /v1/users` 不返回 token 或哈希。
- 不要使用 `tk_admin` 或空 token。除非显式设置 `TAODB_ALLOW_INSECURE_DEFAULT_ADMIN=1`，`taodb serve` 不会接受不安全默认值。

## 启动后配置：创建用户与项目

```bash
SERVER="http://127.0.0.1:8765"
ADMIN_TOKEN="<taodb serve 打印或 --admin-token 传入的管理员 token>"

# 1) 创建用户（管理员 token）。返回 201；响应中的 API token 只显示一次
curl -s -X POST $SERVER/v1/users \
  -H "x-api-token: $ADMIN_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"user_id":"me","email":"me@example.com"}'
# → {"ok":true,"user_id":"me","api_token":"tk_...","storage_quota_mb":100,"monthly_recall_limit":1000,...}

# 2) 创建项目（用户 token）。返回 201；项目必须先存在，记忆接口才可用
curl -s -X POST $SERVER/v1/projects \
  -H "x-api-token: tk_..." \
  -H "Content-Type: application/json" \
  -d '{"project_id":"myproject","name":"My Project"}'
```

也可以用 CLI 创建同样的租户配置（用户 token 只打印一次）：

```bash
taodb user-create me me@example.com --data ./taodb-data
taodb project-create me myproject "My Project" --data ./taodb-data
```

用户数据位于 `<data>/users/<user_id>/projects/<project_id>/db/`。user/project ID 必须是单个安全路径段（ASCII 字母、数字、`.`、`_`、`-`；≤64 字节；不能以 `.` 开头，不能含 `..`）；解析后的路径会做 containment 检查。

## 接口列表

| 方法 | 路径 | 认证 | 说明 |
|------|------|------|------|
| `GET` | `/health` | 无 | 健康检查：`{"status":"ok","service":"taodb","version":"...","edition":"community"\|"team"\|"enterprise"}` |
| `POST` | `/v1/memories` | 用户 token + `x-project-id`（editor+） | 写入记忆（`text` 或完整 `memory` 对象；可选 `event_id` ULID）—— v1 兼容 |
| `GET` | `/v1/recent?n=10&include_superseded=false` | 用户 token + `x-project-id` | 最近 N 条（插入顺序，最新在前）；`n` 1..=100 |
| `POST` | `/v1/recall` | 用户 token + `x-project-id` | 召回；返回 `RecallWindow`（完整 `Memory` 记录） |
| `DELETE` | `/v1/memories/:id` | 用户 token + `x-project-id` | 删除记忆（级联） |
| `POST` | `/v1/memories/:id/supersede` | 用户 token + `x-project-id` | 取代记忆（`{"reason":"..."}`） |
| `POST` | `/v1/decay` | 用户 token + `x-project-id` | 按叙事锚点触发衰减 |
| `GET` | `/v1/stats` | 用户 token + `x-project-id` | `{"ok":true,"memory_count":N,"storage_bytes":N}` |
| `GET` | `/v1/license` | 用户 token | 当前服务器/数据根目录生效的商业许可：`plan`、`valid`、`subject`、`expires_at`、`limits`、`features`（v2.1.0；见 [许可端点与团队门控](#许可端点与团队门控v210)） |
| `POST` | `/v1/recall/constraints` | 用户 token + `x-project-id` | 约束层召回 |
| `POST` | `/v1/recall/sensory` | 用户 token + `x-project-id` | 感官触发召回 |
| `POST` | `/v1/recall/narrative` | 用户 token + `x-project-id` | 叙事层召回（人物/地点/物件/章回过滤） |
| `POST` | `/v1/users` | 管理员 | 创建用户（201；API token 只返回一次） |
| `GET` | `/v1/users` | 管理员 | 列出用户（脱敏；不返回 token/哈希） |
| `POST` | `/v1/projects` | 用户 token | 创建项目（201）；可选 `team`（需团队 admin+ **及有效 Team/Enterprise 许可**，否则 402） |
| `GET` | `/v1/projects` | 用户 token | 列出可访问项目（自有 + 团队 + 共享），带你的有效 `role`；无有效 Team/Enterprise 许可时只列出自有项目 |
| `GET` | `/v1/projects/:project_id` | 用户 token | 获取可访问项目（带 `role`；私有越权 → 404） |
| `POST` | `/v2/memories` | 用户 token + `x-project-id`（editor+） | 写入 v2 记录（201；envelope 字段 + `record`） |
| `GET` | `/v2/memories/:id?include_content=true` | 用户 token + `x-project-id`（reader+） | 获取记录 envelope（墓碑只返回元数据） |
| `POST` | `/v2/memories/:id/invalidate` | 用户 token + `x-project-id`（editor+） | `op=supersede`（默认）/ `retract` / `link` |
| `DELETE` | `/v2/memories/:id?mode=&reason=&expected_revision=` | 用户 token + `x-project-id`（editor+） | 遗忘阶梯：`purge`（默认）/ `archive` / `tombstone` / `crypto_shred` |
| `POST` | `/v2/recall` | 用户 token + `x-project-id`（reader+） | 统一检索管线（`RecallRequestV2` → `PipelineOutput`） |
| `POST` | `/v2/brief` | 用户 token + `x-project-id`（reader+） | 确定性 token 预算约束 brief（`BriefOutput`） |
| `POST` | `/v2/maintain` | 用户 token + `x-project-id` | 维护 op（读：`reader+`；写 op：`editor+`） |
| `POST`/`GET` | `/v1/teams` | 用户 token + Team/Enterprise 许可 | 创建团队（201）/ 列出你所属团队 —— 无有效许可返回 **402** |
| `GET`/`DELETE` | `/v1/teams/:team_id` | 用户 token + Team/Enterprise 许可 | 获取团队（成员）/ 删除团队（owner/admin；解绑团队项目）—— 无有效许可返回 **402** |
| `POST`/`GET`/`DELETE` | `/v1/teams/:team_id/members[/:user_id]` | 用户 token + Team/Enterprise 许可 | 添加/更新成员、列出成员（owner/admin；非成员 → 404，非 admin 成员 → 403）、移除成员（owner/admin；可自行退出）—— 无有效许可返回 **402** |
| `POST`/`GET`/`DELETE` | `/v1/projects/:project_id/share[/:subject/:subject_id]` | 用户 token（项目 admin+）+ Team/Enterprise 许可 | 添加/列出/撤销分享（`subject`: `user`\|`team`，`role`: `reader`\|`editor`\|`admin`）—— 无有效许可返回 **402** |

未知路由返回 404 `not_found`；方法错误返回 405 `method_not_allowed`。

`POST /v1/decay` 按叙事时间重算能量（跳过约束、清空会话 boost），返回 `{ok, memory_count, anchor, anchor_ns, anchor_source}`。`DELETE /v1/memories/:id` 级联删除派生索引及关联 supersession 文本/索引记录，返回 `{ok:true, deleted:"<id>"}`（不存在返回 404）。`POST /v1/memories/:id/supersede` 返回 `{ok:true, supersession_id, supersedes, reason, original_preserved, energy_floor:0.3}`。

## v2 端点（`/v2`）

`/v2/*` 为已认证用户/项目镜像 MCP v2 工具面。全部需要用户 token + `x-project-id`（经 Team/ACL 解析；读操作需 `reader+`，写需 `editor+`）。响应为 JSON；错误使用标准 `{ok:false,error,code}` 信封。

### `POST /v2/memories` → 201

Body：`text` **或** `memory`（不可同时给），加可选 `event_id`、`kind`、`tier`、`scope`、`anchors`、`links`、`provenance`、`retention`、`valid_from_ns`、`valid_to_ns`、`review_by_ns`、`timeline`、`presentation_order`、`capture`、`quarantine`、`ttl_days`、`expected_revision`、`extensions`、`now_ns`（回放/测试时钟）。

- HTTP 用户 token 写入默认 provenance 为 `source=user_explicit`、`authority=user`、`actor=<user_id>`；因此除非你用不受信 authority 覆盖 provenance，`tier=always` 可用。
- `text` 写入默认墙上时钟精度（同 v1），不参与叙事锚点推导；需要叙事锚点时传带叙事时间的完整 `memory`。
- 返回 `{ok:true, memory_id, id, kind, tier, status, revision, content_hash, time_ns, warnings, possible_duplicates, possible_conflicts, audit_seq, record}`。
- 错误：400（`always_requires_confirmed_authority`、校验）、409（`version_conflict`）、413（存储配额）。

### `GET /v2/memories/:id?include_content=true`

返回 `{ok:true, id, record}`（完整 envelope），`include_content=false` 时返回 `{ok:true, id, meta}`。墓碑记录只返回元数据。不存在 → 404；私有项目越权 → 404（不泄露存在性）。

### `POST /v2/memories/:id/invalidate`

Body：`{op?: "supersede"|"retract"|"link", reason?, expected_revision?, from_id?, to_id?, link_type?, text?, provenance?}`；`op` 默认 `supersede`。

| op | 响应（200） | 说明 |
|---|---|---|
| `supersede` | `{ok:true, op:"supersede", supersession_id, supersedes, target_id, revision, reason, original_preserved:true}` | `reason` 默认 `superseded`；可选 `text` 覆盖 supersession 文本 |
| `retract` | `{ok:true, op:"retract", id, retracted:true, reason}` | HTTP retract 必填 `reason` |
| `link` | `{ok:true, op:"link", from_id, to_id, link_type}` | `from_id` 默认取路径 `:id`；`to_id` 必填；仅 `refines`/`contradicts`/`depends_on`/`related`（`derived_from` 由 `consolidate` 维护；`supersedes`/`superseded_by` 由引擎管理） |

`expected_revision` 不匹配 → **409 `version_conflict`**；目标不存在 → 404；非法 op/link 类型 → 400。

### `DELETE /v2/memories/:id?mode=&reason=&expected_revision=`

查询参数：`mode` ∈ `purge`（默认）/ `archive` / `tombstone` / `crypto_shred`；可选 `reason`、`expected_revision`。返回 `{ok:true, id, mode, revision, audit_seq, deleted}`（仅 purge 时 `deleted=true`）。不存在 → 404；无 `TAODB_MASTER_KEY` 时 `crypto_shred` → **400 `crypto_shred_requires_master_key`**（记录保持完整）；revision 冲突 → 409。

### `POST /v2/recall`

Body 为 `RecallRequestV2`（字段同 MCP `taodb_recall`：`mode`、`query`、`containers`、`anchors`、`kinds`、`timeline`、`persons`、`locations`、`objects`、`senses`、`narrative_span_days`、`chapter_span`、`anchor_override_ns`、`min_energy`、`order`、`rank`、`top_k`、`token_budget`、`max_chars_per_item`、`cursor`、`explain`、`hints`、`candidate_ids`、`group_by`、`expand_links`、`include_superseded`、`include_archived`、`include_derived`、`include_inbox`、`as_of_ns`、`ids`、`link_types`、`depth`、`hybrid`）。响应为 `PipelineOutput` JSON：`{mode, items:[{memory, meta, why, lanes, score, tokens, text_truncated}], groups, anchor_ns, anchor_source, order, rank, token_budget, used_tokens, token_estimate, total_candidates, truncated, omitted_count, omitted_ids, next_cursor, explain, capabilities, warnings, recall_paths, filter}`。计入召回配额（429 `recall_quota_exceeded`）。

### `POST /v2/brief`

Body 为 `BriefRequest`：`{token_budget?, always_budget?, include_reference?, scope_tags?, now_ns?, max_items?, include_derived?}`。响应为 `BriefOutput`（见 [API 参考](api-reference.md#taodb_brief)）。计入召回配额。

### `POST /v2/maintain`

Body 为 `{op, ...params}`。读 op（`reader+`）：`stats`、`audit`、`verify_audit`、`inbox`、`timelines`、`migrate_info`。写 op（`editor+`）：`decay`、`reindex`、`promote`、`reject`、`sweep_inbox`、`consolidate`、`rollback_derived`、`timeline_add`。参数与响应语义与 MCP `taodb_maintain` 对齐（HTTP 额外补了 MCP 对齐字段：`stats.schema_version`/`supported_format`/`record_counts`/`inbox` 细分；`audit.after_seq`/`limit`/`next_after_seq`；`verify_audit.valid`/`count`/`first_bad_seq`/`head_hash`；`inbox.total`/`inbox`/`quarantined`/`expired`/`truncated`；`promote.authority`/`kind`/`tier`；`reject.count`/`ids`/`reason`；`sweep_inbox.count`；`consolidate.kind`/`status`/`revision`/`content_hash`/`derived_from`/`possible_*`；`rollback_derived.count`/`ids`；`reindex` 投影别名）；未知 op → 400。

## 团队与 ACL

> **v2.1.0：** 团队、团队所属项目、分享与租户审计属于 Team 功能，需要有效的 Team 或 Enterprise 许可；没有有效许可时以下端点返回 **402** `license_required`。个人自有项目不受影响。见 [许可端点与团队门控（v2.1.0）](#许可端点与团队门控v210)。

HTTP 支持团队、团队所属项目、按项目分享，以及自有/团队/共享项目的有效角色。旧 `/v1` 记忆端点与 `/v2` 一样通过 ACL 解析 `x-project-id`。

**角色与权限**（取最高）：

| 有效角色 | 如何获得 | 能力 |
|---|---|---|
| `owner` | 项目拥有者；或团队所属项目的团队 owner | 全部，包括删除团队与管理分享/成员 |
| `admin` | 所属团队的团队 admin；或 `shared_with` 授予 `role=admin` | 读写、管理项目分享（admin+）、团队管理员可管理成员 |
| `editor` | 团队 editor；或分享授予 `editor` | 读 + 写（`POST`/`DELETE` 记录、写类 maintain op） |
| `reader` | 团队 reader；或分享授予 `reader` | 只读（recall、brief、get、读类 maintain op） |

- 私有项目对非成员不可见：越权访问返回 **404**（不是 403），不泄露存在性。是成员但无写角色时，写与分享管理返回 **403**。
- 团队角色：`owner`（创建者，不可变）、`admin`、`editor`、`reader`。仅 owner/admin 管理成员与删除团队；admin 不能授予 `admin`、不能修改/移除另一个 admin；团队 owner 不能被移除或降级；成员可自行退出。成员列表仅 owner/admin 可读（非成员 → 404，非 admin 成员 → 403）。
- 团队文件位于 `<data>/teams/<team_id>.json`（权限 `0600`）。团队所属项目仍在 `<data>/users/<owner>/projects/<project_id>/db/`，配置中含 `team=<team_id>`。删除团队会解绑其项目并移除团队分享（不删除项目数据）。
- 分享授权：`{subject: "user"|"team", id, role: "reader"|"editor"|"admin"}` 存在项目配置（`shared_with`）。仅项目 `admin+` 可添加/列出/撤销分享。

**端点：**

| 方法 | 路径 | Body / 说明 |
|---|---|---|
| `POST` | `/v1/teams` | `{team_id?, name?}` → 201 `{ok, team_id, name, owner, created_at, members:[{user_id, role}], role}`；省略 `team_id` 时自动生成；省略 `team_id` 时 `name` 必填；团队重名 → 409 |
| `GET` | `/v1/teams` | `{ok, teams:[...], count}` —— 你所属团队，各带你的 `role` |
| `GET` | `/v1/teams/:team_id` | 团队（任意成员；非成员 → 404） |
| `DELETE` | `/v1/teams/:team_id` | owner/admin → `{ok, deleted, unlinked_projects}` |
| `POST` | `/v1/teams/:team_id/members` | `{user_id, role}`（owner/admin；`role` ∈ `admin`/`editor`/`reader`）→ `{ok, team_id, member, members}` |
| `GET` | `/v1/teams/:team_id/members` | `{ok, team_id, role, members, count}`（**仅团队 owner/admin**；非成员 → 404，非 admin 成员 → 403） |
| `DELETE` | `/v1/teams/:team_id/members/:user_id` | owner/admin（或自行退出）→ `{ok, team_id, removed, members}` |
| `POST` | `/v1/projects` | `{project_id, name, team?}`；带 `team` 时调用者需团队 admin+；项目归调用者所有并挂到团队 |
| `GET` | `/v1/projects` | `{ok, projects:[{..., role}], count}` —— 自有 + 团队 + 共享 |
| `GET` | `/v1/projects/:project_id` | 可访问项目（带 `role`）；私有越权 → 404 |
| `POST` | `/v1/projects/:project_id/share` | `{subject, id, role}`（项目 admin+）→ `{ok, project_id, share, shared_with}` |
| `POST` | `/v1/projects/:project_id/share/:subject/:subject_id` | `{role}`（项目 admin+）→ 同形状 |
| `GET` | `/v1/projects/:project_id/share` | `{ok, project_id, role, shared_with, count}`（项目 admin+） |
| `DELETE` | `/v1/projects/:project_id/share/:subject/:subject_id` | 撤销（项目 admin+）→ `{ok, project_id, removed, shared_with}`；分享不存在 → 404 |

**租户审计日志：** 团队/ACL 管理动作追加到 `<data>/audit/tenant.jsonl`（权限 0600，JSONL，哈希链）。每行：`{ts, actor, action, target, detail, prev_hash, hash}`，其中 `hash = "sha256:" + sha256_hex(prev_hash|ts|actor|action|target|detail_json)`；创世 `prev_hash` 为固定 `sha256:...` 常量。动作：`team.create`、`team.member.add`、`team.member.update`、`team.member.remove`、`team.delete`、`project.create`（团队项目）、`project.share.add`、`project.share.update`、`project.share.remove`。它与每个 store 的 `audit` 表独立，且没有 HTTP 读取端点（直接读文件）。

## 许可端点与团队门控（v2.1.0）

> v2.1.0 已发布。open-core 边界、key 格式与诚信边界见 [COMMERCIAL.md](../../COMMERCIAL.md) 与 [定价与许可](pricing.md)。

### 许可发现顺序与格式

许可按优先级从高到低解析：**`TAODB_LICENSE`**（内联 key）→ **`TAODB_LICENSE_FILE`**（key 文件路径）→ **`<data>/license.key`**（`taodb license activate` 写入的默认位置；Docker 使用 `--data /data` 时为 `/data/license.key`）→ 无（`community`）。

key 是离线 HMAC-SHA256 令牌：`TAODB1.<hex(payload_json)>.<hex(hmac_sha256(secret, "TAODB1.<hex(payload_json)>"))>`，payload 为 `{v, plan, sub, seats, teams, issued_at, expires_at}`。校验完全在本地进行：**无激活服务器、不回传、无遥测**。无效或过期的 key 回退 `community`（绝不返回 500）。

空值视为未设置。`TAODB_LICENSE_FILE` 指向不存在的路径时会回退到 `<data>/license.key`；但**第一个提供了值的来源是权威的**——该处的 key 无效/过期会报告为 `community` / `valid:false` / `reason`，不会继续尝试更低优先级的 key。许可在**每次请求**时重新读取（不缓存）：激活或替换 key 会在下一次请求生效，无需重启服务器。

### `GET /v1/license`

需要任意有效用户 token（缺失/无效 token → 401；admin token → 403）。返回当前服务器/数据根目录生效的许可：

```bash
curl -s http://127.0.0.1:8765/v1/license -H "x-api-token: tk_..."
```

```json
{
  "ok": true,
  "plan": "team",
  "valid": true,
  "subject": "acme",
  "expires_at": 1766536000,
  "limits": { "seats": 25, "teams": 10 },
  "features": { "team": true, "sharing": true, "tenant_audit": true }
}
```

| 字段 | 含义 |
|---|---|
| `plan` | `community`、`team` 或 `enterprise`。 |
| `valid` | 状态健康时为 `true`（无 key 的 community 或有效 key）；仅无效/过期 key 为 `false`。 |
| `subject` | key 中的被许可方标识；community 为 `null`。 |
| `expires_at` | key 中的 Unix 到期时间戳；无到期/community 为 `null`。 |
| `limits` | `{seats, teams}`：community 为 `{seats:0, teams:0}`；有效 key 为 payload 值（`team` 默认 25/10；`enterprise` 可为 `null` 表示不限）。`seats` 限制单个团队的成员数（owner 计入）；`teams` 限制数据根目录下的团队总数。 |
| `features` | `{team, sharing, tenant_audit}` —— 仅在有效 Team/Enterprise 许可下全部为 `true`。 |
| `reason` | 仅当 `valid:false`（无效/过期 key）出现；简短的机器可读字符串，如 `expired`。 |

- **无 key（community）：** `plan:"community"`、`valid:true`、`subject:null`、`expires_at:null`、`limits:{"seats":0,"teams":0}`、features 全 `false`。
- **无效或过期 key：** `plan:"community"`、`valid:false`、带 `reason`、limits 为 `0/0`、features 全 `false`；Core/个人流量继续可用。
- **Enterprise 省略额度：** `limits.seats` 与 `limits.teams` 为 `null`（不限）。

HTTP 响应**不包含**扁平的 `seats`/`teams` 字段；CLI `taodb license status --json` 返回与本端点相同的字段（不含 `ok`），并额外含扁平的 `seats` 与 `teams`。

激活用 `taodb license activate --key <KEY> --data <data>`（或 `--key-file <path>`），或提供 `TAODB_LICENSE` / `TAODB_LICENSE_FILE`。`taodb license status --data <data> [--json]` 显示同一视图；`taodb license verify --key <KEY> | --key-file <path>` 只校验不落盘。激活后无需重启，用 `GET /v1/license` 确认即可。

### 团队门控：HTTP 402

没有有效 Team/Enterprise 许可（community、无效或过期 key）时，以下请求返回 **402**：

| 无有效许可时被门控 | 说明 |
|---|---|
| `/v1/teams`（`POST`、`GET`）、`/v1/teams/:id`（`GET`、`DELETE`）、`/v1/teams/:id/members`（`POST`、`GET`）、`/v1/teams/:id/members/:user_id`（`DELETE`） | 团队创建、列表与成员管理。 |
| `POST /v1/projects` 带 `team` 字段 | 创建团队所属项目。 |
| `/v1/projects/:id/share` 与 `/v1/projects/:id/share/:subject/:subject_id`（`GET`、`POST`、`DELETE`） | 添加/列出/撤销分享。 |
| 通过团队关系或 `shared_with` 授权访问的非自有项目（含通过 `x-project-id` 访问记忆端点） | 无有效许可时 `GET /v1/projects` 只列出自有项目。 |
| 超过 `teams` 上限再创建团队，或向已达 `seats` 上限的团队新增成员 | `license_limit_exceeded`（见下）。`seats` 统计单个团队的成员数（owner 计入；更新已有成员不额外占席位）；`teams` 统计数据根目录下的团队总数。 |

无有效许可：

```json
{"ok":false,"error":"team_features_require_license","code":"license_required"}
```

超过许可的席位或团队上限：

```json
{"ok":false,"error":"license_limit_exceeded","code":"license_limit_exceeded","limit":{"kind":"seats","max":25,"current":25}}
```

`limit.kind` 为 `seats` 或 `teams`，`limit.max` 为许可上限，`limit.current` 为请求时的计数（创建团队时是已有团队数；添加成员时是该团队当前成员数）。限额错误不会删除任何数据；续期或升级许可即可提高上限。

**永不受门控：** MCP stdio 工具、你自己的项目（`/v1/memories`、`/v1/recall`、`/v1/recent`、`/v1/stats`、`/v2/*`）、`/v1/users`、daemon、brief、审计、export/import 与 DSH 集成。无效或过期 key 只在 Team 路由返回 402，绝不返回 500。

**离线说明：** key 只在本地校验、无在线吊销，因此许可不是强 DRM，也不加密或保护数据；到期按主机时钟判断。见 [COMMERCIAL.md](../../COMMERCIAL.md#how-licensing-works) 与 [PRIVACY.md](../../PRIVACY.md)。

### Docker 示例

```yaml
services:
  taodb:
    image: ghcr.io/taodbhip/taodb:latest
    command: serve --addr 0.0.0.0:8765 --data /data --admin-token ${TAODB_ADMIN_TOKEN}
    environment:
      TAODB_LICENSE: ${TAODB_LICENSE:-}          # 内联 key；优先于文件
    volumes:
      - taodb-data:/data
      # 或把 key 挂到默认发现路径（需对容器内 `taodb` 用户可读）：
      # - ./license.key:/data/license.key:ro
```

两种方式二选一；若同时存在，`TAODB_LICENSE` 优先。不要把 key 提交到仓库或打进镜像。构建期 secret 与 TLS 注意事项见 [部署](deploy.md#商业许可v210)。

## 错误格式与状态码
错误统一使用 JSON 信封：

```json
{ "ok": false, "error": "人类可读信息", "code": "machine_code" }
```

| 状态码 | `code` | 含义 |
|--------|--------|------|
| 400 | `bad_request` | 校验失败：非法 ID/字段/范围、缺少 header、非法 `order`/`dimensions`/`mode`、不支持的 precision；也包括 `always_requires_confirmed_authority...` 与 `crypto_shred_requires_master_key...` |
| 401 | `unauthorized` | 缺少/无效 token |
| 402 | `license_required` / `license_limit_exceeded` | （v2.1.0）没有有效 Team/Enterprise 许可却访问 Team 功能，或会超过席位/团队上限。不是支付流程；见 [许可端点与团队门控（v2.1.0）](#许可端点与团队门控v210)。 |
| 403 | `forbidden` | token 有效但角色权限不足（admin token 用于用户接口；用户 token 用于管理员接口；项目 reader 执行写操作；非管理员管理分享/团队成员） |
| 404 | `not_found` | 记忆/项目/团队/路由不存在；**也包括越权访问私有项目**（不泄露存在性） |
| 405 | `method_not_allowed` | HTTP 方法错误 |
| 409 | `conflict` | 用户、项目或团队重复；`expected_revision` 不匹配时为 **`version_conflict`** |
| 413 | `payload_too_large` / `storage_quota_exceeded` | 请求体 > 2 MB / 超出存储配额 |
| 415 | `unsupported_media_type` | 请求体不是 `Content-Type: application/json` |
| 422 | `invalid_json` | JSON 格式/结构非法 |
| 429 | `rate_limited` / `recall_quota_exceeded` | 限流（带 `Retry-After`）或月召回配额耗尽 |
| 500 | `internal_error` | 内部错误（细节记入服务端日志，不返回给客户端） |

错误不再伪装为 200 空结果/全 0。

## 召回请求字段

`POST /v1/recall` 支持：

| 字段 | 默认值 | 说明 |
|------|--------|------|
| `query` | "" | 可选；仅确定性词法 overlap 分项 |
| `top_k` | 10 | 1..=100 |
| `within_days` / `narrative_span_days` | 30 | 0 = 不限；上限 36500 |
| `min_energy` | 0.0 | 有效能量过滤（`effective_energy > min_energy`）；`道` 激活时展开高能 lane；0..=1 |
| `context_space.containers` | [] | 空间过滤（同族展开生效） |
| `context_time` | 自动推导 | 显式锚点 `TimeStamp` 对象，如 `{"absolute_ns":1701648000000000000,"era":"ctx","relative":[],"cycle":null,"subjective":null,"precision":"context"}`；覆盖叙事推导锚点 |
| `context_space` | `{}` | 可选 `SpatialCoord`（`containers`、`topology` 等） |
| `dimensions` | 全部 | `天`/`地`/`道`/`人`/`物` 子集；权重固定，传子集不降权；未识别值以 400 拒绝 |
| `order` | `chronological` | `chronological`（或 `asc`）/ `recent_first`（或 `recent`/`desc`） |
| `include_superseded` | false | 包含被取代目标与 supersession 记录（约束召回只返回被取代的约束目标） |
| `body_state` | 无 | 可选 `BodyState` 对象 |

**只有墙上时钟记忆的库：** HTTP `text` 写入默认墙上时钟精度。如果项目库内只有墙上时钟记忆，锚点会回退为墙上时钟**现在**，默认 `within_days`/`narrative_span_days=30` 只返回距现在 ±30 天内的记忆。取回更早记录请用 `narrative_span_days`/`within_days: 0`（不限）、更大的 span，或显式 `context_time` 锚点。`GET /v1/recent` 没有时间窗。

`POST /v1/recall/constraints`：`min_floor`（默认 0.5，0..=1）、`top_k`（默认 64，1..=256）、`include_superseded`（默认 false；返回被取代的约束目标，不含 supersession 记录）。响应：`{ok, count, total, top_k, truncated, include_superseded, memories}`，每条含 `id, text, energy_floor, memory_type, containers, time_ns`。

`POST /v1/recall/sensory`：`senses`（必填，1..=64）、`top_k`（默认 10，1..=100）、`narrative_span_days`（默认 30，0 = 不限，上限 36500）、`include_superseded`（默认 false）。响应：`{ok, count, include_superseded, memories:[{id,text,senses,containers,memory_type,time_ns}]}`。

`POST /v1/recall/narrative`：`persons`、`locations`、`objects`、`narrative_span_days`（默认 30，0=不限）、`chapter_span`（默认 0=关闭，上限 1000；使用 `chapter_index` 或 `第N回` 容器；推导不出锚点章回时不生效）、`top_k`（默认 10，1..=100）、`dimensions`、`include_superseded`（默认 false）。响应含 `{ok, count, chapter_span, include_superseded, memories, recall_paths, unknown_dimensions}`。

`GET /v1/recent`：`n`（默认 10，1..=100）、`include_superseded`（`true`/`false`/`1`/`0`，默认 false）。响应：`{ok, memories:[{id,time_ns,space,text,memory_type,energy_floor}], count, include_superseded}`。

### `/v1/recall` 响应

与 MCP 的紧凑视图不同，HTTP `/v1/recall` 返回 `RecallWindow`，其中 `memories` 是完整的 `Memory` 记录：

```json
{
  "memories": [{
    "id": "01ARZ...",
    "time": {"absolute_ns": 1701648000000000000, "era": "...", "precision": "...", ...},
    "space": {"containers": ["module:auth"], "topology": [], ...},
    "events": [{"time_offset_ns": 0, "what": "修复了 token rotation 竞态条件", ...}],
    "bodies": [], "emotion": [], "potential": [],
    "potential_energy": 0.85, "energy_floor": 0.3,
    "memory_type": "narrative", "chapter_index": "", "senses": []
  }],
  "time_range": null,
  "space_scope": ["module:auth"],
  "field_density": 0.0,
  "emergent_associations": [],
  "recall_paths": ["anchor: ... (narrative) ..."],
  "scoring_breakdown": [{"memory_id": "...", "total_score": 3.42, "narrative_proximity": 3.0, "container_overlap": 0.4, "energy_score": 0.02, "body_emotion_bonus": 0.0, "text_match_score": 0.0, "why": "..."}],
  "unknown_dimensions": [],
  "anchor_ns": 1701648000000000000,
  "anchor_source": "叙事锚点·容器匹配"
}
```

## 示例

写入记忆（HTTP `text` 写入默认墙上时钟精度，不参与叙事锚点推导）：

```bash
curl -X POST http://127.0.0.1:8765/v1/memories \
  -H "Authorization: Bearer YOUR_TOKEN" \
  -H "x-project-id: myproject" \
  -H "Content-Type: application/json" \
  -d '{"text": "关键事件描述"}'
# → {"ok":true,"memory_id":"01ARZ...","error":null}
```

写入完整 `Memory` 对象（高级；需要完整结构：`id`、`time`、`space`、`events`、`bodies`、`emotion`、`potential`、`potential_energy`、`energy_floor`；`memory_type` 可以是 `"constraint"` 或 `"narrative"`，不能是 `"supersession"`）：

```bash
curl -X POST http://127.0.0.1:8765/v1/memories \
  -H "x-api-token: YOUR_TOKEN" \
  -H "x-project-id: myproject" \
  -H "Content-Type: application/json" \
  -d @memory.json
```

> 提示：如果不想手写完整 `Memory` 又要在 HTTP 侧创建约束，可以用 MCP `taodb_memorize(memory_type="constraint")` 写入同一项目库，或用 `taodb export` → 编辑 → `taodb import` 的 JSONL 往返（`export` 输出完整记录，最容易看清确切结构）。

召回：

```bash
curl -X POST http://127.0.0.1:8765/v1/recall \
  -H "Authorization: Bearer YOUR_TOKEN" \
  -H "x-project-id: myproject" \
  -H "Content-Type: application/json" \
  -d '{"query": "认证", "top_k": 10, "within_days": 30, "min_energy": 0.3, "order": "chronological"}'
```

叙事召回（带章回过滤）：

```json
{
  "persons": ["桑安歌"],
  "locations": ["场景:邯郸酒肆"],
  "narrative_span_days": 30,
  "chapter_span": 5,
  "top_k": 10,
  "include_superseded": false
}
```

取代与查看历史：

```bash
curl -X POST http://127.0.0.1:8765/v1/memories/01ARZ.../supersede \
  -H "x-api-token: YOUR_TOKEN" -H "x-project-id: myproject" \
  -H "Content-Type: application/json" -d '{"reason": "被原子交换取代"}'
# → {"ok":true,...,"energy_floor":0.3}

curl -X POST http://127.0.0.1:8765/v1/recall \
  -H "x-api-token: YOUR_TOKEN" -H "x-project-id: myproject" \
  -H "Content-Type: application/json" -d '{"include_superseded": true}'
```

## 配额与限流

限额按用户/token 执行，超限返回上述 JSON 错误与状态码：

- **月召回限额**（默认 1000 次/用户/月；0 = 不限）：recall 类接口（`/v1/recall`、`/v1/recall/constraints`、`/v1/recall/sensory`、`/v1/recall/narrative`、`/v2/recall`、`/v2/brief`）计入，超限返回 **429 `recall_quota_exceeded`**。计数为进程内按 UTC 月统计。
- **存储配额**（默认 100 MB/用户；0 = 不限）：ingest 检查项目库大小 + 待写入记录，超限返回 **413 `storage_quota_exceeded`**。
- **限流**（默认 600 请求/分钟/token；0 = 关闭）：返回 **429 `rate_limited`** + `Retry-After`。
- 请求体上限 2 MB；列表/范围参数有上限；越界值返回 400。

许可的 **seats/teams** 上限（v2.1.0）与上述按用户配额相互独立：超过许可上限返回 **402 `license_limit_exceeded`**，不是 429/413。

配额字段位于用户配置（`monthly_recall_limit`、`storage_quota_mb`）。安全范围与限制见 [SECURITY.md](../../SECURITY.md)，备份与迁移见 [迁移到 v2.0](migration-v2.md)，设计理念（HTTP 为商业/团队通道、MCP 为个人主入口）见 [设计哲学](philosophy.md)。

---

返回 [MCP 工具参考](api-reference.md) · [B-lite 架构与边界](b-lite.md) · [定价与许可](pricing.md)
