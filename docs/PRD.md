# PRD · fh_io（硬件通道抽象与模拟后端）

| 项 | 内容 |
|---|---|
| 模块 | M08 `fh_io`（第一梯队 · 独立开源库，持续维护） |
| 文档版本 | v0.1（草案） |
| 日期 | 2026-12-18 |
| 关联 | [`ARCHITECTURE.md`](../../fh_docs/docs/ARCHITECTURE.md) §6.2、§9 M08；[`requirements.md`](../../fh_docs/docs/requirements.md) REQ-EXT-006 |
| 开源许可（建议） | MIT OR Apache-2.0 |

---

## 1. 背景与定位

HIL、工业控制与机器人项目普遍面临“同一业务逻辑要能跑在真实硬件上，也要能在无硬件的模拟/回放/CI 环境运行”的问题。驱动各自为政会导致接口不一、模拟与真实行为不一致、测试无法覆盖。

`fh_io` 定位为**硬件通道的统一抽象层与模拟后端库**：定义通道模型、能力描述、错误语义与驱动适配 trait；内置回环/虚拟设备/录制回放模拟后端，与真实驱动实现同一接口。真实硬件驱动由社区或设备厂商以独立 crate 实现并注册，形成驱动生态。

---

## 2. 目标用户与典型场景

| 用户 | 场景 |
|---|---|
| HIL / 台架集成商 | 业务模块在真实 IO 与模拟 IO 之间切换 |
| 设备驱动作者 / 厂商 | 按统一 trait 实现硬件适配，无需了解上层框架 |
| 测试与仿真 | 无硬件环境下的回环、虚拟设备、故障注入与录放回放 |
| 应用开发者 | 以通道抽象编写逻辑，CI 中自动使用模拟后端 |

---

## 3. 目标与非目标

**目标**

- 最小、稳定、对象安全的通道抽象 trait，覆盖常见 IO 形态（数字/模拟/计数/总线帧）。
- 能力描述与结构化错误模型，启动前可校验通道是否满足需求。
- 与真实驱动**同接口**的模拟后端：回环、虚拟设备、录制回放、脚本激励。
- 可选安全态约定与时间戳，支持 HIL 场景的确定性测试。

**非目标**

- 不开发/认证具体硬件驱动（由社区/厂商独立 crate 提供）。
- 不做实时调度、传感器融合、信号总线（分别由 `fh_rt`/`fh_bus` 承担）。
- 不做硬件自动发现、设备树管理或配置 UI。
- 不保证硬实时；实时性由执行环境与驱动实现保证。

---

## 4. 功能需求（FR）

| 编号 | 需求 |
|---|---|
| FR-01 | **通道模型**：`Channel` 抽象支持读、写、批量读写、能力查询与打开/关闭；通道类型包括 `DigitalIn/Out`、`AnalogIn/Out`、`Counter`、`Bus`（定长帧）及可扩展定制类型。 |
| FR-02 | **能力描述 `ChannelCaps`**：方向、位宽/分辨率、量程、采样率上限、支持的时间戳精度、帧长度、是否支持回环/硬件触发等；启动前可校验规格兼容性。 |
| FR-03 | **驱动 trait 与注册**：`Driver`/`IoProvider` 工厂按类型名创建通道组；`DriverRegistry` 支持内置与外部 crate 注册；支持从通用配置（键值/`fh_data` 文档）实例化。 |
| FR-04 | **统一错误模型**：结构化错误（NotFound / Permission / Busy / Timeout / InvalidArgument / UnsupportedCapability / Protocol / Io 等），无 panic 泄漏；可携带通道标识与原始错误码。 |
| FR-05 | **时间戳与确定性**：读值带可选时间戳源（虚拟时钟/系统时钟/驱动时间戳）；模拟后端可注入确定性时钟。 |
| FR-06 | **模拟后端（内置）**：`Loopback`（写即读/反相可选）、`Virtual`（可配置初值、静态值、时间函数与故障注入：超时/断线/越界/非法帧）、`Replay`（加载录制数据按时间/步序回放）。与真实驱动实现同一 trait、同一能力校验。 |
| FR-07 | **录制与激励**：可选帧日志/录制格式（简单确定性格式），用于回放与测试夹具；支持脚本化输入序列。 |
| FR-08 | **安全态辅助**：可选 `SafeState` trait/接口，描述通道安全输出值与执行方法；由上层（FH 执行节点）在故障时调用，库本身不自动触发。 |
| FR-09 | **批量与性能**：批量读/写接口（一次调用多通道/多帧）；小帧热路径低开销、可选零拷贝切片写入。 |
| FR-10 | **统一 tracing 故障追溯与诊断**：通道打开/关闭/读写错误、能力不匹配、驱动错误等以 `tracing` Span/Event 输出（Span 名 `fh_io.channel`/`fh_io.driver`，字段符合 FH §8.11）；`tracing` 为默认基础依赖，不初始化全局 subscriber、不直接写 stdout/stderr；驱动 crate 遵循同一 tracing 约束（不得自建日志或初始化 subscriber）；能力与状态查询保留。 |

---

## 5. 非功能需求（NFR）

| 编号 | 指标 | 目标 |
|---|---|---|
| NFR-01 | 接口稳定性 | 核心 trait 对象安全、最小化；通过 trait 扩展新通道类型/驱动而不改动核心 crate |
| NFR-02 | 模拟一致性 | 模拟后端与真实驱动使用同一 trait 与同一套能力校验；切换仅改配置 |
| NFR-03 | 开销 | 抽象层额外开销 ≤ 1 µs/次小帧读写（回环基准，参考机）；批量接口摊薄单帧开销 |
| NFR-04 | 确定性 | 虚拟时钟 + 回环/回放后端同输入同输出（多次运行摘要一致） |
| NFR-05 | 可靠性 | 错误不 panic；打开资源失败可诊断；无泄漏（Drop 关闭句柄）；畸形回放/配置数据不崩溃 |
| NFR-06 | 平台 | 纯 Rust 核心跨平台（Linux/Windows/macOS）；仅小端目标；驱动 crate 自声明平台支持；MSRV 1.89 |
| NFR-07 | 扩展性 | 提供驱动模板 crate 与示例；外部 crate 实现 trait 即可注册使用 |
| NFR-08 | tracing 基线 | `tracing` 默认基础依赖、无 subscriber 无障碍；抽象层/热路径额外开销 ≤ 1%（回环基准门禁）；错误事件 100% 带统一 `fh.*` trace 字段契约 |

---

## 6. 接口草案

```rust
pub trait Driver: Send + Sync {
    fn driver_name(&self) -> &str;
    fn capabilities(&self) -> DriverCaps;
    fn open(&self, cfg: &ChannelConfig) -> Result<Box<dyn Channel>, IoError>;
}

pub trait Channel: Send {
    fn caps(&self) -> ChannelCaps;
    fn read(&mut self) -> Result<Sample, IoError>;
    fn write(&mut self, sample: &Sample) -> Result<(), IoError>;
    fn read_batch(&mut self, out: &mut [Sample]) -> Result<usize, IoError> { /* 默认逐帧 */ }
    fn close(&mut self) -> Result<(), IoError>;
}

// 模拟后端示例
let channel = SimDriver::new()
    .backend(SimBackend::Virtual(VirtualConfig::new().initial(0.0).fault(Fault::TimeoutOnRead(2))))
    .open(&ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0)))?;

// 注册与配置驱动创建
let mut reg = DriverRegistry::new();
reg.register("sim", SimDriver::new());
reg.register("vendor_can", vendor_can::Driver::new());
let chan = reg.open_from_config(&cfg_doc)?;
```

核心类型：`Sample`, `ChannelCaps`, `DriverCaps`, `ChannelConfig`, `Driver`, `Channel`, `DriverRegistry`, `SimDriver`, `SimBackend`, `ReplaySource`, `IoError`, `SafeState`。

---

## 7. 与 FH 的边界

- FH 硬件 IO / 仿真模块（业务模块）依赖 `fh_io` 实现通道访问；模拟后端用于 FH 的 `fh_mock` 与开发调试。
- FH 的模块清单、能力 `caps` 校验、信号总线映射、安全态代写由 FH 层完成；`fh_io` 只提供通道能力查询与安全态调用接口。
- `fh_fmi` 可通过 `fh_io` 或独立接口交换变量；驱动 crate 独立发布，不在 FH 仓库内维护。

---

## 8. 开源与社区治理建议

- 核心 `fh_io`（trait + 模拟后端）独立仓库开源；**驱动以外部 crate 生态形式存在**，维护归贡献者/厂商。
- 双许可 MIT/Apache-2.0；提供驱动模板仓库模板、一致性测试套件（conformance tests）供驱动作者自测。
- 社区贡献方向：常见总线驱动适配（CAN/Modbus/串口/ADC/DAC 厂商库）、模拟后端增强、回放格式工具。
- 核心 trait 变更走 RFC/语义化版本；v1.0 前冻结能力描述与错误枚举的主要形态。

---

## 9. 里程碑与验收

| 阶段 | 内容 | 验收 |
|---|---|---|
| M0 | 核心 trait/Caps/Error/Registry/Sim 驱动（Loopback/Virtual） | 单元与 trait 一致性测试通过 |
| M1 | Replay/录制/确定性时钟/批量接口/安全态接口 | 回放一致性测试、确定性摘要一致 |
| M2 | 驱动模板与 conformance 套件、示例驱动 | 外部 crate 按模板实现并通过 conformance |
| M3 | 独立开源发布（文档/Cookbook/API 稳定） | API 快照冻结；CI 矩阵通过 |

---

## 10. 风险与开放问题

| 风险 / 问题 | 应对 |
|---|---|
| 抽象过度导致真实驱动难实现或能力不足 | 保守最小 trait + 能力描述 + 扩展类型；先实现 2–3 类真实/模拟驱动验证 |
| 同步 vs 异步接口选择 | 核心采用同步 trait（易适配任意运行时），上层可提供异步适配包装 |
| 模拟后端与真实驱动行为偏差 | `Virtual` 故障注入与能力一致性测试；文档明确模拟不保证真实时序 |
| 驱动生态质量参差 | conformance 套件与推荐清单；核心不捆绑未经验证驱动 |
| 实时性与分配 | 核心 trait 允许借用/切片；热路径默认无强制分配（批量接口可选） |
