# archive/ — 归档区

本目录存放**与项目对外发布无关**、但仍有保留价值的文件。

归档 = **移动，不删除**。所有文件都还在项目内，可随时取用。

---

## 归档结构

| 目录 | 内容 | git 跟踪 |
|---|---|---|
| `build/` | 构建产物（`target/`，Rust 编译输出，可随时重建） | **否**（见 `.gitignore` 的 `/archive/build/`） |
| `internal-reports/` | 开发期内部报告：自查审计、发布决策、根因分析、上线前检查、测试报告 | 是 |
| `notes/` | 论文研读与思考笔记 | 是 |
| `experiments/` | 个人实验工具（非引擎组成部分） | 是 |
| `local-misc/` | 本机杂物（macOS `.DS_Store` 等） | 否 |

## 逐项清单

### `build/`
- `target/` — Rust 构建产物（从项目根目录移入）。体积可达十余 GB，**可随时用 `cargo build` 重建**，
  因此不参与版本控制。移动它之后首次构建会全量重编。

### `internal-reports/`
| 文件 | 性质 |
|---|---|
| `SELF_AUDIT_v1.3.md` | v1.3 起的系统自查自纠报告（逐项缺陷判定与处置） |
| `NEXT_RELEASE_REPORT.md` | 下一版本发布决策报告 |
| `C2_ROOT_CAUSE_ANALYSIS.md` | C2 项「验证方法 vs 源码实现」的根因分析 |
| `PRE_LAUNCH_REPORT.md` | 上线前检查报告 |
| `TEST_REPORT.md` / `TEST_REPORT_V2.md` | 早期测试报告（V2 为 V1 的对比基准） |

### `notes/`
- `PAPER_REVIEW_GRAPH_MEMIX_RECURIS.md` — 两篇论文（GraphMemix / Recuris）的研读与借鉴评估

### `experiments/`
- `web-ide/ide.py` — 网文创作 IDE 实验（依赖 taodb 的 HTTP API，非引擎组成部分）

### `local-misc/`
- `.DS_Store` — macOS 目录元数据

---

## 引用已同步

归档会改变文件路径，因此**代码与测试里的引用已同步更新**为 `archive/...` 前缀：

- `src/store.rs` → `archive/internal-reports/SELF_AUDIT_v1.3.md`
- `tests/degraded_startup.rs` · `crc_visibility.rs` · `open_diagnostics.rs`
  → `archive/internal-reports/C2_ROOT_CAUSE_ANALYSIS.md`
- `tests/anchor_equivalence.rs` · `container_index.rs`
  → `archive/internal-reports/SELF_AUDIT_v1.3.md`
- `tests/supersede.rs` → `archive/internal-reports/NEXT_RELEASE_REPORT.md`
- `archive/internal-reports/PRE_LAUNCH_REPORT.md` → `archive/experiments/web-ide/ide.py`

`CHANGELOG.md` 中**历史条目里的路径保留原样** —— 那些条目记录的是当时的事实（文件当时在根目录），
改写历史条目会破坏变更记录的可信度。文件的新位置见本文件与 v1.20.0 条目。

---

## 恢复方式

```bash
# 单个文件
git mv archive/internal-reports/SELF_AUDIT_v1.3.md .

# 全部（按需逐条执行，避免误覆盖）
git mv archive/internal-reports/*.md .
git mv archive/notes/*.md .
git mv archive/experiments/web-ide web-ide
mv archive/build/target target
```

移动构建产物回原位后，`cargo build` 可复用已有缓存。
