# 外部采用演练记录（EXTERNAL_ADOPTION）

| 项 | 内容 |
|---|---|
| 关联 WP | WP2-5（外部采用演练） |
| 日期 | 2026-12-18 |
| 产物 | `examples/external_adoption/`（crate `fh_io_external_echo`，驱动名 `external_echo`） |
| 模板 | `template/fh_io-driver-template/` |
| 结论 | 从模板复制后在无核心仓库上下文前提下完成驱动实现并通过 `fh_io-conformance` |

## 1. 演练过程

1. 复制 `template/fh_io-driver-template/` 为 `examples/external_adoption/`，修改包名/驱动名为 `external_echo`，依赖仅保留 `fh_io`（锁版本）与 `tracing = "0.1"`，dev-dependency 引入 `fh_io-conformance`。
2. 依据 `docs/DRIVER_GUIDE.md` 与模板骨架实现 `ExternalEchoDriver`：支持 `DigitalOut` 与 `AnalogOut` 回环，声明 `DriverCaps`（平台 `PlatformMask::ALL`、protocol 1、时间戳来源全支持、Loopback）。
3. 使用 `fh_io::tracing` 辅助函数实现驱动的 Span/事件（`driver_span`、`channel_lifecycle_span`、`channel_trace_span`、`emit_channel_open/close/error/capability_mismatch`），`Channel` 实现错误携带 `ChannelId` 与操作名。
4. 运行 `cargo test --manifest-path examples/external_adoption/Cargo.toml`：auto suite 覆盖 2 个支持类型通道，`run_driver_suite` 与显式 `Suite` 均通过（`channels_checked = 2, skipped = 0`）。

## 2. 发现的问题与回补

| 问题 | 影响 | 处理 |
|---|---|---|
| 参数校验错误直接 `return Err(err)` 未附通道标识与 `channel.error` 事件 | conformance 在 `write_invalid_sample` 检查中报错（缺 channel / 事件） | 在驱动 `write` 中将校验错误统一经 `fail()` 包装（附 `ChannelId` 并发射 `channel.error`）；模板 README/DRIVER_GUIDE 强调「所有错误路径必须经统一错误辅助函数」 |
| 关闭后错误检查顺序（先 `closed` 再 kind/bus 校验） | 部分关闭后操作返回 `UnsupportedCapability` 而非 `Closed` | 在模板与指南明确：`close` 后所有操作首先检查关闭状态并返回 `Closed` |
| `read_bus_into` 缓冲区过小在读取前预检 | 避免消费输入数据/脚本步骤并保持错误确定性 | 核心 Sim 后端与模板/示例同步实现预检；conformance 覆盖 `read_bus_into_small_buffer` |
| 模板未提示 `Driver` trait 需在测试中 `use fh_io::Driver` | 外部测试首次编译报方法未找到 | 在模板 `tests/conformance.rs` 注释与 README 说明 trait 导入；示例测试显式 `use fh_io::Driver` |

## 3. 模板修订

- 模板 README 增加规则清单（tracing / unsafe / 平台 / 错误 / SafeState）与统一错误路径提示。
- 模板源码所有错误路径均经 `fail()`（附通道、发 `channel.error`），并保持先检查 `closed` 的语义。
- 模板 `tests/conformance.rs` 同时调用 `run_driver_suite` 与显式 `Suite`，作为外部作者的最小自测样例。

## 4. 复现

```bash
cargo test --manifest-path template/fh_io-driver-template/Cargo.toml
cargo test --manifest-path examples/external_adoption/Cargo.toml
```
