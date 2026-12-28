#!/usr/bin/env bash
# taodb B-lite 可复现基线基准（L2 组件级）
#
# 用法：
#   scripts/bench_baseline.sh [--debug] [bench_baseline 参数...]
#
# 默认以 release 运行：
#   cargo run --release --example bench_baseline -- "$@"
# 传 --debug（或 TAODB_BENCH_DEBUG=1）可切换为 debug 构建（release 编译慢时使用）：
#   cargo run --example bench_baseline -- "$@"
#
# 产物默认写到 benchmarks/baseline-<date>.md/.json；透传 --date / --out-dir /
# --iterations / --stdout / --stdout-json / --help 给示例程序。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PROFILE="release"
if [[ "${TAODB_BENCH_DEBUG:-0}" == "1" ]]; then
  PROFILE="debug"
fi
if [[ "${1:-}" == "--debug" ]]; then
  PROFILE="debug"
  shift
fi

if [[ "$PROFILE" == "release" ]]; then
  exec cargo run --release --example bench_baseline -- "$@"
else
  echo "[bench_baseline] using debug profile (TAODB_BENCH_DEBUG/--debug)" >&2
  exec cargo run --example bench_baseline -- "$@"
fi
