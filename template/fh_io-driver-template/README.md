# fh_io 驱动模板（fh_io-driver-template）

最小可运行的 `fh_io` 外部驱动骨架（支持 `DigitalOut` 回环示例）。按以下步骤创建驱动 crate：

1. 复制本目录，修改 `Cargo.toml` 包名与仓库地址。
2. 将 `TemplateDriver` / `TemplateChannel` 重命名为你的驱动名称；
   `driver_name()` 与 `DriverCaps.driver_name` 必须一致且等于注册名。
3. 在 `tests/conformance.rs` 中加入你的通道配置，并 dev-dependency 引入 `fh_io-conformance`。
4. 运行 `cargo test`：conformance 套件会检查 trait 语义、能力一致性、错误模型、关闭幂等、
   Drop 安全、SafeState 不自动触发与 tracing 字段契约。

## 规则清单

- **依赖**：只允许 `fh_io`（锁版本）、`tracing = "0.1"` 与必要且经评审的平台库；
  禁止 `tracing-subscriber`/日志框架/async 运行时进入驱动正常依赖。
- **tracing**：使用 `fh_io::tracing` 提供的 `driver_span` / `channel_lifecycle_span` /
  `channel_trace_span` 与 `emit_channel_*` / `emit_safe_state_applied`；不得初始化全局
  subscriber，不得写 stdout/stderr（禁止 `println!/eprintln!/dbg!`）；热路径仅 `trace` 级。
- **unsafe**：模板默认 `#![forbid(unsafe_code)]`。FFI/MMIO 的 `unsafe` 必须最小化到最小块、
  逐块写 `// SAFETY:` 说明前置条件与不变量、封装为安全 API，并在此 README 记录理由与评审。
- **平台**：在 `DriverCaps.platform` 中声明支持平台（`PlatformMask`），不支持的平台
  `open` 返回 `UnsupportedCapability`（`capability = "platform"`）。
- **错误**：统一返回 `IoError`，携带 `ChannelId` 与操作名；库路径禁止 `unwrap/expect/panic`。
- **SafeState**：只实现接口，不得在错误、关闭或 Drop 中自动进入安全态。
