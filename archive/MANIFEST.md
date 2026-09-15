# taodb 仓库清单（保留 / 归档）

> 由整理脚本生成。保留 = 需要上架到 GitHub 的源码与版本文档；归档 = 其余文件（在 `archive/`）。
>
> **体积口径**：下表为文件**逻辑大小**（`getsize` 累加）。macOS APFS 有透明压缩，
> 归档区实际**磁盘占用更小**（逻辑约 19.1 GB / 磁盘占用约 14 GB）。

## 一、保留（需要上架）

### 顶层文件

| 文件 | 体积 |
|---|---|
| `.gitignore` | 191 B |
| `.mcp.example.json` | 230 B |
| `AGENTS.md` | 3.2 KB |
| `CHANGELOG.md` | 42.1 KB |
| `CONTRIBUTING.md` | 997 B |
| `Cargo.lock` | 34.1 KB |
| `Cargo.toml` | 1.1 KB |
| `DESIGN.md` | 8.4 KB |
| `Dockerfile` | 744 B |
| `LICENSE` | 1.0 KB |
| `README.md` | 10.5 KB |
| `SECURITY.md` | 2.3 KB |
| `USAGE.md` | 6.2 KB |
| `docker-compose.yml` | 666 B |
| `install.sh` | 4.4 KB |
| `rustfmt.toml` | 33 B |

### `.github/` — 8 个文件，138.0 KB

| 文件 | 体积 |
|---|---|
| `.github/ISSUE_TEMPLATE/bug_report.yml` | 1.7 KB |
| `.github/ISSUE_TEMPLATE/feature_request.yml` | 1.0 KB |
| `.github/ISSUE_TEMPLATE/question.yml` | 600 B |
| `.github/PULL_REQUEST_TEMPLATE.md` | 708 B |
| `.github/social-preview.png` | 130.5 KB |
| `.github/workflows/ci.yml` | 407 B |
| `.github/workflows/docker.yml` | 1.0 KB |
| `.github/workflows/release.yml` | 2.0 KB |

### `docs/` — 20 个文件，3.0 MB

| 文件 | 体积 |
|---|---|
| `docs/en/api-reference.md` | 6.4 KB |
| `docs/en/concepts.md` | 5.8 KB |
| `docs/en/deploy.md` | 3.2 KB |
| `docs/en/faq.md` | 6.1 KB |
| `docs/en/getting-started.md` | 4.0 KB |
| `docs/en/http-api.md` | 2.4 KB |
| `docs/en/index.md` | 4.9 KB |
| `docs/en/usage.md` | 6.3 KB |
| `docs/index.html` | 9.9 KB |
| `docs/marketing/demo.gif` | 2.9 MB |
| `docs/marketing/side-by-side.png` | 54.8 KB |
| `docs/why-not-vector-db.md` | 11.8 KB |
| `docs/zh/api-reference.md` | 6.1 KB |
| `docs/zh/concepts.md` | 5.5 KB |
| `docs/zh/deploy.md` | 3.0 KB |
| `docs/zh/faq.md` | 5.5 KB |
| `docs/zh/getting-started.md` | 4.0 KB |
| `docs/zh/http-api.md` | 1.9 KB |
| `docs/zh/index.md` | 4.6 KB |
| `docs/zh/usage.md` | 5.8 KB |

### `examples/` — 11 个文件，61.9 KB

| 文件 | 体积 |
|---|---|
| `examples/bench_hot_paths.rs` | 4.7 KB |
| `examples/codec_probe.rs` | 8.2 KB |
| `examples/crc_probe.rs` | 2.8 KB |
| `examples/dump_memories.rs` | 2.3 KB |
| `examples/io_error_probe.rs` | 7.2 KB |
| `examples/make_corrupt_db.rs` | 4.1 KB |
| `examples/make_format_mismatch.rs` | 2.7 KB |
| `examples/panic_guard_probe.rs` | 4.0 KB |
| `examples/panic_recovery_probe.rs` | 5.6 KB |
| `examples/scale_probe.rs` | 9.0 KB |
| `examples/verify_corpus.rs` | 11.3 KB |

### `scripts/` — 2 个文件，5.8 KB

| 文件 | 体积 |
|---|---|
| `scripts/embed.py` | 2.1 KB |
| `scripts/gen-social-preview.py` | 3.8 KB |

### `src/` — 9 个文件，227.7 KB

| 文件 | 体积 |
|---|---|
| `src/api/mod.rs` | 22.7 KB |
| `src/crc.rs` | 5.3 KB |
| `src/lib.rs` | 732 B |
| `src/main.rs` | 10.6 KB |
| `src/mcp.rs` | 51.7 KB |
| `src/model.rs` | 29.4 KB |
| `src/recall.rs` | 32.8 KB |
| `src/store.rs` | 67.0 KB |
| `src/tenant/mod.rs` | 7.5 KB |

### `tests/` — 28 个文件，210.4 KB

| 文件 | 体积 |
|---|---|
| `tests/anchor_equivalence.rs` | 4.7 KB |
| `tests/anchor_provenance.rs` | 4.5 KB |
| `tests/backfill.rs` | 4.3 KB |
| `tests/constraints_boundary.rs` | 5.1 KB |
| `tests/container_index.rs` | 9.1 KB |
| `tests/container_resolve.rs` | 3.9 KB |
| `tests/container_write.rs` | 3.8 KB |
| `tests/corruption_policy.rs` | 6.9 KB |
| `tests/crc_visibility.rs` | 4.4 KB |
| `tests/decay_base.rs` | 4.6 KB |
| `tests/deep_edge_cases.rs` | 15.4 KB |
| `tests/degraded_startup.rs` | 5.0 KB |
| `tests/dimension_validation.rs` | 7.2 KB |
| `tests/e2e.rs` | 4.9 KB |
| `tests/emotion_projection.rs` | 5.1 KB |
| `tests/energy_semantics.rs` | 6.4 KB |
| `tests/error_visibility.rs` | 4.6 KB |
| `tests/explicit_fields.rs` | 2.2 KB |
| `tests/mcp_surface.rs` | 8.0 KB |
| `tests/memory_estimate.rs` | 5.7 KB |
| `tests/open_diagnostics.rs` | 3.5 KB |
| `tests/panic_isolation.rs` | 6.0 KB |
| `tests/prefix_projection.rs` | 4.5 KB |
| `tests/recall_order.rs` | 4.4 KB |
| `tests/schema_version.rs` | 11.4 KB |
| `tests/supersede.rs` | 10.9 KB |
| `tests/v2_three_layer.rs` | 44.2 KB |
| `tests/v5_four_layer.rs` | 9.7 KB |

**保留合计：94 个文件，3.7 MB**

---

## 二、归档（在 `archive/`）

| 归档路径 | 文件数 | 体积 | 内容 |
|---|---|---|---|
| `archive/build/` | 117,602 | 19.1 GB | 构建产物（`target/` ≈12 GB + `target-rebuild/` ≈1.5 GB），可随时 cargo build 重建 |
| `archive/internal-reports/` | 6 | 132.3 KB | 开发期内部报告 6 份 |
| `archive/notes/` | 1 | 17.5 KB | 论文研读笔记 |
| `archive/experiments/` | 1 | 20.9 KB | 个人实验工具（web-ide） |
| `archive/marketing-assets/` | 5 | 493.3 KB | 演示素材制作中间件与脚本 5 份（README 未引用） |
| `archive/local-misc/` | 1 | 6.0 KB | macOS .DS_Store |
| `archive/README.md` | 1 | 4.6 KB | 归档说明 |

### 归档区内的明细（不含 build/）

**`archive/internal-reports/`**

- `internal-reports/C2_ROOT_CAUSE_ANALYSIS.md` — 13.8 KB
- `internal-reports/NEXT_RELEASE_REPORT.md` — 28.4 KB
- `internal-reports/PRE_LAUNCH_REPORT.md` — 8.4 KB
- `internal-reports/SELF_AUDIT_v1.3.md` — 54.8 KB
- `internal-reports/TEST_REPORT.md` — 14.7 KB
- `internal-reports/TEST_REPORT_V2.md` — 12.2 KB

**`archive/notes/`**

- `notes/PAPER_REVIEW_GRAPH_MEMIX_RECURIS.md` — 17.5 KB

**`archive/experiments/`**

- `experiments/web-ide/ide.py` — 20.9 KB

**`archive/marketing-assets/`**

- `marketing-assets/demo-keyframe.png` — 174.2 KB
- `marketing-assets/demo.mp4` — 292.8 KB
- `marketing-assets/demo_agent.py` — 8.6 KB
- `marketing-assets/record-demo.sh` — 2.9 KB
- `marketing-assets/render-demo.py` — 14.8 KB

**`archive/local-misc/`**

- `local-misc/.DS_Store` — 6.0 KB

---

## 三、不动（既非上架内容，也不能归档）

| 路径 | 体积 | 原因 |
|---|---|---|
| `.git/` | 6.0 MB | git 仓库本体，移动即破坏版本库 |
| `.workbuddy/` | 104.0 KB | WorkBuddy 项目会话数据（已在 `.gitignore`），禁止移动 |
