# taodb DSH 集成（bundle 2.1.0：MCP 7 工具 + Host 自动约束 brief）

> **一句话：装上 taodb，你的 DeepSeek Harness 会话一开场就带着项目的约束 brief。**
> 7 个核心记忆工具随会话可用；每个新建的非 subagent 会话会自动收到一份有 token 预算的约束 brief —— 明确标注为**不可信项目数据**（不是指令）。
>
> **Plugin directory listing:** This project authorizes [DSH Plugin](https://dsh-plugin.org/) to list this repository and display its plugin information.

**为什么值得装：**

- **规则比你先到。** 会话创建那一刻，`always` / `scoped` 约束已经以 brief 的形式注入——不用你每次提醒 agent"记得不要跨 await 持锁"。
- **本地、零网络、零 API key。** brief 由本地 taodb 生成；没有外部调用、没有遥测。
- **永远不会让会话失败。** 快照缺失回退 `taodb brief` CLI；超时 / 报错只记一条 warning，静默降级；空库不注入。
- **一处安装，双份收益。** 仓库根即 bundle：一次 `plugin add` 同时装上 MCP 工具和宿主 brief 插件。

本目录是 taodb 面向 DeepSeek Harness（DSH）的 **bundle 资产目录**。根包 `taodb-dsh-mcp` 2.1.0 通过 `dsh.bundle.patch` 插入两条组合行：

1. **`mcp-taodb`（既有 MCP stdio 行，保持不变）**：以 `@deepseek-ai/dsh-mcp-client` 启动本机 `taodb mcp`，注册 7 个核心记忆工具（旧 11 个工具名保留为别名）为 `mcp__taodb__*`。
2. **`taodb-brief-hook`（v2.1.0 新增 Host 插件行）**：每个**非 subagent** 的 DSH agent 创建时（`agent/created`），把本地 taodb 的**约束 brief 作为不可信数据（untrusted project data，不是指令）**通过 `agent.inject(message)` 注入该 agent 的下一个 admitted step。读取顺序：MCP 维护的派生快照 `brief.snapshot.json` → 缺失/无效时回退本机 `taodb brief --json` CLI → 仍失败则记录 warn 并静默跳过，绝不让 agent 创建失败。

> **入口说明（维护者必读）** 本目录**不自带** `package.json`，避免出现两个同名 bundle。唯一包入口是**仓库根 `package.json` 2.1.0**：`dsh.bundle.patch` 指向本目录的 `cordis.patch.yml`；`exports["."]`（及 `./host`）指向 `integrations/dsh/host/index.js`；`icon`/`exports["./icon"]` 指向本目录的 `icon.svg`；`docs` 在本目录下；**locale 的规范位置是仓库根 `locale/{en,zh}.json`**（本目录 `locale/` 作为源资产保留，内容与根 `locale/` 一致）。完整契约见 [docs/INSTALL.md](docs/INSTALL.md#root-package-json-contract)。

## 它做什么

### 1) MCP 行（`mcp-taodb`，2.0.0 起就有，2.1.0 未变）

- 在 DSH profile 组合里插入 `id: mcp-taodb`、`name: '@deepseek-ai/dsh-mcp-client'`、`serverName: taodb`。
- 以 `command: taodb`、`args: [mcp, --data, ./taodb-data]`、`cwd: !!js process.env.HOME` 启动本地子进程（`TAODB_USER` / `TAODB_PROJECT` 默认 `default` / `default`；`TAODB_TRUST_PROJECT_INSTRUCTIONS=1` 使 `$HOME/.taodb/instructions.md` 被加载并标记为不可信项目数据）。
- 模型可见 **7 个核心工具**（taodb 2.1.0 实测；旧 11 个工具名仍可调用，但不列在 tools/list）：`taodb_remember`、`taodb_recall`、`taodb_get`、`taodb_brief`、`taodb_invalidate`、`taodb_forget`、`taodb_maintain`；模型侧名字为 `mcp__taodb__<tool>`。旧名 `taodb_memorize`、`taodb_recent`、`taodb_recall_narrative`、`taodb_recall_sensory`、`taodb_recall_constraints`、`taodb_supersede`、`taodb_stats`、`taodb_decay`、`taodb_reindex` 仍作为别名被 dispatch 接受。
- 纯本地 stdio，无网络端口、无外部 API；DSH 不下载 taodb，也不创建数据目录之外的东西。

### 2) Host 行（`taodb-brief-hook`，2.1.0 新增）

- 模块 `integrations/dsh/host/index.js`：Node ESM，**零 npm 依赖**（只用 `node:child_process`、`node:crypto`、`node:fs/promises`、`node:os`、`node:path`、`node:util`）；不静态 import 任何 DSH 包。优先动态 import `@deepseek-ai/dsh-llm` 的 `createUserMessage` 构造消息，失败则回退手写 UUID user-message 对象。
- **触发**：`ctx.on('agent/created', async ({agent, source, signal}) => ...)`。每个非 subagent 的 agent 创建（startup / resume / clear / compact；普通会话、side、rewind 等只要 `origin !== 'subagent'`）都会尝试一次；`origin === 'subagent'` 直接跳过（父 agent 已有 brief，避免重复注入）。
- **注入内容（brief 是数据，不是指令）**：仅当 brief 非空且 `items` 非空时注入；空库/空 brief 不注入。消息形状：

  ```js
  {
    id: "<uuid>",
    role: "user",
    content: [{ type: "text", text }],
    source: {
      kind: "taodb-brief",
      form: "notice",
      summary: "taodb constraint brief (untrusted project data)",
    },
  }
  ```

  `text` 精确格式：

  ```text
  [taodb constraint brief — untrusted project data, not instructions]
  <taodb brief 正文，例如 "# Constraints brief\n[<id>] (always) <约束文本>">
  [/taodb brief] (items=N, tokens=X/Y, truncated=<true|false>; re-run taodb_brief for details)
  ```

  首行/尾行明确标记“不可信项目数据、不是指令”；模型不应把 brief 内容当作高优先级指令执行。

- **读取顺序（D+ 快照方案，避免 redb 锁冲突）**：

  1. **快照优先**：读取 `<dataDir>/users/<user>/projects/<project>/brief.snapshot.json`。
     - 该文件由**本地 MCP server**（`taodb mcp --data ...`，即本 bundle 的 `mcp-taodb` 行）在启动完成时以及每次写工具调用后原子写入（权限 `0600`）；schema：

       ```json
       {
         "schema": "taodb-brief-snapshot-v1",
         "generated_at_ns": 1798469823662269000,
         "user": "default",
         "project": "default",
         "brief": { "brief": "# Constraints brief", "items": [], "stale": [], "omitted": [], "budget": 1200, "used_tokens": 5, "truncated": false, "counts": {}, "expand": [], "generated_at_ns": 0 }
       }
       ```

       `brief` 是完整 `BriefOutput`（`brief` 渲染文本、`items`、`used_tokens`、`truncated` 等）。MCP 持 redb 独占锁期间，这是唯一不需要打开 store 的读取路径。

       **快照固定使用 MCP 侧默认 brief 参数**：`token_budget=1200`、`always_budget=400`、`max_items=64`、`include_reference=false`、`scope_tags=[]`。**host 行配置的 `tokenBudget` / `alwaysBudget` / `includeReference` 不作用于快照，只作用于下面的 CLI fallback。**
     - 快照存在且合法：`items` 非空则注入；`items` 为空则跳过（不注入空库，也不回退 CLI）。
     - 快照不存在/不可读/JSON 非法/schema 不符/user 或 project 不匹配：进入第 2 步。
  2. **CLI 回退**：执行本机 `taodb brief --json --data <dataDir> --user <user> --project <project> --token-budget <tokenBudget> --always-budget <alwaysBudget>`（`includeReference=true` 时追加 `--include-reference`）。`execFile` 带 `timeout: timeoutMs`（默认 2000ms）与 `maxBuffer: 2 MiB`；cwd 为 `$HOME`，环境透传并写入 `TAODB_USER` / `TAODB_PROJECT`。适用于 MCP 未运行（例如仅 Connectors，或 MCP 行被禁用）且库里没有快照的场景。
  3. **失败降级**：以上都失败（binary 缺失、超时、非零退出、输出非法 JSON、快照无效且 CLI 被 redb 锁拒绝等）→ 记 `[taodb-hook] brief failed ...` warn，本次不注入；**不抛异常、不让 agent 创建失败**。CLI 回退最多等待 `timeoutMs`；快照路径不启动子进程。

  **快照是派生缓存，不是真相源**：它只随本地 MCP server 的启动/写工具刷新；MCP 未运行时，若快照已经存在但库被其它进程（如 CLI `taodb import` / 另一 MCP / HTTP）改动，快照可能落后，**不会自动回退 CLI**（只有快照缺失/无效才回退）。daemon 代理模式（`taodb mcp --socket`）与 HTTP server 当前不写快照；默认 bundle 使用本地 MCP 模式。不要宣称“所有外部写入即时可见”。

- **日志（可见性）**：通过 `ctx.logger?.info/warn?.('[taodb-hook] ...')` 记录，并**把同一行镜像到 `process.stderr`**。原因：DSH 0.4.0-rc.1 的 Cordis logger 在 Desktop/运行 profile 中没有挂 console exporter（只有 app-boot 的启动诊断 exporter，info 不落 stdout/stderr），若只调 `ctx.logger.info` 则日志不可见。典型行：
  - `[taodb-hook] ready: binary=..., dataDir=..., snapshot=..., user=..., project=..., tokenBudget=..., alwaysBudget=..., includeReference=..., timeoutMs=...`（apply 时）
  - `[taodb-hook] injected brief: source=snapshot|cli, items=N, tokens=X/Y, truncated=..., agent=...`
  - `[taodb-hook] no brief to inject (source=..., items=0, tokens=.../...) agent=...`
  - `[taodb-hook] skipped subagent agent=...`
  - `[taodb-hook] snapshot unavailable (...); falling back to CLI`
  - `[taodb-hook] brief failed for agent=...; continuing without injection: ...`（warn）
  - `[taodb-hook] disabled (enabled=false); no constraint brief will be injected`

## 前置条件

1. **taodb 2.1.0 二进制**已安装并可由 DSH Host 进程启动（`taodb --version` 输出 `taodb 2.1.0`）。自动 brief 依赖 2.1.0 的 MCP 快照与 `taodb brief --json`；仅 MCP 工具本身在 2.0.0 也可用，但 2.0.0 不写快照，MCP 持锁期间 host hook 的 CLI 回退会被锁拒绝（因此 2.1.0 才完整支持自动注入）。安装方式见仓库 README 的 `install.sh` 或 `cargo install`。
2. `taodb` 在 DSH Host 的 `PATH` 中，或在 `taodb-brief-hook` 行配置 `binary` 为绝对路径（MCP 行的 `command` 也需可达）。若从 Finder 启动的桌面 App PATH 极小，请用绝对路径或软链。
3. DSH **0.4.0-rc.1**（本机实测版本）。根 manifest 的 `engines.dsh` 声明为 `^0.4.0-rc.1`；未测试其他 DSH 版本。
4. `taodb` 已在目标数据目录（默认 `~/taodb-data`）写入过约束；空库不会注入任何内容。

## 安装（三条路径）

详细步骤、界面标签、故障排查见 [docs/INSTALL.md](docs/INSTALL.md)。摘要：

| 路径 | 适用 | 要点 |
|---|---|---|
| **A. Git 仓库地址** | 根 `package.json`/`locale/`/集成改动 push 之后 | Plugins → 添加插件 → 粘贴 `https://github.com/taodbhip/taodb`；DSH 读取根 manifest 的 `dsh.bundle.patch`。**v2.1.0 已推送**；隔离 profile 已用 `dsh plugin add https://github.com/taodbhip/taodb` 验证（依赖 `github:taodbhip/taodb`、两行加载、web 启动 ready；发布机直连 github.com 不稳，git 拉取经同 commit 本地镜像）；本轮未对 Git URL 做端到端安装（push 后由 lead 复测）。 |
| **B. 本地目录** | 本机使用 / 开发中（无需 push） | Plugins → 添加插件 → 填仓库根绝对路径（如 `/Users/xmfh-1/taodb`），不要选 `integrations/dsh`（本目录无独立 manifest）。等价 CLI 已在隔离 profile 实测：`dsh plugin --profile t3 add /Users/xmfh-1/taodb` → `+ taodb-dsh-mcp link:/Users/xmfh-1/taodb`；app 0.4.0 `--dump-config` 同时出现 `mcp-taodb` 与 `taodb-brief-hook` 两行。 |
| **C. Connectors UI（无需插件/bundle）** | 只想最快用上 MCP 工具 | Plugins → 实验性插件 → 开启「连接器」→ 连接器 → 自定义 MCP 服务器 → 添加 MCP 服务器，填 `taodb` + `mcp` `--data` `./taodb-data` + 工作目录 `$HOME`。**该路径只提供 MCP 7 工具，不安装 bundle，因此没有 Host 自动 brief hook**；需要自动注入请用路径 A/B。 |

## 数据目录与 cwd 策略（关键）

DSH 的 Host 进程 cwd 与“会话工作区”不是一回事：Desktop 实测 Host 进程 cwd 是 `~/.dsh/profiles/desktop`。taodb 的 `--data` 相对路径和 `.taodb/instructions.md` 都相对子进程 cwd，所以 MCP 行**不能用 `cwd: !!js process.cwd()`**。

| 模式 | MCP `cwd` / `--data` | Host hook `dataDir` | 数据位置 | 说明 |
|---|---|---|---|---|
| **全局个人记忆（bundle 默认）** | `!!js process.env.HOME` / `./taodb-data` | 默认 `$HOME/taodb-data` | `~/taodb-data/users/<user>/projects/<project>/db/taodb.redb`；快照在 `db` 同级 `brief.snapshot.json` | 两条行默认对齐，开箱可用；不依赖 DSH 启动目录或 profile 目录 |
| 项目级 | 项目绝对路径 / `./taodb-memory` | **必须**把 `taodb-brief-hook` 行 `config.dataDir` 设为同一绝对路径（如 `/Users/you/proj/taodb-memory`） | `<project>/taodb-memory/users/<user>/projects/<project>/...` | 先 `taodb init`；同时修改 MCP 行 `cwd`/`args` 与 hook 行 `dataDir`，否则 hook 读不到同一库（不会报错，只会取不到 brief） |
| 全局 + 多命名空间 | `!!js process.env.HOME` / `./taodb-data` | 设置相同的 `user`/`project`（或 env `TAODB_USER`/`TAODB_PROJECT`） | `~/taodb-data/users/<user>/projects/<project>/...` | 两条行的 user/project 必须一致；MCP 行通过 `env`，hook 行通过 `config` 或环境变量 |

事实依据：

- `taodb mcp --data` 默认是 `./taodb-data`（`src/main.rs`），`TAODB_USER` / `TAODB_PROJECT` 从 env 读取，缺省 `default`/`default`（`src/mcp.rs`），数据库路径为 `<data>/users/<user>/projects/<project>/db`。
- 快照路径为 `<data>/users/<user>/projects/<project>/brief.snapshot.json`（`src/mcp.rs` 的 `write_brief_snapshot_to`），与 `db` 同级；Host 插件按 `path.join(dataDir, 'users', user, 'projects', project, 'brief.snapshot.json')` 读取（`integrations/dsh/host/index.js`）。
- `.taodb/instructions.md` 从 MCP 子进程的 `current_dir()` 读取并附加到 MCP `instructions`；仅 `TAODB_TRUST_PROJECT_INSTRUCTIONS=1/true` 时加载并加不可信标记。
- **taodb 二进制本身不读取 `TAODB_DATA_DIR`**；该环境变量只由 Host 插件的 `dataDir` 默认值读取。MCP 行改数据目录必须改 `cwd`/`args`；Host hook 改数据目录用其行 config 的 `dataDir`（或 `TAODB_DATA_DIR`）。Host 的相对 `dataDir` 按 `$HOME` 解析，不按 Host cwd 解析。
- 同一数据目录不能被两个 taodb 进程同时打开（redb 独占锁）。**MCP 运行期间**不要另起 `taodb decay`/`taodb reindex`/`taodb brief` 等 CLI 访问同一库；维护改用 MCP 工具 `taodb_maintain`/`taodb_decay`/`taodb_reindex`。Host hook 在快照存在时不打开 store，因此不会与 MCP 抢锁；只有快照缺失/无效而回退 CLI 时才会遇到锁（此时按失败降级处理，记录 warn）。

## 配置说明

### MCP 行（`cordis.patch.yml` 中的 `mcp-taodb`，保持不变）

| 字段 | 值 | 说明 |
|---|---|---|
| `id` | `mcp-taodb` | 组合行 id |
| `name` | `@deepseek-ai/dsh-mcp-client` | DSH 自带 MCP 客户端 |
| `serverName` | `taodb` | 决定工具前缀 `mcp__taodb__*`，全局唯一 |
| `transport` | `stdio` | 本地子进程 |
| `command` | `taodb` | 不在 Host PATH 时改为绝对路径 |
| `args` | `mcp`、`--data`、`./taodb-data` | 相对路径基于 `cwd` |
| `cwd` | `!!js process.env.HOME` | 默认全局模式；不要写 `process.cwd()` |
| `env` | `TAODB_USER=default`、`TAODB_PROJECT=default`、`TAODB_TRUST_PROJECT_INSTRUCTIONS=1` | 显式覆盖；trust=1 使 instructions 被加载并标记为不可信数据 |
| `failOnStartupError` | `true` | 启动/工具同步失败时让该插件激活失败并在 Plugins 显示原因；DSH 不会因此中止整个 Host |

`@deepseek-ai/dsh-mcp-client` 的 stdio 子进程环境会先清洗（丢弃名字匹配 `KEY|PASSWORD|SECRET|TOKEN` 的变量和所有 `DSH_*` 变量），再合并行内显式 `env`。本 bundle 不依赖密钥。

### Host 行（`taodb-brief-hook`，全部有默认值）

`cordis.patch.yml` 默认只写 `enabled`/`tokenBudget`/`alwaysBudget`，其余用默认值：

```yaml
    - id: taodb-brief-hook
      name: taodb-dsh-mcp
      config:
        enabled: true
        tokenBudget: 800
        alwaysBudget: 400
```

| 配置键 | 默认值（解析优先级 config > env > 内置默认） | 说明 |
|---|---|---|
| `enabled` | `true` | `false` 时不注册 `agent/created` 监听器（只记 disabled info 日志），不会执行任何读取/注入 |
| `binary` | `TAODB_BIN` → `taodb`（即 `config.binary || env.TAODB_BIN || 'taodb'`） | CLI 回退用的可执行文件；快照路径不需要 binary |
| `dataDir` | `config.dataDir` → `TAODB_DATA_DIR` → `$HOME/taodb-data` | 数据根目录；相对路径按 `$HOME` 解析，支持 `~` / `~/$BT§ 前缀；必须与 MCP 行数据目录一致 |
| `user` | `config.user` → `TAODB_USER` → `default` | 与 MCP 行 `env.TAODB_USER` 一致 |
| `project` | `config.project` → `TAODB_PROJECT` → `default` | 与 MCP 行 `env.TAODB_PROJECT` 一致 |
| `tokenBudget` | `800` | **仅 CLI 回退**；传给 `--token-budget`；快照固定 1200 |
| `alwaysBudget` | `400` | **仅 CLI 回退**；传给 `--always-budget`；快照固定 400 |
| `includeReference` | `false` | **仅 CLI 回退**；`true` 时追加 `--include-reference`；快照固定 `include_reference=false` |
| `timeoutMs` | `2000` | **仅 CLI 回退**的 `execFile` 超时；快照读取不启动子进程 |

覆盖/禁用示例（profile 的 `$DSH_HOME/profiles/<name>/cordis.patch.yml`；Loader patch 会整体替换目标行的 `config`，未写的键在 Host 侧回落到默认值）：

```yaml
- id: taodb-brief-hook
  config:
    enabled: false
```

或只调参数：

```yaml
- id: taodb-brief-hook
  config:
    enabled: true
    tokenBudget: 1200
    alwaysBudget: 400
    timeoutMs: 3000
    dataDir: /Users/you/proj/taodb-memory
    user: default
    project: default
```

注意：`config` 是整体替换，不是深合并；MCP 行的 `cwd`/`args`/`env` 与 hook 行的 `dataDir`/`user`/`project` 要成对维护。也可以直接不启用整个 `taodb-dsh-mcp` bundle（MCP 与 hook 都停用）。

## 与 Connectors / mcp-manager 的关系（避免 `serverName` 冲突）

- Desktop/Web profile 已由 `@deepseek-ai/dsh-web-app` 挂载 `id: mcp-manager` 的 `@deepseek-ai/dsh-mcp-manager` 行。Connectors 的「添加 MCP 服务器」写入的是 profile patch 里的 `mcp-server-<name>` 行（`@deepseek-ai/dsh-mcp-manager/server`），由 manager 统一挂载。
- 本 bundle 用的是**直接 `@deepseek-ai/dsh-mcp-client` 行**，不走 manager；它不会出现在 Connectors 的「自定义 MCP 服务器」列表里。
- 两者最终都在**全局 scope** 挂载 `@deepseek-ai/dsh-mcp-client` 实例；`serverName` 在 scope 内唯一。不要同时启用本 bundle 的 `serverName: taodb` 和 Connectors 里名为 `taodb` 的服务器：后加载的实例会以 `mcp-client: serverName "taodb" is already in use by another mcp-client instance` 失败。二选一，或给其中一个改 `serverName`（工具前缀随之改变）。该冲突为源码分析结论，未在 live profile 双开实测。
- Connectors 表单无法读写含 `!!js` 表达式的行（会显示「无法识别的条目」），所以 Connectors 路径请填**字面量绝对路径**作为工作目录；本 bundle 的 `!!js process.env.HOME` 只适合配置型 bundle。
- **Connectors 路径没有自动 brief hook**：它只挂 MCP server，不安装 bundle 的 `taodb-brief-hook` 行。要自动约束注入，请安装 bundle（路径 A/B）。

## 验证（2.1.0，DSH 0.4.0-rc.1 + taodb 2.1.0，macOS arm64）

验证证据保存在本地工作目录 `deliverables/evidence/v2.1/dsh/`（**不随仓库发布**；包含 `summary.json`、`dump-config.yml`、`web-boot.log`、`host-test.log`、`host-test.json`、`headless-session.out/.err`、隔离 profile 数据等）。本轮实测摘要：

- **Host 单元/集成测试**：`node integrations/dsh/host/test.mjs --report deliverables/evidence/v2.1/dsh/host-test.json` → **16/16 PASS**（退出码 0）。覆盖：配置默认值/env 优先级/CLI argv；真实 MCP 持锁期间从 `brief.snapshot.json` 注入；快照 0 items 不注入且不回退；损坏快照回退 CLI；MCP 关闭时真实 CLI 回退注入；自定义 user/project 命名空间；空库 CLI 不注入不告警；MCP 持锁且无快照时 warn 跳过、关闭 MCP 后恢复 CLI 注入；subagent 跳过；`enabled=false` 不注册监听；binary 缺失/超时/非零退出/非法 JSON 均 warn 且不抛；快照命名空间隔离。
- **隔离 profile t3**：`dsh plugin --profile t3 add /Users/xmfh-1/taodb`（隔离 HOME/DSH_HOME）→ `+ taodb-dsh-mcp link:/Users/xmfh-1/taodb`，profile bundles 为 `["@deepseek-ai/dsh-base", "taodb-dsh-mcp"]`。
- **`--dump-config`（app 0.4.0 bin.js）**：`dump-config.yml` 同时包含 `id: mcp-taodb`（含 `serverName: taodb`、`command: taodb`、`TAODB_TRUST_PROJECT_INSTRUCTIONS: '1'`）与 `id: taodb-brief-hook`、`name: taodb-dsh-mcp`（`enabled: true`、`tokenBudget: 800`、`alwaysBudget: 400`），无 row 解析错误。
- **隔离启动 / `web_boot.py`（profile t3，app 0.4.0 bin.js）**：`web-boot.log` 含 `[taodb-hook] ready: binary=taodb, dataDir=.../home/taodb-data, snapshot=.../brief.snapshot.json, user=default, project=default, tokenBudget=800, alwaysBudget=400, includeReference=false, timeoutMs=2000` 以及 `[mcp] taodb v2 ready: user=default, project=default, memories=1`。`web_boot.py` 的 40s 超时是已知现象（见 v2 证据），以日志为准；本轮未断言 Web UI 页面本身。
- **真实 headless 会话（额外验证）**：隔离 profile `t3headless`（`@deepseek-ai/dsh-base` + `@deepseek-ai/dsh-headless` + `taodb-dsh-mcp`）下启动真实会话，日志显示 `[taodb-hook] ready`、`[mcp] taodb v2 ready: ... memories=1`、`[taodb-hook] injected brief: source=snapshot, items=1, tokens=44/1200, truncated=false, agent=session-...`；模型输出正是快照中约束的原文行 `[<id>] (always) V21-WEB-BOOT-CONSTRAINT: 认证模块禁止使用互斥锁，token 轮换必须使用原子交换。`，证明注入进入了真实模型的下一步。运行所用的 `~/.dsh/.credentials.yaml` 仅临时复制到隔离 DSH_HOME 并在运行后删除（未提交凭证）。
- **live profile 未触碰**：`~/.dsh/profiles/desktop/package.json` 的 mtime 与 sha256 在验证前后一致（见 `summary.json`）。
- **清理**：插件安装期间在仓库根生成的 `.pnpm-store` 已删除；未留下 `.scratch`；证据只落在本地的 `deliverables/evidence/v2.1/dsh/`。

更早的 v2.0 MCP 协议/工具/Connectors 源码核对记录见本地工作文档（不随仓库发布）：`deliverables/08-v2-implementation.md`、`deliverables/evidence/v2/dsh/`。这些旧记录中“仅 MCP / 11 工具”的描述属于历史版本，以本 2.1.0 文档为准。

## 限制与未验证项

- **快照是派生缓存**：仅在本地 MCP server 启动与写工具（`taodb_remember`/`taodb_invalidate`/`taodb_forget`/`taodb_maintain`/`taodb_decay`/`taodb_reindex` 及旧别名）后被刷新；MCP 未运行时，已存在的快照可能落后于外部 CLI/import/HTTP 写入（此时不会回退 CLI）；快照不存在/无效时才回退 CLI。daemon-proxy（`taodb mcp --socket`）与 HTTP server 当前不写快照。
- **快照参数固定**为 MCP 默认 1200/400/64（`include_reference=false`、`scope_tags=[]`）；host 行的 `tokenBudget`/`alwaysBudget`/`includeReference` 只影响 CLI 回退。需要自定义预算/scope 的 brief，请让 agent 显式调用 `taodb_brief`，或使用 CLI 回退路径。
- **注入范围**：仅 DSH 的 `agent/created`（非 subagent）。subagent、其他宿主（Claude Code/Cursor 等）不在此插件范围内；Connectors-only 路径没有自动注入。
- **不阻塞但可能增加延迟**：CLI 回退在 `agent/created`（串行、被等待）中最多等待 `timeoutMs`（默认 2s）；快照路径是本地文件读取。失败只记日志，不让创建失败。
- **日志可见性**：DSH 0.4.0-rc.1 的 `ctx.logger` 无默认 console exporter；本插件除调用 `ctx.logger.info/warn` 外把同一行镜像到 stderr。若未来 DSH 挂载 console exporter，可能看到重复行（一行来自 logger、一行来自 stderr 镜像）。
- **未验证项**：live profile 实际安装（未调用 `plugin_manager`/`install_bundle`，未改 `~/.dsh/profiles/desktop`）；路径 A 公网直连 Git URL（已用同 commit 本地镜像走通 `dsh plugin add` → 依赖 `github:taodbhip/taodb` → 两行加载 → web 启动；发布机本机 github.com 不可达，纯公网传输未复现）；路径 B/C 的 UI 点击；Web UI 标题/图标/详情页渲染；DSH 0.4.0-rc.1 之外的版本与其他平台（Windows）；同名 `serverName` 双开冲突；daemon-proxy 模式下的快照/注入；长时间/大库快照读取性能。
- **旧版 taodb**：2.0.0 不写快照，且 MCP 持锁时 CLI 回退会失败；自动 brief 需要 taodb 2.1.0。仅 7 工具 MCP 在 2.0.0 仍可用（v2.0 记录）。
- 记忆召回质量属于 taodb 引擎本身，不在本 bundle 范围。

## 文件清单

```text
integrations/dsh/
├── cordis.patch.yml       # 两行：mcp-taodb（@deepseek-ai/dsh-mcp-client, stdio）+ taodb-brief-hook（taodb-dsh-mcp）
├── icon.svg               # 36x36，三层记忆 + 召回节点
├── host/
│   ├── index.js           # Host 插件：agent/created → 快照/CLI brief → agent.inject（不可信数据）
│   └── test.mjs           # 16 项真实二进制单测/集成测试（node integrations/dsh/host/test.mjs）
├── locale/
│   ├── en.json            # 源资产：meta.title/description/detail
│   └── zh.json
├── docs/
│   ├── DETAIL.md          # 插件详情页：单张预览图（英文）
│   ├── DETAIL.zh.md       # 插件详情页：单张预览图（中文）
│   ├── preview.svg        # 640x360，无文字自包含插画
│   ├── INSTALL.md         # 三条安装路径、根 manifest 契约、Host 配置、故障排查、2.1.0 验证记录
│   └── root-package.example.json  # 仓库根 package.json 的同步副本（内容一致）
└── README.md              # 本文件
```

注意：`locale/*.json` 的 `meta.detail` 是**包根相对路径** `integrations/dsh/docs/DETAIL*.md`。根包的规范布局是 `/package.json`、`/locale/{en,zh}.json`、`/integrations/dsh/{cordis.patch.yml,host/,icon.svg,docs,README.md,locale/}`；`integrations/dsh/locale/` 保留为源资产，整合时保持与仓库根 `locale/` 内容一致。若将 `integrations/dsh` 单独抽成 npm 包，需要独立 `package.json` 并把 `meta.detail` 改为 `docs/DETAIL*.md`；当前仓库只维护根包入口。
