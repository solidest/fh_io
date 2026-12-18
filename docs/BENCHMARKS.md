# 基准与性能门禁（BENCHMARKS）

| 项 | 内容 |
|---|---|
| 文档版本 | v0.1 |
| 日期 | 2026-12-18 |
| 基准环境 | macOS (darwin-arm64), Apple Silicon, Rust 1.95.0, release/bench profile（`lto = "thin"`, `codegen-units = 1`） |
| 复现命令 | `python3 scripts/bench_gate.py --update-baseline`（或 `python3 scripts/bench_gate.py`）；`python3 scripts/tracing_overhead.py --check` |
| 基线文件 | `benches/baselines/darwin-arm64.json` |

> 数字为参考机实测中位数（脚本 3 次运行取中位数，bench 内 7 次采样取中位数），仅用于本仓库基线回归与 PRD 硬线校验，不代表所有平台。CI 通过 `cargo bench --no-run` 与门禁脚本运行 PRD 硬线；新增平台用 `--update-baseline` 生成基线。

## 1. NFR-03 · Loopback 抽象层与批量摊薄

基准：`benches/loopback.rs`（`cargo bench --bench loopback -- --gate`）。
对比「经 `&mut dyn Channel` 的 Loopback 写+读（AnalogOut, range [-10,10]）」与「直接内存写入基线函数」。

| 指标 | 实测（darwin-arm64） | PRD / 门禁 |
|---|---|---|
| `single_ns`（Loopback write+read） | 10.97 ns | — |
| `reference_ns`（直接内存 write+read） | 0.24 ns | — |
| `overhead_ns`（抽象层额外开销） | 10.73 ns | **≤ 1000 ns**（≤1 µs/次） |
| `batch_64_per_frame_ns` | 5.41 ns/帧 | **≤ `single_ns`** |
| `batch_256_per_frame_ns` | 5.45 ns/帧 | **≤ `single_ns`** |

结论：回环抽象开销远低于 1 µs/次硬线；批量 64/256 帧单帧成本约为单帧路径的 50%，满足摊薄要求。

## 2. NFR-08 · tracing 无 subscriber 开销

基准：`benches/tracing_overhead.rs`（`cargo bench --features bench-support --bench tracing_overhead -- --gate`）。
同一 `LoopbackChannel` 实现配对对比：带 tracing 门控 vs `bench-support` 参考通道（关闭 tracing 门控，其余热路径代码完全相同）；无 subscriber 环境下运行。

| 指标 | 实测（3 次中位数） | PRD / 门禁 |
|---|---|---|
| `batch_per_frame_instrumented_ns` / `reference_ns` | ~5.46 / ~5.47 ns/帧（4096 帧 write_batch+read_batch 配对交替采样 7 次中位数） | — |
| `overhead_ratio`（batch 配对，门禁指标） | **~1.00**（实测 0.99–1.006，+≤0.6%） | **≤ 1.01**（≤1%） |
| `single_overhead_ratio`（scalar write+read 配对，观测项） | **~1.01**（+~1%） | 报告项 |
| 热路径零分配 | `tests/alloc_contract.rs` 通过（无 subscriber 下标量/批量写读 0 次分配） | 强制 |

说明：门禁 `overhead_ratio` 采用 4096 帧批量写+读路径（`read_batch`/`write_batch` 热路径每次调用只做一次 `span_enabled!(TRACE)` 门控），并对同一 `LoopbackChannel` 实现的 tracing 开/关两种状态做交替配对采样（IRIR/RIRI）取 7 次配对比值中位数，以消除共享 CI runner 的频率漂移与首次测量偏差。单帧标量路径的额外开销作为观测项记录。所有 tracing 宏调用均先经级别门控，无 subscriber 时不会构造字段缓冲或分配。

## 3. 运行方式

```bash
# 单次 gate 输出（BENCH_JSON）
cargo bench --bench loopback -- --gate
cargo bench --features bench-support --bench tracing_overhead -- --gate

# 3 次中位数 + PRD 硬线 + 基线回归（15% 容差）
python3 scripts/bench_gate.py
python3 scripts/bench_gate.py --update-baseline   # 更新当前平台基线

# 仅 tracing 无 subscriber 门禁
python3 scripts/tracing_overhead.py --check
```

## 4. 门禁规则

- **硬线（PRD）**：`loopback.overhead_ns ≤ 1000`；`loopback.batch_64/256_per_frame_ns ≤ single_ns`；`tracing_overhead.overhead_ratio ≤ 1.01`。超限必须定位并优化，不得放宽门禁；如需 waiver 须书面说明并评审。
- **回归基线**：`benches/baselines/<platform>.json`；相对当前基线超过 15% 报错（时间/比率类指标）。
- **环境记录**：结果记录平台、工具链与复现命令；`cargo bench --no-run` 纳入 CI 编译门禁。
