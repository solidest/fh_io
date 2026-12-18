# fh_io

**硬件通道统一抽象与模拟后端库**（FastHIL M08，独立开源 Rust 库）。

`fh_io` 定义最小、对象安全的硬件通道模型（`Driver` / `Channel`）、能力描述、结构化错误与驱动注册表，并内置与真实驱动**同接口、同能力校验**的模拟后端：回环（Loopback）、虚拟设备（Virtual，含故障注入）、录制/回放（Replay）与脚本激励。业务逻辑只需面向通道抽象编写，即可在真实硬件（由外部驱动 crate 提供）与无硬件 CI/仿真环境之间**仅通过配置切换**。

> 当前状态：**仓库初始化骨架 / 设计阶段（v0.1 设计稿，2026-12-18）**。
> 仓库仅含 `Cargo.toml`、`src/lib.rs` 占位、CI 骨架、许可证与设计文档；**尚无功能实现、测试结果或基准实测数据**。下方接口片段为**接口草案（待实现）**。

## 特性一览

| 能力 | 说明 | 状态 |
|---|---|---|
| 通道抽象 | `Driver`（工厂）与 `Channel`（读/写/批量/能力/关闭）；DigitalIn/Out、AnalogIn/Out、Counter、Bus 定长帧、`Custom` 扩展类型 | 设计（FR-01） |
| 能力描述与校验 | `ChannelCaps`/`DriverCaps`（方向、分辨率、量程、采样率、时间戳、帧长、回环/触发）；打开前兼容性校验 | 设计（FR-02） |
| 驱动注册与配置 | `DriverRegistry` 支持内置与外部 crate 注册；键值配置与可选 `fh_data::Doc` 配置实例化 | 设计（FR-03） |
| 结构化错误 | `IoError`（NotFound/Permission/Busy/Timeout/InvalidArgument/UnsupportedCapability/Protocol/Io 等），含通道标识、原始码与稳定错误码 | 设计（FR-04） |
| 时间戳与确定性 | 虚拟/系统/驱动时间戳；可注入 `VirtualClock`；确定性摘要 | 设计（FR-05） |
| 模拟后端 | Loopback（写即读/反相）、Virtual（初值/静态值/时间函数/超时/断线/越界/非法帧故障注入）、Replay（按时间/步序） | 设计（FR-06） |
| 录制与激励 | 确定性帧日志格式 v1、录制器、脚本化输入序列 | 设计（FR-07） |
| 安全态辅助 | 可选 `SafeState`；**仅由上层显式调用，库不自动触发** | 设计（FR-08） |
| 批量与性能 | `read_batch`/`write_batch`、Bus 借用切片读写；回环抽象开销目标 ≤1 µs/次 | 设计（FR-09、NFR-03） |
| 统一 tracing | Span `fh_io.channel` / `fh_io.driver`，`fh.*` trace 字段契约；默认依赖、无 subscriber 零输出 | 设计（FR-10、NFR-08） |

## 接口草案（待实现）

```rust
use fh_io::{
    ChannelConfig, Driver, DriverRegistry, Fault, Range, Sample, SampleValue, SimBackend,
    SimDriver, VirtualConfig,
};

// 直接使用模拟后端（接口草案，待实现）
let mut channel = SimDriver::new()
    .backend(SimBackend::Virtual(
        VirtualConfig::new().initial(0.0).fault(Fault::TimeoutOnRead { nth: 2 }),
    ))
    .open(&ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0)?))?;
channel.write(&Sample { value: SampleValue::Analog(3.3), timestamp: None })?;
let sample = channel.read()?; // 第 2 次读触发 Timeout

// 注册与配置驱动创建（接口草案，待实现）
let mut reg = DriverRegistry::with_builtin_sim();
reg.register("vendor_can", vendor_can::Driver::new())?;
let chan = reg.open_from_config(&cfg_doc)?; // cfg_doc: fh_data::Doc，feature = "doc"
```

> 以上签名以 [`docs/DESIGN.md`](docs/DESIGN.md) 第 4、7 章为准；实现阶段冻结为 `api/fh_io.api`。

## 边界与非目标

- **不捆绑真实硬件驱动**：核心仓库只含 trait、能力/错误模型与模拟后端；真实驱动以独立 crate 发布，经 `Driver` trait 注册接入。
- **模拟不保证真实时序**：Virtual/Replay 不模拟传播延迟、抖动、电气噪声或硬件溢出；仅保证接口语义、能力校验与确定性。
- **不自动触发安全态**：`SafeState` 仅在 FH 执行节点等上层显式调用时执行；库不在错误、故障、关闭或 Drop 时自动写安全输出。
- **零 FH 领域依赖**：不依赖 `fh_spec`/`fh_sdk`/`fh_fault`/`fh_control` 等领域 crate；通用辅助仅 `tracing` 与 `fh_data`（`TraceContext`，可选 `doc` 配置）。
- **非目标**：实时调度、信号总线、硬件自动发现/设备树/配置 UI、传感器融合、鉴权/加密、硬件实时性认证。

## 平台、工具链与 tracing 基线

| 项 | 约定 |
|---|---|
| 语言 / 版本 | 纯 Rust，edition 2021，MSRV **1.89**（开发工具链 1.95.0）；仅小端目标（大端编译期拒绝） |
| 平台 | 核心跨 Linux / Windows / macOS；外部驱动自声明平台支持（`DriverCaps.platform`） |
| 许可 | **MIT OR Apache-2.0**（双许可） |
| 核心依赖 | `tracing = "0.1"`（默认必需）；`fh_data = "=0.4.1"`（`default-features = false`，仅 `TraceContext` 辅助）；可选 feature `doc` 启用 `Doc` 配置解析 |
| tracing | 遵循 FastHIL ARCHITECTURE §8.11：默认启用、**不初始化全局 subscriber**、不写 stdout/stderr、不依赖 exporter；无 subscriber 时 no-op；错误事件 100% 携带 `fh.trace_id`/`fh.span_id`/`fh.parent_span_id`/`fh.trace_flags`；热路径仅 `trace` 级静态字段、零分配，无 subscriber 额外开销目标 ≤1% |
| 安全 | 核心 `#![forbid(unsafe_code)]`；库路径禁止 `unwrap/expect/panic`；配置/回放畸形输入零 panic 解析，Drop 释放资源 |

## 文档

| 文档 | 内容 |
|---|---|
| [`docs/PRD.md`](docs/PRD.md) | 需求基线：FR-01..FR-10、NFR-01..NFR-08、接口草案、M0–M3 里程碑、风险 |
| [`docs/DESIGN.md`](docs/DESIGN.md) | 设计稿：架构、核心类型、模拟后端/回放格式、错误与上限、tracing、测试与追溯矩阵 |
| [`docs/DEV_PLAN.md`](docs/DEV_PLAN.md) | 开发计划：W1 起（2027-01-04）的阶段/WP、排期、质量门禁、验收映射 |
| [`AGENT.md`](AGENT.md) | AI/贡献者编码约束：边界、流程、强制测试、健壮性、tracing 与提交前检查 |

## 与 FastHIL 的关系

- `fh_io` 对应 FastHIL **M08**（二：实时与通信），是 8 个独立开源基础库之一；FH 仅以锁定发布版本消费，不反向修改其实现。
- FH 硬件 IO / 仿真模块与 `fh_mock` 依赖 `fh_io` 进行通道访问；模拟后端用于开发调试、确定性 CI 与 Mock 运行时。
- FH 层负责业务模块清单、`caps` 校验、信号总线映射、安全态代写与看门狗；`fh_io` 只提供通道读写、能力查询与安全态调用接口。
- 跨库 trace 口径与 `fh_data 0.4.1` / `fh_rpc 1.0.0` 的 25 字节 `trace_context` 及 `fh.*` 字段一致；接口与需求依据见 FH `ARCHITECTURE.md` §6.2/§8.11/§9、`requirements.md` REQ-EXT-006。

## 驱动生态与 conformance

- 真实驱动由社区或设备厂商以独立 crate 实现 `Driver` 并注册；核心**不内置真实硬件驱动**。
- 计划提供驱动模板仓库与可发布的 conformance 套件 `fh_io-conformance`（同仓 `conformance/`，M2 交付）：统一校验 trait 语义、能力一致性、错误模型、关闭幂等、Drop 释放、`SafeState` 不自动触发与 tracing 字段契约。
- 驱动 crate 遵守相同的 tracing 约束（不得初始化 subscriber、不得写 stdout/stderr、热路径仅 trace 级）；FFI/MMIO 的 `unsafe` 须最小化并提供 `SAFETY` 说明与测试。

## 开源治理

- 核心库与 conformance 套件独立版本化（semver）；v1.0 前冻结能力描述与错误枚举的主要形态，核心 trait 变更走 RFC。
- 原始需求见 [`docs/PRD.md`](docs/PRD.md) §8；贡献指南、行为准则与安全声明将在 M3 发布阶段补齐。
- 许可：MIT（[`LICENSE-MIT`](LICENSE-MIT)）或 Apache-2.0（[`LICENSE-APACHE`](LICENSE-APACHE)），任选其一。
