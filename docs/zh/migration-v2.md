# 迁移到 v2.0 —— 备份、升级、恢复

> 适用于 **taodb 2.0.0** 及以后。v1.21 的库（bincode `memories` + `supersession`，数据格式 1）在首次打开时自动升级并保留文件备份。这些变化背后的 v2 概念见 [核心概念](concepts.md)；设计边界见 [B-lite 架构与边界](b-lite.md)。

## 磁盘上发生了什么变化

| | v1.21 | v2.0 |
|---|---|---|
| 记录表 | `memories`（bincode `Memory`，CRC32） | `records`（key = ULID，value = CRC32(JSON `RecordEnvelope`)） |
| 数据格式 | `format=1`，codec `bincode-1.3-fixint+crc32` | `format=2`，`schema=2`，codec `json-envelope-v2+crc32` |
| Envelope 轴 | 仅 `Memory` 字段 | `kind × scope × time × retention × provenance × version` + `links` + `status` + `extensions`；完整旧 `Memory` 嵌入 `content`（v1 字段不丢） |
| 时间 | 叙事 `time_ns` + `chapter_index` | 四元时间（`occurred` / `recorded` / `valid` / `presentation`）+ 具名 timeline |
| 失效 | `supersession` map | `links`（`supersedes` / `superseded_by`）+ `status=superseded`，同时保留旧 `supersession` map |
| 审计 | 无 | `audit` 表中只追加哈希链日志 + meta 头 `audit_head_seq` / `audit_head_hash` |

旧 `memories` 表在迁移后的库中**保留为只读备份**，不会删除。

## 自动升级（首次打开）

v2 二进制打开 v1 库（无 format meta，或 `format=1` 且存在 `memories` 行）时：

1. 整个数据库文件先复制为同目录的 **`taodb.redb.v1.bak`**（该备份已存在则不覆盖）。
2. 在同一库内，把每条可读的 v1 记录转换为 `records` 表中的 v2 envelope：
   - `Narrative` → `kind=event`，`Constraint` → `kind=constraint`（tier 默认 `scoped`），`Supersession` → `kind=supersession`；
   - `第N回` / `chapter_index` 解析为 `occurred.ordinal/label`，`timeline=chapter`；其他叙事时间 → `timeline=narrative`；墙上时钟 → `wallclock`；
   - supersession 边转为 `superseded_by` / `supersedes` links，目标 `status=superseded`；
   - `provenance.source=legacy`；`retention` 由 `energy_floor` 推导（constraint → `permanent`；floor ≥ 0.5 → `durable`；floor > 0 → `standard`；否则 `transient`）。
3. 写入 meta：`format=2`、`codec=json-envelope-v2+crc32`、`schema_version=2`、`migrated_from=v1`、`migrated_at`；并写一条 `migrate` 审计事件（记录条数与备份名）。
4. CRC32 校验失败或无法反序列化的记录会被**跳过并在 stderr 报告**（绝不静默丢弃）；其余记录正常迁移。

以下情况会拒绝升级并明确报错：

- 库的数据格式高于本二进制（`format > 2`），或 `format=0`（非法/过旧）；
- 记录的 codec 与该格式期望的不符；
- 记录的 `enum_layout` 与当前 `MemoryType` 布局不兼容。

## 升级前预览：`migrate --dry-run`

```bash
# 在临时副本上预览；原库不会被修改
taodb migrate --data ./taodb-data --user me --project myproj --dry-run

# 应用（或直接用任意 v2 命令打开库；打开即自动迁移）
taodb migrate --data ./taodb-data --user me --project myproj
```

`--dry-run` 会把库复制到临时目录并在副本上迁移，打印迁移信息 JSON：`schema_version`、`format`、`codec`、`origin`、`migrated_from`、`migrated_at`、`backup_path`、`backup_exists`、`memory_count`、`counts_by_kind`、`counts_by_status`、`timelines`、`audit_head_seq`、`audit_head_hash`、`written_by`。自定义 v1 库在预览副本上会生成 `taodb.redb.v1.bak`；真实目录保持不变。

不带 `--dry-run` 时，`migrate` 打开库（必要时执行自动升级）并打印同样的信息，然后提示是否存在 v1 备份。

## 备份与恢复

- **备份**：停止所有 taodb 进程后复制整个数据目录（或单个 `taodb.redb` 文件）；也可用 `taodb export` 得到可移植的 JSONL 快照。
- **升级前**：自行再复制一份 `taodb.redb` 最稳妥；自动的 `taodb.redb.v1.bak` 会在首次打开时创建。
- **回滚到 v1**：停止 taodb，用 `taodb.redb.v1.bak` 替换 `taodb.redb`，并使用 v1.21.x 二进制。已迁移（format 2）的库不能被 v1 二进制读取；库内保留的 `memories` 表用于数据溯源，不是给 v1 工具用的。
- **升级后**：`taodb.redb.v1.bak` **不会**再更新。确认 v2 稳定后再决定是否保留（它含旧的明文数据）。

### 导出 / 导入（v2）

`taodb export` 输出三种 JSONL 行：

```json
{"kind":"record","record":{ /* RecordEnvelope */ }}
{"kind":"supersession","target":"<id>","supersession":"<id>"}
{"kind":"audit","event":{ /* AuditEvent */ }}
```

`taodb import` 接受 `record`、`memory`（v1 兼容升级）与 `supersession` 行；写入前校验全部行，任意一行非法则整体不写。**导入时跳过 `audit` 行**——绝不从不可信导出恢复或伪造哈希链；导入本身会写一条 `import` 审计事件（含计数）。导入保留记录 id、revision 与 content_hash。

## 加密注意事项（experimental）

若迁移或写入时设置了 `TAODB_MASTER_KEY`，记录会静态密封。**没有**该 key 打开库时，加密记录不可读（会被跳过并计数，不会 panic）。请把 key 与数据库分开备份；丢失 key 即丢失这些记录。见 [SECURITY.md](../../SECURITY.md) 与 [B-lite 架构](b-lite.md#crypto-shreddingexperimental)。

## 审计链的备份注意事项

审计链能发现未重写整条链的编辑、删除、断档与头不一致，但**不能**抵御同时重写所有行与 meta 头的攻击者；如需更强保证，请在外部保存 `audit_head_seq`/`audit_head_hash` 锚点。备份（含 `.v1.bak`）可能保留 purge 前的正文与密文。

---

返回 [文档首页](index.md) · [HTTP API](http-api.md) · [B-lite 架构与边界](b-lite.md)
