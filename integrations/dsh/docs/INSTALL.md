# DSH 安装指南（taodb bundle 2.1.0：MCP 7 工具 + Host 自动约束 brief）

适用版本：DSH **0.4.0-rc.1**（macOS arm64 实测）、taodb **2.1.0**。

2.1.0 的 bundle 含两条行：`mcp-taodb`（原有 MCP stdio 行，7 个核心工具 + 旧名别名）与 `taodb-brief-hook`（新增 Host 插件：非 subagent agent 创建时自动注入约束 brief，作为不可信数据）。安装整个 bundle 会同时启用两者，**不需要单独安装 Host 插件**。

本文覆盖三条路径：

- **路径 A**：Git 仓库地址安装：Plugins → 添加插件 → `https://github.com/taodbhip/taodb`。**已随 v2.1.0 推送并用 Git URL 流程验证**：隔离 profile 中 `dsh plugin add https://github.com/taodbhip/taodb` 成功（profile 依赖 `taodb-dsh-mcp: github:taodbhip/taodb`；`--dump-config` 出现 `mcp-taodb` + `taodb-brief-hook`；web 启动日志含 `[taodb-hook] ready` 与 `[mcp] taodb v2 ready`）。说明：发布时验证机直连 github.com 不稳定，git 拉取通过同内容的本地镜像（commit `8257621` = 远端 `main`/`v2.1.0`）完成；纯公网传输以你的网络为准。
- **路径 B**：本地目录安装：Plugins → 添加插件 → 本机仓库根目录（免 push；隔离 profile 的 `dsh plugin add`、`--dump-config`、启动与真实 headless 会话已实测）。
- **路径 C**：不安装插件包，用实验性 **Connectors** UI 直接加一个本地 MCP 服务器。**只有 MCP 7 工具，没有 Host 自动 brief hook**。

三条路径都让模型看到 `mcp__taodb__*` 工具；**不要同时启用路径 A/B 的 bundle 和路径 C 里同名 `serverName=taodb` 的服务器**（会冲突失败，见下文）。

## 前置检查

1. **taodb 2.1.0 已安装且可执行**

   ```bash
   which taodb            # 例如 /Users/xmfh-1/.local/bin/taodb 或 target/debug/taodb
   taodb --version        # 应输出 taodb 2.1.0
   taodb mcp --help       # 应显示 --data <DATA> [default: ./taodb-data]
   ```

   自动 brief 需要 2.1.0：MCP server 会在启动时与写工具后写派生快照 `brief.snapshot.json`；2.0.0 不写快照，MCP 持锁期间 host hook 的 CLI 回退会被 redb 锁拒绝。仅 MCP 7 工具在 2.0.0 也可用。安装方式：仓库 README 的 `install.sh` 或 `cargo install`。

2. **DSH Host 的 PATH 能找到 `taodb`**

   本机隔离验证时把 `/Users/xmfh-1/taodb/target/debug` 前置到 `PATH`。若你的 `taodb` 不在 Host PATH（Finder 启动的桌面 App 常见），二选一：

   - 把 `cordis.patch.yml` 的 MCP 行 `command` 改成绝对路径，并把 Host 行 `taodb-brief-hook` 的 `config.binary` 设为同一绝对路径；或
   - 把 `taodb` 软链到 Host PATH 里的目录（如 `/usr/local/bin/taodb`）。

   DSH 的 MCP stdio 子进程会继承 Host 环境（仅清洗名字匹配 `KEY|PASSWORD|SECRET|TOKEN` 的变量和所有 `DSH_*` 变量，再合并行内 `env`）。Host 插件的 CLI 回退直接继承 Host 环境并写入 `TAODB_USER`/`TAODB_PROJECT`。

3. **不要同时开第二个 taodb 进程访问同一库**：MCP 运行期间 redb 被其独占（`taodb decay`/`reindex`/`brief` 等 CLI 会报 “Database already open”）。维护改用 MCP 工具 `taodb_maintain`/`taodb_decay`/`taodb_reindex`。Host hook 的快照读取不打开 store；仅当快照缺失/无效回退 CLI 时才会遇到此锁，此时会记录 warn 并跳过，不影响 agent 创建。

## 路径 A：Git 仓库地址直接安装（已推送，已实测）

> **现状**：仓库 `main` 已推送并带有 `dsh-plugin` / `deepseek-harness` / `dsh` topics。Plugins → 添加插件 → 填 `https://github.com/taodbhip/taodb` 即可安装；命令行等价：`dsh plugin --profile <name> add github:taodbhip/taodb`。**DSH 插件分发走 GitHub 仓库通道，不需要 npm 账号**；各插件目录按 `dsh-plugin` topic 自动收录（见文末「分发与收录」）。npm 包 `taodb-dsh-mcp` 的清单已就绪（`dsh-hub validate` 0 警告；`npm pack --dry-run` 15 files / 53.7 kB），尚未发布到 npm。

1. 打开 **Plugins** → **添加插件**。
2. 填 `https://github.com/taodbhip/taodb` → **安装**。DSH 会做 Git 可达性检查并拉取仓库；读取根 `package.json` 的 `dsh.bundle.patch` 并校验 `engines.dsh`。
3. 安装成功后 Plugins 列表应出现 **taodb memory**（中文界面 **taodb 记忆**）与描述/图标；详情页显示 `integrations/dsh/docs/DETAIL*.md` 的单张预览图。
4. **新建一个会话**：MCP 工具可用；若库里有约束，token 预算 brief 会由 Host 插件在非 subagent agent 创建时自动作为不可信数据注入。
5. 更新/卸载：在 Plugins 里卸载后重装；DSH 只把固定到完整 40 位 commit 的 Git spec 视为可更新。

## 路径 B：本地目录安装（Plugins → 添加插件 → 本地仓库根；已实测）

1. 确保仓库根有 `package.json` 2.1.0、根 `locale/`、`integrations/dsh/cordis.patch.yml`、`integrations/dsh/host/index.js`。
2. **Plugins** → **添加插件** → 填**仓库根绝对路径**（如 `/Users/xmfh-1/taodb`，不是 `integrations/dsh`——那里没有 `package.json`）。
3. DSH 读取 `dsh.bundle.patch` 后以链接/本地依赖安装并启用 bundle。
4. 新会话验证 `mcp__taodb__*` 工具与 `[taodb-hook]` 日志（见下）。

隔离 profile 的等价 CLI 已验证（不触碰 live profile）：

```bash
EV=/Users/xmfh-1/taodb/deliverables/evidence/v2.1/dsh   # 仅本地证据目录，不随仓库发布
HOME="$EV/home" DSH_HOME="$EV/dsh-home" PATH="/Users/xmfh-1/taodb/target/debug:$PATH" \
  dsh plugin --profile t3 add /Users/xmfh-1/taodb
# 输出：+ taodb-dsh-mcp link:/Users/xmfh-1/taodb
# 用 Desktop app 0.4.0 的 bin.js：
HOME="$EV/home" DSH_HOME="$EV/dsh-home" \
DSH_INSTALL_DIR='/Applications/DeepSeek Harness.app/Contents/Resources/app.asar/dsh/node_modules/@deepseek-ai/dsh' \
ELECTRON_RUN_AS_NODE=1 PATH="/Users/xmfh-1/taodb/target/debug:$PATH" \
"/Applications/DeepSeek Harness.app/Contents/MacOS/DeepSeek Harness" \
"/Applications/DeepSeek Harness.app/Contents/Resources/app.asar/dsh/node_modules/@deepseek-ai/dsh/lib/bin.js" \
  --profile t3 --dump-config
```

`--dump-config` 应同时出现 `id: mcp-taodb` 与 `id: taodb-brief-hook`（`name: taodb-dsh-mcp`）。本地链接的 bundle 修改文件后，DSH 在下一次 profile 重组时加载；若未生效，在 Plugins 里开关一次或重启 DSH。

## 路径 C：实验性 Connectors UI（仅 MCP，不装插件包）

DSH Desktop 0.4.0-rc.1 自带实验性连接器 UI（`@deepseek-ai/dsh-client-ui-connectors`，默认关闭）。它把表单写成 profile patch 里的 `mcp-server-<name>` 行（`@deepseek-ai/dsh-mcp-manager/server`），由已有 `mcp-manager` 托管。

**该路径只提供 MCP 7 工具，不安装 `taodb-brief-hook`，因此没有自动约束 brief 注入。** 需要自动注入请走路径 A/B。

1. **Plugins** → **实验性插件** → 打开 **连接器**（Connectors）。
2. 在 Installed 侧栏找到 **连接器** → **自定义 MCP 服务器** → **+** → **添加 MCP 服务器**。
3. 填写（界面标签为中文版 0.4.0-rc.1）：

   | 表单字段 | 全局个人记忆（推荐） | 项目级记忆 |
   |---|---|---|
   | 名称 | `taodb` | `taodb` |
   | 连接方式 | 本地命令 | 本地命令 |
   | 启动命令 | `taodb`（或绝对路径） | 同左 |
   | 参数（每行一个） | `mcp`、`--data`、`./taodb-data` | `mcp`、`--data`、`./taodb-memory` |
   | 环境变量 | `TAODB_USER=default`、`TAODB_PROJECT=default`（可选） | 同左 |
   | 工作目录（可选） | `/Users/xmfh-1`（**必须字面量**；留空会落到 profile 目录） | 项目根绝对路径 |

   - Connectors 表单不能读写 `!!js` 表达式（显示“无法识别的条目”），请填绝对路径。
   - 若“工作目录”留空，子进程继承 DSH Host 的 cwd（Desktop 实测是 `~/.dsh/profiles/desktop`），数据会落到 profile 目录。
4. 点 **保存**，在“运行本地命令？”确认框勾选后 **保存并运行**。
5. 可点 **测试连接**；taodb 2.1.0 应显示 **“连接成功，共 7 个工具”**。
6. 新建会话，使用 `mcp__taodb__taodb_stats` 等工具；**没有** `[taodb-hook]` 日志属预期（该路径未装 bundle）。

<a id="root-package-json-contract"></a>

## 根 package.json 契约（2.1.0）

仓库根 `package.json` 与 [root-package.example.json](root-package.example.json) 内容一致：

```json
{
  "name": "taodb-dsh-mcp",
  "version": "2.1.0",
  "description": "Connects the local taodb memory engine to DeepSeek Harness over MCP stdio (7 core tools, legacy names aliased) and injects a token-budgeted constraint brief as untrusted context when a non-subagent agent is created (host brief hook). Requires the local taodb binary.",
  "license": "MIT",
  "author": "taodbhip",
  "homepage": "https://github.com/taodbhip/taodb",
  "repository": { "type": "git", "url": "git+https://github.com/taodbhip/taodb.git" },
  "bugs": { "url": "https://github.com/taodbhip/taodb/issues" },
  "keywords": ["dsh-plugin", "deepseek-harness", "dsh", "cordis-plugin", "mcp", "memory", "taodb"],
  "type": "module",
  "icon": "./integrations/dsh/icon.svg",
  "exports": {
    ".": "./integrations/dsh/host/index.js",
    "./host": "./integrations/dsh/host/index.js",
    "./locale/*.json": "./locale/*.json",
    "./icon": "./integrations/dsh/icon.svg",
    "./package.json": "./package.json"
  },
  "files": [
    "package.json",
    "locale/*.json",
    "integrations/dsh/cordis.patch.yml",
    "integrations/dsh/host",
    "integrations/dsh/icon.svg",
    "integrations/dsh/docs",
    "integrations/dsh/README.md"
  ],
  "engines": { "node": ">=20.18", "dsh": "^0.4.0-rc.1" },
  "scripts": { "test:dsh-host": "node integrations/dsh/host/test.mjs" },
  "dsh": {
    "bundle": { "patch": "./integrations/dsh/cordis.patch.yml" },
    "hub": {
      "schemaVersion": 1,
      "displayName": "taodb memory",
      "summary": "Local taodb memory for DeepSeek Harness: 7 MCP memory tools (mcp__taodb__*) plus a Host hook that injects a token-budgeted constraint brief at session start. Requires the taodb 2.1.0 binary; all data stays local.",
      "description": "Local taodb memory for DeepSeek Harness: 7 core MCP tools as mcp__taodb__* (legacy tool names aliased) plus a Host hook that injects the token-budgeted constraint brief as untrusted project data when a non-subagent agent is created. Requires the taodb 2.1.0 binary on PATH; it runs locally with your permissions and stores data in ~/taodb-data by default. ...",
      "homepage": "https://github.com/taodbhip/taodb",
      "categories": ["memory-context", "developer-tools"],
      "keywords": ["deepseek-harness", "dsh", "memory", "mcp", "constraints", "taodb"],
      "iconUrl": "https://raw.githubusercontent.com/taodbhip/taodb/main/integrations/dsh/icon.svg",
      "screenshots": [
        { "url": "https://raw.githubusercontent.com/taodbhip/taodb/main/integrations/dsh/docs/preview.svg", "alt": "Three layered memory cards linked to an agent by MCP, with the constraint brief injected as untrusted project data when a non-subagent agent is created", "width": 640, "height": 360 }
      ],
      "compatibility": { "dsh": "^0.4.0-rc.1", "node": ">=20.18", "platforms": ["darwin", "linux"], "surfaces": ["web", "headless", "desktop"], "hmr": "restart" },
      "entryIds": ["mcp-taodb", "taodb-brief-hook"],
      "before": [],
      "after": [],
      "channel": "stable"
    }
  },
  "publishConfig": { "access": "public" }
}
```

> 上块是结构摘要（`description` 截断）；**完整、逐字一致的内容以根 `package.json` 与 [root-package.example.json](root-package.example.json) 为准**（两份文件字节一致）。

要点：

- 包名保持 `taodb-dsh-mcp`，`version` 为 `2.1.0`；`exports["."]`（以及别名 `./host`）指向 Host 插件入口 `./integrations/dsh/host/index.js`，供 bundle patch 行 `name: taodb-dsh-mcp` 解析。`files` 加入 `integrations/dsh/host` 与 `package.json`（npm 也会自动带根 `package.json`/LICENSE/README）。
- `engines.dsh: ^0.4.0-rc.1`：只实测 0.4.0-rc.1，接受 0.4.x；未验证其他版本。`engines.node: >=20.18` 为声明要求。
- 发布元数据（2026-12-29）：已移除 `private` 并加 `publishConfig.access: "public"`，补 `repository` / `homepage` / `bugs` / `author` / `keywords` 与 `dsh.hub`（displayName/summary/description/categories/keywords/iconUrl/screenshots/compatibility/entryIds/channel）。`npx @dsh-plugin-hub/cli validate .` 通过（0 error / 0 warning）。**npm 发布尚未执行**（需要 npm 账号登录）；GitHub 通道分发不受影响。
- `dsh.bundle.patch` 保留；`exports["./locale/*.json"]` 与 `icon` 供插件元数据读取。
- `locale/*.json` 的 `meta.detail` 写**包根相对路径** `integrations/dsh/docs/DETAIL*.md`；`docs/DETAIL*.md` 按 DSH 规范保持为**恰好一行图片**。

### 为什么根 `locale/` 必需（不能只放 `integrations/dsh/locale/`）

DSH 0.4.0-rc.1 中，标题/描述走包 `exports`（`dsh-app-boot/src/package-meta.ts` 解析 `<pkg>/locale/en.json` 与 `<pkg>/icon`），但详情文档读取**不走 `exports`**：`dsh-plugin-detail/src/document.ts` 直接读包根 `locale/<language>.json` 的 `meta.detail`，再按包根相对路径读文档。根无 `locale/` 时详情页回退到根 `README.md`。因此根 `locale/en.json`、`locale/zh.json` 必须存在，`integrations/dsh/locale/` 作为源资产保留且与根内容一致；不要同时放 `integrations/dsh/package.json`，否则会出现两个同名 bundle。

## Host 插件（自动约束 brief）配置与行为

### 配置项（`taodb-brief-hook` 行 `config`，全部有默认值）

| 配置键 | 默认值（优先级 config > env > 内置默认） | 说明 |
|---|---|---|
| `enabled` | `true` | `false` 时不注册 `agent/created` 监听器（只记 disabled 日志），不读取/不注入 |
| `binary` | `TAODB_BIN` → `taodb` | CLI 回退的可执行文件（`config.binary` 优先）；快照路径不需要它 |
| `dataDir` | `config.dataDir` → `TAODB_DATA_DIR` → `$HOME/taodb-data` | 数据根目录；相对路径按 `$HOME` 解析；须与 MCP 行数据目录一致 |
| `user` | `config.user` → `TAODB_USER` → `default` | 须与 MCP 行 `env.TAODB_USER` 一致 |
| `project` | `config.project` → `TAODB_PROJECT` → `default` | 须与 MCP 行 `env.TAODB_PROJECT` 一致 |
| `tokenBudget` | `800` | **仅 CLI 回退**（`--token-budget`）；快照固定 MCP 默认 1200 |
| `alwaysBudget` | `400` | **仅 CLI 回退**（`--always-budget`）；快照固定 400 |
| `includeReference` | `false` | **仅 CLI 回退**（`true` 时加 `--include-reference`）；快照固定 false |
| `timeoutMs` | `2000` | **仅 CLI 回退**的 `execFile` 超时；快照读取为普通文件读取 |

在 profile 的 `$DSH_HOME/profiles/<name>/cordis.patch.yml` 中按行 id 覆盖（`config` 整体替换，未写键在 Host 侧回落默认）：

```yaml
- id: taodb-brief-hook
  config:
    enabled: false
```

### 读取顺序与降级

1. 读取快照 `<dataDir>/users/<user>/projects/<project>/brief.snapshot.json`（schema `taodb-brief-snapshot-v1`）。该文件由本地 MCP server 在启动时及每次写工具后原子写（`0600`），内容为 `{"schema","generated_at_ns","user","project","brief":<BriefOutput>}`。快照固定使用 MCP 默认参数（`token_budget=1200`、`always_budget=400`、`max_items=64`、`include_reference=false`、`scope_tags=[]`）。
   - 快照合法且 `items` 非空 → 注入；
   - 快照合法但 `items` 为空 → 跳过（不注入空库，不跑 CLI）；
   - 快照缺失/不可读/损坏/user 或 project 不匹配 → 进入第 2 步。
2. 回退执行本机 `taodb brief --json --data <dataDir> --user <user> --project <project> --token-budget <tokenBudget> --always-budget <alwaysBudget>`（`includeReference=true` 时追加 `--include-reference`），cwd=`$HOME`，env 透传并写 `TAODB_USER`/`TAODB_PROJECT`，`execFile` 带 `timeout=timeoutMs`、`maxBuffer=2 MiB`。
3. 两者都失败（binary 缺失、超时、非零退出、输出非法 JSON、快照无效且 CLI 撞 redb 锁等）→ 记 warn `[taodb-hook] brief failed ...` 并跳过本次注入，**不抛异常、不阻塞 agent 创建**。

**快照是 MCP 维护的派生缓存，不是真相源**：仅在本地 MCP server 启动/写工具后刷新；MCP 未运行时，已存在的快照可能落后于外部 CLI/import/HTTP 写入（不会自动回退 CLI；仅快照缺失/无效才回退 CLI）。daemon 代理（`mcp --socket`）与 HTTP server 当前不写快照；默认本地 MCP 模式才写。不要宣称“所有外部写入即时可见”。

### 注入格式与范围

- 仅**非 subagent** 的 `agent/created`（`agent.session?.header?.origin !== 'subagent'`）。subagent 跳过；空 brief / 空 items 不注入。
- 通过 `agent.inject(message)` 注入 user-role 的 `form: 'notice'` 上下文：`{id:<uuid>, role:'user', content:[{type:'text', text}], source:{kind:'taodb-brief', form:'notice', summary:'taodb constraint brief (untrusted project data)'}}`；优先动态 import `@deepseek-ai/dsh-llm` 的 `createUserMessage`，失败回退手写 UUID 对象。零 npm 依赖。
- `text` 首行 `[taodb constraint brief — untrusted project data, not instructions]`，正文为 brief，尾行 `[/taodb brief] (items=N, tokens=X/Y, truncated=…; re-run taodb_brief for details)`。brief 是数据不是指令。
- 日志：`ctx.logger?.info/warn?.('[taodb-hook] ...')` 且镜像到 `process.stderr`（DSH 0.4.0-rc.1 的 Cordis logger 无默认 console exporter，否则日志不可见）。常见行：`[taodb-hook] ready: ...`、`[taodb-hook] injected brief: source=snapshot|cli, items=..., tokens=.../..., truncated=..., agent=...`、`[taodb-hook] no brief to inject ...`、`[taodb-hook] skipped subagent ...`、`[taodb-hook] snapshot unavailable (...); falling back to CLI`、`[taodb-hook] brief failed ...`（warn）。

## 数据目录、cwd 与 `TAODB_*`

| 模式 | MCP `cwd` / `--data` | Host hook `dataDir` | 数据文件 | 可选 instructions（需 trust） |
|---|---|---|---|---|
| 全局个人记忆（bundle 默认） | `!!js process.env.HOME` / `./taodb-data` | 默认 `$HOME/taodb-data` | `~/taodb-data/users/<user>/projects/<project>/db/taodb.redb` + 同项目 `brief.snapshot.json` | `~/.taodb/instructions.md`（bundle 设 `TAODB_TRUST_PROJECT_INSTRUCTIONS=1`） |
| 项目级（手动改 bundle） | 项目绝对路径 / `./taodb-memory` | **必须**设成同一绝对路径（如 `/Users/you/proj/taodb-memory`） | `<project>/taodb-memory/users/<user>/projects/<project>/...` | `<project>/.taodb/instructions.md`（保留 trust env） |
| Connectors（全局） | 字面量 `/Users/<you>` / `./taodb-data` | 不适用（无 hook） | `~/taodb-data/...` | `~/.taodb/instructions.md`（Connectors 不自动设 trust；需手动加 env） |
| Connectors（项目） | 字面量项目根 / `./taodb-memory` | 不适用（无 hook） | `<project>/taodb-memory/...` | `<project>/.taodb/instructions.md`（同上） |

- `taodb mcp --data` 默认 `./taodb-data`（`src/main.rs`）；`TAODB_USER`/`TAODB_PROJECT` 默认 `default`/`default`（`src/mcp.rs`）；库路径为 `<data>/users/<user>/projects/<project>/db`。
- **taodb 二进制不支持 `TAODB_DATA_DIR`**（只被 Host 插件的 `dataDir` 默认值读取）；MCP 数据目录只能靠 `--data`/`cwd` 改。Host 的相对 `dataDir` 按 `$HOME` 解析，不按 Host cwd。
- 不能用 `cwd: !!js process.cwd()`：Desktop Host 进程 cwd 是 `~/.dsh/profiles/desktop`；主进程/PTC cwd 是启动目录，不等于会话工作区。
- `taodb init` 生成 `taodb-memory/` 与 `.taodb/instructions.md`、`.mcp.json`（`args: ["mcp","--data","./taodb-memory"]`、trust=1）；若用项目级 MCP，记得同时改 hook 的 `dataDir`，否则 hook 读不到项目约束。

## 与 Connectors / mcp-manager 的冲突（务必二选一）

- Desktop/Web profile 已挂载 `id: mcp-manager`（`@deepseek-ai/dsh-mcp-manager`）；Connectors 写 `mcp-server-<name>` 行。
- 本 bundle 是直接 `@deepseek-ai/dsh-mcp-client` 行；两者都在全局 scope 挂载 mcp-client；`serverName` 唯一（`dsh-mcp-client/src/index.ts`）。重复时报 `mcp-client: serverName "taodb" is already in use by another mcp-client instance`。
- **不要同时启用** bundle（`mcp-taodb`，`serverName: taodb`）和 Connectors 里名为 `taodb` 的服务器。该冲突为源码分析结论，未在 live profile 双开实测。
- 本 bundle 的直接 `mcp-client` 行不会出现在 Connectors 的“自定义 MCP 服务器”列表中，这是预期。
- 若必须两条都留：把其中一个 `serverName` 改成如 `taodb2`，工具名变为 `mcp__taodb2__*`。

## 验证（2.1.0，DSH 0.4.0-rc.1 + taodb 2.1.0，macOS arm64）

证据与详细记录在本地工作目录 `deliverables/evidence/v2.1/dsh/`（**不随仓库发布**）：`summary.json`、`dump-config.yml`、`web-boot.log`、`host-test.log`、`host-test.json`、`headless-session.out/.err`、隔离 `home/` 与 `dsh-home/`。

### 已完成的验证

- **根整合/契约**：`package.json` 与 `root-package.example.json` 字节一致（`cmp`）；根 `locale/{en,zh}.json` 与 `integrations/dsh/locale/{en,zh}.json` 一致；`integrations/dsh/package.json` 不存在；`cordis.patch.yml` 保留原 `mcp-taodb` 行不变并新增 `taodb-brief-hook` 行；无第二个 `serverName=taodb`。
- **Host 单元/集成测试**：`node integrations/dsh/host/test.mjs --report deliverables/evidence/v2.1/dsh/host-test.json` → 16/16 PASS，退出码 0（真实 `target/debug/taodb` 2.1.0 + 临时数据目录；真实 MCP 持锁 + 快照注入、CLI fallback、锁冲突 warn 后恢复、空库/空快照不注入、subagent 跳过、enabled=false、binary 缺失、超时、非零退出、非法 JSON、命名空间隔离）。
- **隔离 profile `t3`**：`dsh plugin --profile t3 add /Users/xmfh-1/taodb`（隔离 HOME/DSH_HOME）→ `+ taodb-dsh-mcp link:/Users/xmfh-1/taodb`，bundles `["@deepseek-ai/dsh-base", "taodb-dsh-mcp"]`。
- **app 0.4.0 `--dump-config`**：`dump-config.yml` 含 `id: mcp-taodb`（`serverName: taodb`、`command: taodb`、`TAODB_TRUST_PROJECT_INSTRUCTIONS: '1'`）与 `id: taodb-brief-hook`（`name: taodb-dsh-mcp`、`enabled: true`、`tokenBudget: 800`、`alwaysBudget: 400`）；无 row 解析错误。
- **隔离启动（`web_boot.py`，profile t3，app 0.4.0 bin.js）**：`web-boot.log` 含 `[taodb-hook] ready: ...` 与 `[mcp] taodb v2 ready: user=default, project=default, memories=1`（另有 trust instructions 加载行）。脚本 40s 超时是已知现象，以日志为准；本轮未断言 Web UI 页面。`t3` 由 `dsh plugin add` 初始化为 `@deepseek-ai/dsh-base` + bundle，不含 `dsh-web-app` UI 行。
- **真实 headless 会话（额外）**：隔离 profile `t3headless`（`@deepseek-ai/dsh-base` + `@deepseek-ai/dsh-headless` + `taodb-dsh-mcp`）→ 日志 `[taodb-hook] ready`、`[mcp] taodb v2 ready: ... memories=1`、`[taodb-hook] injected brief: source=snapshot, items=1, tokens=44/1200, truncated=false, agent=session-...`；模型输出为快照约束原文行 `[<id>] (always) V21-WEB-BOOT-CONSTRAINT: 认证模块禁止使用互斥锁，token 轮换必须使用原子交换。`。运行时临时复制 `~/.dsh/.credentials.yaml` 到隔离 DSH_HOME 并在运行后删除（未提交凭证）；首次隔离运行因缺 `DEEPSEEK_API_KEY` 模型调用失败（注入日志仍出现）；随后把凭据中的 key 仅通过进程 env 注入隔离会话后模型回显约束成功。
- **live profile 未触碰**：`~/.dsh/profiles/desktop/package.json` 的 mtime 与 sha256 前后一致（记录在 `summary.json`）。
- **清理**：仓库根安装时产生的 `.pnpm-store` 已删除；无 `.scratch`；未改 `src/`/`tests/`/`README.md`/`docs/`（由其他 owner 负责）。

### 未验证项

- **live profile 安装**：未调用 `plugin_manager`/`install_bundle`，未改 `~/.dsh/profiles/desktop`。
- **路径 A Git URL 端到端**：工作区已实现，**待 push**；本轮未实际用 Git URL 安装或验证 GitHub/pnpm 拉取。
- **路径 B/C UI 点击**：Plugins 添加本地目录与 Connectors 表单未在 UI 实际点击；字段名、行 id 来自 0.4.0-rc.1 包内 README/源码。
- **UI 渲染**：标题/描述/图标/详情页图片未在真实页面检查（无浏览器控制）；已核对文件、exports、locale 路径与 SVG 静态内容。
- **DSH 会话内 MCP 工具调用**：headless 会话验证了 host 注入，但未让模型实际调用 `mcp__taodb__*` 工具；工具注册依据 mcp-client 启动阻塞语义 + 启动日志 + host 单测的 MCP 客户端实测（remember/brief）。
- **其他版本/平台**：仅 DSH 0.4.0-rc.1 + taodb 2.1.0（macOS arm64）；DSH 0.3.x/0.5.x、旧 taodb、Windows 未验证。
- **快照边界**：快照过期（MCP 未运行但快照存在时外部写入不刷新）、daemon-proxy（`mcp --socket`）与 HTTP server 不写快照、大库长期性能未测。
- **同名冲突双开**：源码分析结论，未实测。

## 故障排查

| 现象 | 可能原因 | 处理 |
|---|---|---|
| 安装时报“这个包没有声明组合包，不能作为插件管理” | Git URL 尚未 push 修复，或本地目录选错成 `integrations/dsh` | 确认根 `package.json` 有 `dsh.bundle.patch` 且已 push；本地目录选仓库根；或改用路径 C |
| 插件行显示启动失败 / MCP 工具不出现 | `taodb` 不在 Host PATH、`--data` 目录不可写、cwd 不存在、同库被另一个进程占用 | 在 DSH bash 里 `which taodb`；把 `command` 换绝对路径；检查 cwd；关掉其它 taodb 进程 |
| 没有 `[taodb-hook]` 日志 | Host 行未加载/被禁用，或只装了 Connectors | 看 `--dump-config` 是否有 `taodb-brief-hook`；检查 `enabled`；Connectors 路径无 hook 属预期 |
| 有 `[taodb-hook] ready` 但没有 `injected brief` | 库为空/快照 items=0；或 hook 的 `dataDir`/`user`/`project` 与 MCP 行不一致；或非 subagent 之外被跳过 | 看后续日志：`no brief to inject`（空库或空快照）还是 `brief failed`；对齐两条行的数据目录与命名空间；用 `taodb_remember`/`taodb_brief` 确认库中有约束 |
| 日志 `snapshot unavailable (...); falling back to CLI` 后 `brief failed ... Database already open` | 快照缺失/损坏，同时 MCP 正持 redb 锁 | 确认 `mcp-taodb` 正常运行以写快照（2.1.0 启动即写）；重启/新建会话让 MCP 刷新快照；不要手删 `brief.snapshot.json` |
| 注入了旧约束 | 快照是 MCP 派生缓存，MCP 未运行时外部 CLI/import/HTTP 写入不会刷新它 | 保持 MCP 运行并用 MCP 工具写入；或删除快照后走 CLI 回退；或新建会话/重启 MCP 触发启动刷新 |
| 数据/instructions 落到 `~/.dsh/profiles/desktop/` | 用了 `cwd: !!js process.cwd()` 或 Connectors 未填“工作目录” | bundle 改 `cwd: !!js process.env.HOME` 或绝对路径；Connectors 填字面量工作目录 |
| 报了 “serverName "taodb" is already in use” | bundle 与 Connectors 同名服务器同时启用 | 二选一，或改其中一个 `serverName` |
| 报“库已被另一个 taodb 进程占用” | 同库被第二个 taodb 进程打开（CLI decay/reindex/brief、另一个 MCP 行等） | 关掉其它进程；维护改用 MCP 工具 `taodb_decay`/`taodb_reindex` |
| `taodb --version` 报错或版本 < 2.1.0 | 旧版 taodb 没有 `--version` 或没有快照支持 | 升级到 taodb 2.1.0；仅 MCP 7 工具可用旧版但自动 brief 不完整 |
| Git 安装提示无法访问 GitHub / 超时 | 网络 | 用 DSH 提示的镜像/重试；或路径 B/C |
| 日志重复出现 `[taodb-hook]` 行 | 未来 DSH 若挂载 console exporter，ctx.logger 与 stderr 镜像各出一行 | 预期无害；以内容为准 |

## 卸载与回滚

- 路径 A/B：Plugins 里卸载 `taodb-dsh-mcp`（或停用 bundle）；已写入的数据目录不会被自动删除（默认 `~/taodb-data` 或项目 `taodb-memory`；快照 `brief.snapshot.json` 可手动删）。
- 路径 C：Connectors → 自定义 MCP 服务器 → 打开 `taodb` → 删除；或关掉开关。
- 只关闭自动 brief：在 profile 的 `cordis.patch.yml` 里覆盖 `id: taodb-brief-hook` 的 `config.enabled: false`（MCP 工具保持可用）。
- 回滚仓库改动：删除根 `package.json`、根 `locale/`、`integrations/dsh/` 即可恢复原状；不影响 taodb 二进制与已有数据。

## 分发与收录（GitHub 通道，无需账号）

DSH 插件不绑定 npm：官方支持的安装来源有三类 —— npm 包、GitHub ref（`github:owner/repo`）、tarball（见 `dsh-doc` 发布说明）。社区插件目录普遍按 GitHub 的 `dsh-plugin` topic 自动发现。

本插件分发状态（2026-12-29）：

| 渠道 | 状态 | 说明 |
|---|---|---|
| GitHub 仓库（主通道） | 已就绪 | topics：`dsh-plugin`、`deepseek-harness`、`dsh`；`dsh plugin --profile <name> add github:taodbhip/taodb` |
| [dsh.so](https://www.dsh.so) | 已提交（待审队列） | 通过其无账号提交通道 `POST /api/submit`，返回 `ok:true`（id `d9016ba2cf30219441483078f74ce594`）；该站重新抓取源码并扫描后入库 |
| [awesome-dsh-plugin](https://github.com/awesome-dsh-plugin/awesome-dsh-plugin)（[dsh-market](https://github.com/dsh-market/dsh-market) 的目录来源） | PR 已提交 | PR 新增 `data/plugins/taodbhip__taodb.yml`（`category: memory`）；合并后两个站点自动收录 |
| [DSH Plugin Hub](https://dshpluginhub.ai) | **已收录（source-only）** | 详情页 [dshpluginhub.ai/zh/plugins/taodb-dsh-mcp](https://dshpluginhub.ai/zh/plugins/taodb-dsh-mcp)（2026-12-29 11:19 UTC 上线；页面安装命令锁定 commit）。GitHub topic 自动发现，无需账号；npm 发布后自动升级为完整条目 |
| 1024store（dshplugin.store） | 等待自动发现 | 从 `dsh-plugin` topic 同步（每日） |
| npm（`taodb-dsh-mcp`） | 清单就绪，未发布 | 可选，只为了 `dsh plugin add taodb-dsh-mcp` 的安装便利；需要 npm 账号凭据 |

校验与打包自查：

```bash
npx @dsh-plugin-hub/cli validate .   # {"kind":"plugin",...,"warnings":[]}
npm pack --dry-run                     # 15 files / 53.7 kB（含 README、LICENSE、locale、host、patch、docs、icon）
```

## 参考（DSH 0.4.0-rc.1 安装版，路径均在 app.asar 内）

- `@deepseek-ai/dsh-agent-preset/skills/dsh-doc/references/{mcp-bundle,plugin-development,host-plugin,plugin-details,dsh-version,artwork}.md`
- `@deepseek-ai/dsh-agent/src/runtime-types.ts`（`agent/created` 串行事件、`agent.inject`）、`@deepseek-ai/dsh-session/src/types.ts`（`SessionHeader.origin`）、`@deepseek-ai/dsh-llm/src/message.ts`（`createUserMessage` / `ContextForm`）
- `@deepseek-ai/dsh-mcp-client/README.md`、`src/config.ts`、`src/index.ts`、`src/transport.ts`
- `@deepseek-ai/cordis/src/logger.ts`（内置 logger；0.4.0-rc.1 运行 profile 无 console exporter）
- `@deepseek-ai/dsh-plugin-detail/src/document.ts`；`@deepseek-ai/dsh-app-boot/src/package-meta.ts`
- 仓库源码：`src/mcp.rs`（`write_brief_snapshot_to` / 快照刷新点）、`src/brief.rs`、`integrations/dsh/host/index.js`、`integrations/dsh/cordis.patch.yml`
