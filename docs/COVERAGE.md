# 覆盖率基线（COVERAGE）

| 项 | 内容 |
|---|---|
| 文档版本 | v0.1 |
| 日期 | 2026-12-18 |
| 工具 | `cargo-llvm-cov`（nightly branch coverage：`cargo +nightly llvm-cov --branch`） |
| 命令 | `python3 scripts/coverage_gate.py` |
| 统计范围 | 核心 crate `src/`（`--lib --tests --features doc`，不含示例/模板/conformance/fuzz/bench-support） |
| 环境 | macOS darwin-arm64，Rust nightly（branch coverage）+ Rust 1.95.0 编译器 |

## 1. 当前基线

| 指标 | 实测 | 门禁（DEV_PLAN WP2-4 / DESIGN §13.2） |
|---|---|---|
| 行覆盖率（lines） | **93.36%** | ≥ 90% |
| 分支覆盖率（branches） | **88.80%** | ≥ 80% |
| 函数覆盖率（functions） | 88.28% | 参考 |
| 区域覆盖率（regions） | 92.11% | 参考 |

`scripts/coverage_gate.py` 在两项硬线以下时返回非零；输出摘要 JSON 并打印结果。

## 2. 覆盖重点

- 能力兼容矩阵（6 类内置类型 × 方向/范围/分辨率/采样率/帧长/时间戳/回环/硬件触发 × 通过/拒绝）。
- 错误模型（`ErrorKind`/`ErrorCode` 一一映射、访问器、`Display`、`capability/expected/actual`）。
- 配置解析（KV / `doc` 字段类型错误、缺失字段、上限边界、畸形文档）。
- Sim 后端：Loopback 初值/反相/批量/Bus；Virtual 值源/时间函数/脚本/故障注入/断线/安全态；Replay 编解码/ByTime/ByStep/脚本/畸形输入；Recorder 回填/Drop flush/IO 错误。
- 默认 `Channel` 方法（`read_batch`/`write_batch`/`write_bus`/`read_bus_into`/`safe_state`）。
- tracing 契约（Span/事件名、级别、`fh.*` 字段、`with_trace_context` 继承、错误事件 100% 字段、warning/error 分支、原始码）。
- 属性测试/fuzz 目标补充畸形输入路径（`tests/properties.rs`、`fuzz/`）。

## 3. 未覆盖项说明

- `src/bench_support.rs` 为 `bench-support` feature 下的基准参考通道，不在覆盖率统计内（`coverage_gate.py` 使用 `--features doc`）。
- `Recorder` 的内部不变量失败分支（`Internal`）与自定义 `Display` 中无法从公开构造器到达的组合路径保留为防御性代码；不影响正常输入与错误路径零 panic 要求。
- 外部驱动/示例/模板由各自 crate 的 conformance 测试覆盖（`cargo test --manifest-path ...`），不计入核心覆盖率基线。

## 4. 复现

```bash
# 需要 nightly 工具链与 llvm-tools-preview
python3 scripts/coverage_gate.py
# 或直接查看完整报告
cargo +nightly llvm-cov --branch --features doc --lib --tests --summary-only
```
