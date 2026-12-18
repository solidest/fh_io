# 驱动编写指南（DRIVER_GUIDE）

本指南面向以外部 crate 形式实现 `fh_io::Driver` / `fh_io::Channel` 的视频/设备驱动作者。

## 1. 从模板开始

复制 `template/fh_io-driver-template/`，或参考 `examples/example_driver/`（`vendor_can` 风格）。
模板默认通过最小回环驱动与 `fh_io-conformance` 套件，作为起点修改即可。

```toml
[dependencies]
fh_io = { version = "=0.1.0" }
tracing = "0.1"

[dev-dependencies]
fh_io-conformance = "0.1"
```

## 2. 实现要点

1. **名称一致**：`driver_name()`、`DriverCaps.driver_name` 与 `DriverRegistry::register` 的名称必须一致。
2. **能力声明**：在 `DriverCaps` 中声明 `supported_kinds`、`timestamp`、`platform`、`max_channels`、`supports_*`；`open` 中先用 `fh_io::config::validate_config` 与 `fh_io::caps::validate_compat` 校验，失败返回带 `capability`/`expected`/`actual` 的 `UnsupportedCapability`。
3. **错误模型**：所有错误返回 `IoError`，携带 `ChannelId`（driver+channel）与操作名；不要在库路径 `unwrap()/expect()/panic!/todo!()`。
4. **关闭与 Drop**：`close` 幂等（首次释放、重复返回 `Ok(())`）；关闭后所有读写返回 `Closed`；`Drop` 释放资源、不 panic、不调用用户回调、不自动触发安全态。
5. **SafeState**：只提供接口与显式 `enter_safe_state`；不得在错误、关闭、Drop 中自动进入安全态；输入通道 `safe_output()` 返回 `None`。
6. **批次与零拷贝**：可覆盖 `read_batch`/`write_batch`/`write_bus`/`read_bus_into`；默认实现会逐帧调用 `read`/`write`。Bus 帧长度必须等于 `frame_len`。

## 3. tracing 基线（强制）

- 使用 `fh_io::tracing` 提供的辅助函数，保持字段契约一致：
  - `driver_span(name, "open")`（`fh_io.driver`，info）
  - `channel_lifecycle_span(name, channel, kind, "open"|"close"|"safe_state")`（`fh_io.channel`，info）
  - `channel_trace_span(name, channel, kind, operation)`（`fh_io.channel`，trace 级热路径）
  - `emit_channel_open` / `emit_channel_close` / `emit_channel_error` / `emit_capability_mismatch` / `emit_safe_state_applied`
- 不得初始化全局 subscriber、不得写 stdout/stderr（禁止 `println!/eprintln!/dbg!`）、不得引入日志框架。
- 错误事件必须 100% 携带 `fh.trace_id`/`fh.span_id`/`fh.parent_span_id`/`fh.trace_flags`、`error.code`、`error.kind`、`operation`、`driver.name`、`channel.id`，有原始码时带 `raw_code`。
- 热路径仅 `trace` 级、字段为静态字面量或借用 `&str`，不分配堆内存；无 subscriber 时为 no-op。

## 4. unsafe 规则

- 模板默认 `#![forbid(unsafe_code)]`。只有 FFI/MMIO 确需时才能引入 `unsafe`，且必须：
  - 最小化到最小代码块；
  - 每块写 `// SAFETY:` 说明前置条件、不变量与后果；
  - 封装为安全 API；覆盖错误/边界测试；
  - 在驱动 README 记录理由、评审人与平台；
  - 通过 `cargo deny` 与静态审计（`scripts/check_tracing_baseline.py` 扫描驱动源码禁止 `unsafe`，需要时在审计配置中显式登记例外）。

## 5. 平台声明

- `DriverCaps.platform` 使用 `PlatformMask::{LINUX, WINDOWS, MACOS, OTHER}` 位图；`PlatformMask::current()` 协助判断。
- 当前平台不支持时 `open` 返回 `UnsupportedCapability`（`capability = "platform"`）。

## 6. 用 conformance 自测

```rust
use fh_io::ChannelConfig;
use fh_io_conformance::{run_driver_suite, Suite};

#[test]
fn my_driver_conforms() {
    run_driver_suite(&MyDriver::new()).unwrap();
    Suite::new(&MyDriver::new())
        .config(ChannelConfig::analog_out("dac0", range))
        .run()
        .unwrap();
}
```

套件使用 scoped subscriber 捕获事件，验证：trait 语义、能力一致性、错误结构、关闭幂等、Drop 安全、
SafeState 仅显式触发、tracing 字段契约与 `catch_unwind` 无 panic。

## 7. 发布前检查

- [ ] `cargo test`（含 conformance）通过。
- [ ] `cargo fmt`、`cargo clippy --all-targets -- -D warnings`。
- [ ] 无 stdout/stderr、无全局 subscriber、热路径无不必要分配。
- [ ] 版本锁定 `fh_io`，在 README 记录支持的平台/硬件与已知限制。
- [ ] `unsafe`（如有）已评审并记录。
