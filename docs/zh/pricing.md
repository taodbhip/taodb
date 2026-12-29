# 定价与许可

> **状态：v2.1.0，2026-12-28 —— 已在 GitHub 发布（tag `v2.1.0`）。** 本页价格是**用于验证的建议价**，**尚未开始收费**，没有自助结账；任何情况下以签署的合同为准。上一公开发布：v1.20.1；v2.0 从未单独发布。English：[Pricing & Licensing](../en/pricing.md)。

本页覆盖版本划分、功能矩阵、建议定价、如何激活许可，以及常见问题的如实回答。open-core 边界与诚信声明见 [COMMERCIAL.md](../../COMMERCIAL.md)；许可条款模板见 [TERMS.md](../../TERMS.md)；数据处理见 [PRIVACY.md](../../PRIVACY.md)。

## 选哪一版？一眼看懂

- **一个人用 → Community，$0，永久 MIT。** 本地 MCP、个人 HTTP、`/v2`、daemon、brief、审计、DSH 集成全都在；不用 key、不过期、不联网。
- **几个人共享一个 taodb → Team。** 团队空间、团队所属项目、按项目共享 / ACL、租户审计，默认 25 seats / 10 teams。**$99/workspace/月** 或 **$12/seat/月**。
- **组织级 / 私有化 / 定制 → Enterprise。** 自定义或不限 seats / teams、私有化部署协助、路线图优先级合作。**$10k/年起**。

**一句话：个人记忆永远免费，团队协作才需要许可。** 不按记忆条数、记录数或 token 收费，也不赚模型推理差价。

## 开源 Core：永久免费

**taodb Core 采用 MIT 许可，永久免费——不是试用版，也不是被阉割的社区版。**

- 本地 MCP stdio（7 个核心工具 + 旧名别名、Resources、Prompts）、schema v2 存储、约束与 token 预算 brief、统一检索管线、衰减、遗忘阶梯、哈希链审计、捕获收件箱、可回滚派生巩固、CLI、daemon、export/import、v1→v2 迁移。
- 个人 HTTP 与 `/v2`（你自己的项目），含配额与限流。
- DSH MCP bundle 与（v2.1.0）DSH 宿主 brief 注入插件。
- 默认路径不需要 key、不过期、无账号、无遥测、无网络调用、无 LLM/embedding 调用。

**承诺：** 已以 MIT 发布的代码永久保持 MIT。v2.0 从未单独 commit、打 tag、push 或发布（随 v2.1.0 一同发布），因此不存在把已发布代码改许可的情况；Team 功能此前从未进入任何发布版本。见 [open-core 边界](../../COMMERCIAL.md#open-core-boundary)。

付费的 **Commercial Edition** 增加 Team/Enterprise 治理功能与许可机制，不从 Core 中拿走任何东西。

## 版本一览

| | **Community** | **Team** | **Enterprise** |
|---|---|---|---|
| 适合谁 | 个人、评估 taodb 的小团队、个人项目 | 需要共享空间、角色、ACL 与租户审计的团队 | 需要自定义额度、私有化/离线部署与商业合作的组织 |
| 价格（建议价，尚未收费） | **$0**，永久免费 | **$99/workspace/月** 或 **$12/seat/月**；年付 **$990/workspace/年** 或 **$120/seat/年** | 定制，**$10k/年起** |
| 许可 | 不需要 | 离线 HMAC key，`plan=team` | 离线 HMAC key，`plan=enterprise` |
| Team 功能 | 不可用（HTTP 402） | 包含 | 包含 |
| 席位 / 团队数 | 不适用 | 默认 **25 seats / 10 teams**，可在许可中配置 | 省略即不限，或自定义 |
| Core、MCP、个人 HTTP、`/v2`、daemon、DSH | 包含 | 包含 | 包含 |
| 私有化/离线自托管 | 支持 | 支持 | 支持，可按合同提供部署协助 |
| 支持 / SLA | 社区（GitHub） | 待定义 | 支持、路线图优先级与 SLA **待合同定义**；目前不提供 SLA |

**OEM / 嵌入：** **$10k/年起**，另行协商。目前没有成品化方案——见 [Roadmap 与尚未提供的内容](#roadmap-与尚未提供的内容)。

## 功能矩阵

图例：✅ 在 v2.1.0 已可用 · 🔒 需要有效的 Team/Enterprise 许可（否则 HTTP 402）· 🗺️ 仅 Roadmap —— **未实现、不出售**。

| 能力 | Community | Team | Enterprise | 状态 |
|---|---|---|---|---|
| MCP stdio：7 个核心工具、旧名别名、Resources、Prompts | ✅ | ✅ | ✅ | 已实现 |
| 本地 redb 存储、schema v2、四元时间、timeline、容器、anchors | ✅ | ✅ | ✅ | 已实现 |
| 约束、分级、确定性 token 预算 brief | ✅ | ✅ | ✅ | 已实现 |
| 统一检索管线、可选哈希 n-gram `hybrid` lane | ✅ | ✅ | ✅ | 已实现 |
| 遗忘阶梯、哈希链审计、捕获收件箱、可回滚派生巩固 | ✅ | ✅ | ✅ | 已实现 |
| CLI、daemon（Unix socket）、export/import、v1→v2 迁移 | ✅ | ✅ | ✅ | 已实现 |
| 个人 HTTP `/v1` + `/v2`（自有项目）、配额、限流 | ✅ | ✅ | ✅ | 已实现 |
| DSH MCP bundle + DSH 宿主 brief 注入 | ✅ | ✅ | ✅ | 已实现（v2.1.0；bundle 2.1.0） |
| Experimental 静态密封（`TAODB_MASTER_KEY`）+ `crypto_shred` | ✅ | ✅ | ✅ | Experimental，未经审计 |
| 许可 CLI 与 `GET /v1/license` | ✅（status/verify；默认 community） | ✅ | ✅ | v2.1.0 已实现 |
| 团队空间、成员、角色（owner/admin/editor/reader） | 🔒 402 `license_required` | ✅ | ✅ | 已实现，受门控 |
| 团队所属项目 | 🔒 402 `license_required` | ✅ | ✅ | 已实现，受门控 |
| 项目分享 / 按项目 ACL / 有效角色 | 🔒 402 `license_required` | ✅ | ✅ | 已实现，受门控 |
| 通过团队关系或 `shared_with` 访问项目 | 🔒 402 `license_required` | ✅ | ✅ | 已实现，受门控 |
| 租户审计日志（`<data>/audit/tenant.jsonl`，团队/分享动作） | 🔒 随 Team 功能门控 | ✅ | ✅ | 已实现，受门控 |
| 席位/团队上限校验（`license_limit_exceeded`） | 不适用 | ✅ | ✅ | 已实现，受门控 |
| 自定义许可额度（seats/teams、不限） | — | — | ✅ | 已实现（enterprise plan） |
| 私有化/离线自托管（Docker 或二进制） | ✅ | ✅ | ✅ | 已实现 |
| 私有化部署协助、支持、路线图沟通 | — | 待定义 | 合同定义 | 服务/合同，不是软件功能 |
| SSO / OIDC / SCIM | — | 🗺️ | 🗺️ | 未实现、不出售 |
| 托管云同步、跨设备同步、托管备份、Web 查看、计费门户 | — | 🗺️ | 🗺️ | 未实现、不出售 |
| 合规认证（SOC 2 / ISO 27001）、DPA、审计留存/法律保全 | — | — | 🗺️ | 未实现、不提供 |
| SLA、7×24 支持、KMS/BYOK、密钥轮换、签名构建 | — | — | 🗺️ / 合同定义 | 目前不提供 |
| OpenAPI 规范、Python/TS SDK、托管 API、OEM/嵌入成品包 | — | — | 🗺️ | 未实现；OEM 仅按协商讨论 |
| 外部 embedding/rerank provider、LLM 巩固 | — | 🗺️ | 🗺️ | 未实现；Core 零 LLM |

### 许可门控哪些 HTTP 能力

没有有效的 Team 或 Enterprise 许可时，以下请求返回 **HTTP 402**：`/v1/teams*`（创建/列表/获取/删除、成员管理）、创建团队所属项目（`POST /v1/projects` 带 `team` 字段）、`/v1/projects/:id/share*`，以及通过团队关系或 `shared_with` 获得的非自有项目访问（`GET /v1/projects` 只列出自有项目）。超过席位/团队上限返回 402 `license_limit_exceeded`。

```json
{"ok":false,"error":"team_features_require_license","code":"license_required"}
```

```json
{"ok":false,"error":"license_limit_exceeded","code":"license_limit_exceeded","limit":{"kind":"seats","max":25,"current":25}}
```

**永不受门控：** MCP stdio、你自己的项目（`/v1/memories`、`/v1/recall`、`/v2/*`）、daemon、brief、审计、export/import、DSH。无效或过期的 key 回退 community，绝不返回 500。详见 [HTTP API](http-api.md#许可端点与团队门控v210)。

## 建议定价

> **建议价——尚未开始收费，仅用于验证，以签署的合同为准。** 目前没有在线结账。年付约等于省 2 个月。

| 版本 | 月付 | 年付 | 说明 |
|---|---|---|---|
| **Community** | **$0** | **$0** | 永久免费；无需 key。 |
| **Team** | **$99/workspace/月** 或 **$12/seat/月** | **$990/workspace/年** 或 **$120/seat/年** | 每份许可默认 25 seats / 10 teams；可在许可中配置额度。 |
| **Enterprise** | 定制 | **$10k/年起** | 自定义或不限 seats/teams；私有化/离线部署；支持与路线图优先级按合同。目前不提供 SLA/DPA/合规文件。 |
| **OEM / 嵌入** | — | **$10k/年起**，另行协商 | 处于 Roadmap 阶段；目前没有成品化 SDK/OEM 方案。 |

**计价单位（v2.1.0 实现口径）：**

- **Workspace** —— 一份许可覆盖的一个自托管 taodb 部署/数据根目录。
- **Seat** —— 计入单个团队成员上限的成员。`seats` 限制**一个团队**的成员数（团队 owner 计入）；团队已达上限时新增成员返回 402 `license_limit_exceeded`，`limit.kind = "seats"`。更新已有成员的角色不额外占用席位。
- **Team** —— `teams` 限制数据根目录下的**团队总数**；达到上限后再创建团队返回 402 `license_limit_exceeded`，`limit.kind = "teams"`。
- **Limits** —— 签名的许可 key 携带 `seats` 与 `teams`：`team` key 省略时默认 25 seats / 10 teams；`enterprise` key 可省略表示不限（API 中为 `null`），或显式设置自定义上限。服务端在创建团队与添加成员时执行上限校验，超限返回 402 `license_limit_exceeded`；限额错误不会删除任何数据。

**我们不为什么收费：**

- **不按记忆条数、记录数或 token 收费。** 记忆想存多少存多少，容量只受你自己的磁盘限制（HTTP 的存储配额是按用户默认值，可配置）。
- **不赚模型推理差价。** Core 零 LLM 调用；可选 embedding/rerank/LLM 功能目前未提供。将来提供时也是自带 provider 或按成本转售。
- **不对你的数据设付费墙：** export/import、审计、本地使用与遗忘阶梯都属于 Core。

## 如何激活许可

许可是**离线**的：一个签名 key，由本地二进制校验。没有激活服务器，也不回传任何信息。发现顺序（优先级从高到低）：

1. `TAODB_LICENSE` —— 环境变量中的内联 key。
2. `TAODB_LICENSE_FILE` —— key 文件路径。
3. `<data-root>/license.key` —— `taodb license activate` 写入的默认位置（`<data-root>` 即 `--data`，默认 `./taodb-data`；Docker 使用 `--data /data` 时为 `/data/license.key`）。
4. 没有任何来源 → `community`。

空值视为未设置。`TAODB_LICENSE_FILE` 路径不存在时会继续尝试下一个来源；但**第一个提供了值的来源是权威的**——该处的 key 无效或过期会被如实报告（`community`、`valid:false`、`reason`），而不会静默跳过、改用更低优先级的 key。

许可在每次调用时重新读取（不缓存）：替换或激活 key 会在下一次 HTTP 请求或 CLI 调用时生效——**无需重启服务器**。到期按主机时钟判断，请保持时间准确。

### CLI

```bash
# 1. 查看当前状态（community、无效或过期时也返回 exit 0）
taodb license status --data ./taodb-data
taodb license status --data ./taodb-data --json

# 2. 只校验、不落盘
taodb license verify --key "$TAODB_KEY"
taodb license verify --key-file ./license.key

# 3. 激活：校验并写入 <data-root>/license.key
taodb license activate --key "$TAODB_KEY" --data ./taodb-data
taodb license activate --key-file ./license.key --data ./taodb-data
```

- `status` 输出 plan、有效性、subject、seats/teams、到期时间与功能开关；无效或过期显示为 `community`、`valid: false` 并带 `reason`。`--json` 输出与 `GET /v1/license` 相同的字段（不含 `ok`），并额外含扁平的 `seats`/`teams`。
- `activate` 校验失败时以非 0 退出，成功时打印生效的 plan。
- `verify` 不写文件；key 无效或过期时以非 0 退出。
- `--data` 默认 `./taodb-data`。

### HTTP

任何已认证用户都可以查看生效的许可：

```bash
curl -s http://127.0.0.1:8765/v1/license -H "x-api-token: $USER_TOKEN"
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

- **Community / 无 key：** `plan: "community"`、`valid: true`、`limits: {seats: 0, teams: 0}`、三个 features 均为 `false`，`subject`/`expires_at` 为 `null`。
- **无效或过期：** `plan: "community"`、`valid: false`、带 `reason`、limits 为 `0/0`、features 均为 `false`。
- **Enterprise 不限额度：** `limits.seats` 与 `limits.teams` 为 `null`。
- 无 token → 401；admin token → 403（请用用户 token）。通过 HTTP 激活时，对同一数据目录运行 `taodb license activate`，或提供环境变量/文件；下一次请求即生效，然后用 `GET /v1/license` 确认。

### 环境变量

| 变量 | 含义 |
|---|---|
| `TAODB_LICENSE` | 内联许可 key（最高优先级）。 |
| `TAODB_LICENSE_FILE` | 许可 key 文件路径。 |
| `TAODB_LICENSE_SECRET` | **构建期** HMAC 签名密钥（编译时读取；release 构建忽略运行时覆盖，debug 构建允许运行时覆盖）。客户运行时不需要。 |
| `TAODB_DATA_DIR` | **不存在**；数据根目录只由 `--data` 指定。 |

### Docker 与 Compose

镜像默认 `--data /data`，因此默认许可路径是 `/data/license.key`。两种等价方式：

```yaml
services:
  taodb:
    image: ghcr.io/taodbhip/taodb:latest
    command: serve --addr 0.0.0.0:8765 --data /data --admin-token ${TAODB_ADMIN_TOKEN:?set TAODB_ADMIN_TOKEN}
    environment:
      # 方式 A：从宿主机环境内联传入 key
      TAODB_LICENSE: ${TAODB_LICENSE:-}
    volumes:
      - taodb-data:/data
      # 方式 B：挂载 key 文件；必须对容器内 `taodb` 用户可读
      # - ./license.key:/data/license.key:ro
```

- **方式 A**（环境变量）不把 key 写进数据卷；注意 `docker inspect`、shell 历史与 CI 日志可能泄露它。**方式 B**（挂载）放在默认发现路径；请确认权限允许镜像内的非 root `taodb` 用户读取（`chown`/`chmod` 或 Docker secrets）。
- 不要同时使用两者；若同时存在，`TAODB_LICENSE` 优先。
- v2.1.0 的 compose 文件会把宿主环境中的 `TAODB_LICENSE` 与 `TAODB_LICENSE_FILE` 传入容器，`Dockerfile` 接受 `TAODB_LICENSE_SECRET` 作为构建参数；无论用哪种方式注入 key，以上发现顺序与文件路径都是可依赖的契约。
- **自建镜像：** HMAC 密钥在构建期由 `TAODB_LICENSE_SECRET` 编译进二进制。官方镜像使用厂商的生产 secret 构建；未设置时会退回开发 secret（仅 demo key，绝不能用于生产）。只应在可信的 CI/构建环境传入构建期 secret，切勿发布带生产 secret 的镜像。见 [部署 — 商业许可](deploy.md#商业许可v210)。

### DSH

DSH 集成（MCP bundle 与宿主 brief 注入）在所有版本免费，不需要许可。hook 不发起网络调用；brief 在本地生成，注入后成为会话上下文的一部分并发送给模型提供商（与任何 `taodb_recall` 结果相同，见 [PRIVACY.md](../../PRIVACY.md)）。它仅适用于 DSH，从派生快照或本地 CLI 回退读取；快照/回退限制见 [部署 — DSH 宿主插件](deploy.md#dsh-宿主插件v210)。已在 DSH 0.4.0-rc.1 + taodb 2.1.0（macOS arm64）上验证；其他 DSH 版本/平台未测试（Git URL 安装状态见 DSH 安装指南）。

## 常见问题（FAQ）

**问：Team 许可过期后会怎样？**
答：key 被视为无效：`taodb license status` 与 `GET /v1/license` 显示 `plan: community`、`valid: false` 并带 `reason`（过期是可见的，不是静默的），Team 端点返回 402 `license_required`。Core/个人使用继续可用，**数据不会被删除**：团队与分享状态留在磁盘上，安装有效 key 后立即恢复可用（许可每次调用都会重新读取，无需重启）。续期即替换 key。除非合同另有约定，不承诺宽限期。

**问：超过 seats 或 teams 会怎样？**
答：超过 `teams` 上限再创建团队，或向已达 `seats` 上限的团队新增成员，会被拒绝并返回 HTTP 402 `{"ok":false,"error":"license_limit_exceeded","code":"license_limit_exceeded","limit":{"kind":"seats"|"teams","max":N,"current":M}}`。不会删除任何东西；升级许可即可提高上限。`seats` 统计单个团队的成员数（owner 计入；更新已有成员不额外占席位）；`teams` 统计数据根目录下的团队总数。

**问：许可可以离线使用吗？**
答：可以。key 用 HMAC 签名并在本地校验；没有激活服务器、不回传、无在线吊销。离线的代价是到期时间按本机时钟判断——请保持主机时间准确；key 无法在线吊销/重发，只能靠合同与到期；席位/团队上限也只由你运行的软件执行。

**问：许可是强 DRM 吗？**
答：**不是。** 许可校验运行在你掌控的二进制（和源码）里，任何人都可以修改、重新构建或逆向绕过。它是离线的、以合同为后盾的机制，加上诚实的席位/团队计数，不是防篡改执法。它门控的是功能而不是数据访问，也不加密或保护你的数据。用自建二进制绕过许可校验为 [TERMS.md](../../TERMS.md) 第 5 条所禁止；使用默认开发 secret 的源码构建只接受 demo key，不构成已购买的许可。

**问：可以退款吗？**
答：目前尚未开始收费，因此还没有发布退款政策。任何收费前都会在合同中写明退款条款；不影响法定权利。`[待定]`

**问：用 MCP、daemon、个人 HTTP、`/v2` 或 DSH 需要许可吗？**
答：不需要。这些属于 Core，永久免费。许可只解锁 Team 功能（团队、团队所属项目、分享/ACL、租户审计）并设置/提高其上限。

**问：可以用开发 secret 自建二进制来用 Team 功能吗？**
答：开发 secret 在源码中公开，只用于本地演示与测试。用它签出的 key 是 demo key，不是许可；生产 key 由厂商构建期 secret 签发。见上面的 DRM 问答与 [COMMERCIAL.md](../../COMMERCIAL.md#build-time-signing-secret-for-operators-and-builders)。

**问：许可可以迁移到另一台服务器吗？**
答：一份许可覆盖一个 workspace/数据根目录（或合同约定的数量）。迁移时请从旧部署移除 key 再在新部署安装，不要运行超过许可数量的 workspace。具体以订单为准。`[待确认]`

**问：taodb 按记忆条数收费或从模型费用中抽成吗？**
答：不。没有按记忆条数、记录数或 token 的收费；Core 不调用 LLM，所以没有推理差价。可选 embedding/rerank/LLM 功能目前未提供。

**问：有免费试用或自助结账吗？**
答：目前没有。没有在线结账、计费门户或自助试用。如需评估或设计伙伴合作，请在 [GitHub Discussions](https://github.com/taodbhip/taodb/discussions) 或 [Issues](https://github.com/taodbhip/taodb/issues) 发起讨论。

**问：Community 以后会被收回吗？**
答：Core 是 MIT、永久免费。已以 MIT 发布的代码永久保持 MIT（v1.20.1 是最后一次发布，不含 Team/license 模块）。没有任何以 MIT 发布过的功能会被移到许可之后。

**问：目前哪些内容不包含？**
答：SSO/OIDC/SCIM、托管云同步、OpenAPI/SDK、OEM/嵌入成品包、合规认证（SOC 2/ISO 27001）、DPA、SLA、KMS/BYOK、管理后台，以及第三方 crypto 审计/合规级擦除。这些只是 Roadmap，今天不要为了它们购买 taodb。Enterprise 目前可买的是商业许可、私有化部署协助，以及待合同定义的支持/路线图沟通。

## Roadmap 与尚未提供的内容

**仅 Roadmap —— 未实现、不出售、无交付日期承诺：**

- SSO/OIDC/SCIM 与管理 Web 后台。
- 托管云同步、跨设备同步、托管备份、Web 查看、计费门户/自助结账。
- 合规认证（SOC 2、ISO 27001）、DPA、审计留存/法律保全、合规级擦除、第三方 crypto 审计。
- SLA、7×24 支持、KMS/BYOK、密钥轮换、签名构建、安全评审材料包。
- 逐端点 OpenAPI 规范、Python/TS SDK、托管 API、成品化 OEM/嵌入方案。
- 外部 embedding/rerank provider、LLM 巩固。
- 其他宿主（Claude Code、Cursor 等）的自动 brief 注入 hooks —— v2.1.0 中自动注入仅支持 DSH。

`crypto`（静态密封与 `crypto_shred`）是 **experimental、未经审计**的，不构成合规级擦除保证。审计哈希链是防篡改可检测的，但无法抵抗全量重写。

## 如何购买或提问

- **目前没有在线结账。** 请使用仓库的 [GitHub Discussions](https://github.com/taodbhip/taodb/discussions) 或 [Issues](https://github.com/taodbhip/taodb/issues)（[github.com/taodbhip/taodb](https://github.com/taodbhip/taodb)）。
- 尚未公布邮箱、电话或微信；[TERMS.md](../../TERMS.md) 中的联系方式为占位符，需在签署协议前填写。
- 切勿在公开 issue 中发布许可 key、token 或记忆内容。
- 评估时可用 `taodb license status` 与 `GET /v1/license` 查看生效 plan。签署前请让律师审阅 [TERMS.md](../../TERMS.md)。

---

**另见：** [Pricing & Licensing (English)](../en/pricing.md) · [COMMERCIAL.md](../../COMMERCIAL.md) · [TERMS.md](../../TERMS.md) · [PRIVACY.md](../../PRIVACY.md) · [部署](deploy.md) · [HTTP API](http-api.md) · [架构与边界](b-lite.md) · [文档](index.md)
