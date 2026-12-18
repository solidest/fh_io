# fh_io 设计文档（DESIGN）

| 项 | 内容 |
|---|---|
| 文档版本 | v0.1（实现基线） |
| 日期 | 2026-12-18 |
| 状态 | 已实现并冻结 v0.1 API（与 `api/fh_io.api` 一致） |
| 依据 | [`PRD.md`](PRD.md) v0.1（FR-01..FR-10、NFR-01..NFR-08）、FastHIL `ARCHITECTURE.md` §6.2/§8.11/§9 M08（D8/D18）、`requirements.md` REQ-EXT-006、`DEPENDENCY_BASELINE.md` §2.4、`DEV_PLAN.md` |
| 范围 | 核心 crate `fh_io`、内置模拟后端、驱动 conformance 套件与外部驱动模板约定 |

> 说明：本文档描述的类型/trait/方法已全部实现，公共 API 由 `api/fh_io.api` 快照冻结；基准与覆盖率实测结果见 [`BENCHMARKS.md`](BENCHMARKS.md) 与 [`COVERAGE.md`](COVERAGE.md)。
## 1. 引言
### 1.1 目的
给出 `fh_io`（FastHIL M08：硬件通道抽象与模拟后端）的技术设计基线：同一业务逻辑通过统一通道 trait 运行在真实硬件（外部驱动 crate）与内置模拟后端（Loopback/Virtual/Replay/录制）之上，满足 FR-01..FR-10、NFR-01..NFR-08 与统一 `tracing` 基线（ARCHITECTURE §8.11）。
### 1.2 范围
最小对象安全的 `Driver`/`Channel` trait、能力描述 `ChannelCaps`/`DriverCaps`、结构化错误 `IoError`、`DriverRegistry`；内置模拟后端与录制/脚本激励；确定性虚拟时钟、批量读写、`SafeState` 辅助、统一 tracing 埋点；驱动模板与 conformance 套件约定。**不含任何真实硬件驱动。**
### 1.3 依据
PRD v0.1；ARCHITECTURE §6.2（扩展点 Driver）、§8.11（tracing 基线）、§9 M08、§11 D8/D18；requirements.md REQ-EXT-006；DEPENDENCY_BASELINE §2.4（`fh_data 0.4.1`、`fh_rpc 1.0.0`、MSRV 1.89）；FH DEV_PLAN M08 窗口与 WP2-4。
### 1.4 术语
| 术语 | 含义 |
|---|---|
| 通道（Channel） | 逻辑 IO 端点（如 `dac0`、`din3`、`can0`），由 `Driver::open` 创建 |
| 驱动（Driver） | 通道工厂 + 能力声明；真实驱动为外部 crate，模拟后端为内置实现 |
| 能力（Caps） | 驱动/通道声明的静态属性（方向、分辨率、量程、采样率、帧长、时间戳等） |
| 模拟后端 | 与真实驱动同 trait、同能力校验的测试/CI 后端 |
| 确定性摘要 | 对同输入样本字节流的稳定哈希，用于验证 NFR-04 |
| TraceContext | `fh_data 0.4.1` 的 25 字节共享 trace 上下文（`trace_id: u128`、`span_id: u64`、`trace_flags: u8`） |
## 2. 设计目标、约束与边界
### 2.1 设计目标
1. **最小稳定抽象**：trait 对象安全、同步、方法少；新通道类型/驱动不改核心 crate（NFR-01）。
2. **模拟与真实同接口**：共享 trait 与同一能力校验，切换仅改配置（NFR-02）。
3. **低开销**：回环抽象额外开销 ≤ 1 µs/次小帧读写；批量摊薄单帧开销（NFR-03）。
4. **确定性**：虚拟时钟 + Loopback/Virtual/Replay 同输入同输出，多次运行摘要一致（NFR-04）。
5. **健壮性**：错误不 panic；配置/回放零 panic 解析；Drop 释放资源（NFR-05）。
6. **可移植**：纯 Rust 核心跨 Linux/Windows/macOS，仅小端，MSRV 1.89（NFR-06）。
7. **驱动生态**：模板 + 示例 + conformance 套件（NFR-07）。
8. **tracing 基线**：默认 `tracing = "0.1"`、无 subscriber 零输出、热路径 trace 级零分配、字段契约 100%（NFR-08）。
### 2.2 约束与硬性边界
- 零依赖 FH 领域 crate（`fh_spec`/`fh_sdk`/`fh_fault`/`fh_control` 等）；仅上游通用库 `fh_data 0.4.1`（辅助）与 `tracing`。
- 不捆绑真实硬件驱动；驱动独立发布并自声明平台。核心不自动访问硬件、不提供鉴权/加密。
- 核心 trait 同步，上层可包装异步；热路径不强制分配；总线帧支持借用切片写。核心 trait 与模拟后端为安全 Rust（`#![forbid(unsafe_code)]`）；外部驱动 FFI/MMIO 须最小化、写 `SAFETY` 注释并有测试。
- **模拟后端不保证真实时序、抖动或电气特性**；只保证接口语义、能力校验与确定性。`SafeState` 由上层显式调用；库在错误/故障/关闭/Drop 时**不自动触发**。
### 2.3 非目标与 FH 边界
- 非目标：实时调度（`fh_rt`）、信号总线（`fh_bus`）、硬件自动发现/设备树/配置 UI、传感器融合、实时/安全认证。
- FH 层负责模块清单、业务 `caps` 校验、信号映射、安全态代写与看门狗；`fh_io` 仅提供读写、能力查询、安全态调用接口。
- FH 硬件 IO/仿真模块与 `fh_mock` 依赖 `fh_io`；`fh_fmi` 可选经 `fh_io` 交换变量，不在本库范围；驱动 crate 在 FH 仓库外维护。
### 2.4 驱动生态模型
```text
fh_io 核心: trait / caps / error / registry / sim 后端 / tracing 基线
   ▲ 依赖（锁版本）                ▲ dev-dependency
外部驱动 crate（厂商/社区）     fh_io-conformance（一致性套件）
   e.g. fh_io_vendor_can ──► 通过 conformance 自测并发布
```
驱动实现 `Driver` 并经 `DriverRegistry::register` 注册；模板仓库提供最小骨架与 tracing/unsafe 规则；conformance 套件验证 trait 语义、能力一致性、错误与 tracing 契约；核心不捆绑未验证驱动。
## 3. 总体架构与 crate 布局
### 3.1 模块目录（规划）
```text
fh_io/
├── src/{lib,sample,caps,config,error,driver,channel,registry,clock,safe_state,tracing}.rs
│    src/sim/{mod,loopback,virtual,replay,record,script}.rs
├── conformance/              # 独立可发布 crate `fh_io-conformance`
├── examples/example_driver/  # 示例驱动（publish = false，不进核心）
├── benches/  fuzz/  api/fh_io.api  scripts/   # 基准、fuzz、API 快照、审计/门禁脚本
```
### 3.2 内部模块职责
| 模块 | 职责 | 不负责 |
|---|---|---|
| `sample` | 样本值、时间戳、总线帧、自定义样本 | 通道状态、IO 语义 |
| `caps` | 能力描述、方向、兼容性校验 | 驱动创建、配置解析 |
| `config` | 配置构造器、键值配置、资源上限常量 | 硬件参数发现 |
| `error` | `IoError`、稳定错误码、通道/原始码携带 | 日志输出（交给 tracing） |
| `driver`/`channel`/`registry` | 对象安全 trait、批量与 Bus 切片默认实现、SafeState 访问器、驱动注册与查找 | 具体协议、锁与调度、全局单例 |
| `sim` | Loopback/Virtual/Replay/Recorder/Script | 真实时序保证 |
| `clock`/`safe_state` | 时钟抽象与注入、显式安全态接口 | 实时调度/PTP、自动触发/看门狗 |
| `tracing` | §8.11 字段契约、Span 快路径、错误事件 | subscriber 初始化、导出 |
### 3.3 依赖与 feature 划分
Cargo 依赖清单（草案）：
```toml
[features]
default = []
doc = []   # 启用 fh_data::Doc 配置入口；fh_data 已是 TraceContext 辅助依赖，不新增依赖
[dependencies]
tracing = "0.1"
fh_data = { version = "=0.4.1", default-features = false }
[dev-dependencies]
tracing-subscriber = "0.3"   # 仅契约测试捕获 Span/Event；不进库依赖
```
| 依赖 / feature | 版本 | 必选 | 用途 |
|---|---|---|---|
| `tracing` | `"0.1"` | 是（默认基础依赖，不可关闭） | 统一故障追溯；无 subscriber 无障碍 |
| `fh_data` | `=0.4.1`，`default-features=false` | 是（辅助） | 复用 `TraceContext`/hex/`with_trace_context`；不启用格式/`serde` |
| feature `doc` | 默认关闭 | 否 | 启用 `fh_data::Doc` 配置解析（`open_from_config`） |
| `fh_rpc` | `1.0.0` | 否（不进依赖） | 仅作 25 字节 `trace_context` 线格式/字段口径互操作参照 |
| dev: `criterion`/`proptest`/fuzz | 实现期锁定 | 仅基准/属性/fuzz | 不进入库依赖 |

`#![forbid(unsafe_code)]`、`#![warn(missing_docs)]`；Cargo lints 对库路径禁止 `unwrap_used`/`expect_used`（测试模块显式 allow）。模拟后端不做 feature 门控（FR-06「内置」）；核心依赖 `std`（`Box/Arc/RwLock/File/Instant`），`no_std` 不在范围。

实现期补充：`fh_data = "=0.4.1"` 以 `path = "vendor/fh_data"` 随仓库 vendored（保持锁定版本与 `default-features = false`），以便离线/可复现构建；新增非默认 feature `bench-support` 仅暴露 `bench_support::reference_loopback_channel`（关闭 tracing 门控的同路径参考通道）供 NFR-08 配对基准使用，不改变默认行为与 tracing 依赖。
### 3.4 外部驱动模板与 conformance 位置
- **模板**：独立仓库 `fh_io-driver-template`，含 `Driver`/`Channel` 骨架、`tests/conformance.rs`（dev-dependency 引入 `fh_io-conformance`）、tracing/unsafe/平台声明规则说明。
- **conformance 套件**：本仓库 `conformance/` 发布为 `fh_io-conformance`，暴露 `run_driver_suite(driver)` 等入口；可用 `tracing-subscriber` 的 scoped subscriber 捕获事件，不初始化进程全局 subscriber。
- **示例驱动**：`examples/example_driver` 为无硬件的寄存器模型（`vendor_can` 风格），验证「外部 crate 实现 trait → 注册 → 仅改配置从 sim 切换」。
## 4. 核心数据模型与类型

> 均为接口草案（待实现），与 PRD §6 草案一致并在 v0.1 细化。
### 4.1 通道类型与配置
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction { In, Out, InOut }
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ChannelType { DigitalIn, DigitalOut, AnalogIn, AnalogOut, Counter, Bus, Custom(String) } // Custom 由驱动定义语义
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range { pub min: f64, pub max: f64 }
impl Range {
    pub fn new(min: f64, max: f64) -> Result<Self, IoError>; // 有限且 min<max，否则 InvalidArgument
    pub fn contains(&self, v: f64) -> bool;
    pub fn contains_range(&self, other: &Range) -> bool;
}
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelConfig {
    pub driver: Option<String>,       // None 用于直接 SimDriver::open；registry 要求 Some
    pub channel: String,              // 逻辑通道名/地址，如 "dac0"
    pub kind: ChannelType,
    pub range: Option<Range>, pub resolution_bits: Option<u8>,
    pub max_sample_rate_hz: Option<u32>,
    pub frame_len: Option<u16>,       // Bus 必填（1..=MAX_FRAME_LEN）
    pub timestamp: TimestampSource,   // 默认 None
    pub require_loopback: bool, pub require_hardware_trigger: bool,
    pub options: KeyValueConfig,      // 驱动私有键值（受长度/数量上限约束）
}
impl ChannelConfig {
    pub fn digital_in(c: impl Into<String>) -> Self; pub fn digital_out(c: impl Into<String>) -> Self;
    pub fn analog_in(c: impl Into<String>, r: Range) -> Self;
    pub fn analog_out(c: impl Into<String>, r: Range) -> Self; // PRD 草案示例
    pub fn counter(c: impl Into<String>) -> Self; pub fn bus(c: impl Into<String>, frame_len: u16) -> Self;
    pub fn custom(c: impl Into<String>, type_name: impl Into<String>) -> Self;
    pub fn with_driver(mut self, driver: impl Into<String>) -> Self;
}
```
### 4.2 样本与时间戳
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimestampSource { None, Virtual, System, Driver } // Driver = 驱动自报
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timestamp { pub ns: u64, pub source: TimestampSource }
#[derive(Clone, Debug, PartialEq)]
pub struct BusFrame { pub id: u32, pub data: Box<[u8]> } // 定长：data.len() == caps.frame_len
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomSample { pub type_name: String, pub data: Box<[u8]> }
#[derive(Clone, Debug, PartialEq)]
pub struct Sample { pub value: SampleValue, pub timestamp: Option<Timestamp> }
#[derive(Clone, Debug, PartialEq)]
pub enum SampleValue {
    Digital(bool), Analog(f64), Counter(u64), Bus(BusFrame), Custom(CustomSample),
}
impl Sample { pub fn default_for(kind: &ChannelType) -> Self; } // 便捷构造器（草案）
```
- 标量样本（Digital/Analog/Counter）为栈内枚举，读写热路径零堆分配；`Bus`/`Custom` 拥有堆缓冲，零拷贝切片路径见 §4.4。数值校验：`Analog` 必须有限（拒绝 NaN/Inf）；写入值必须在 `caps.range` 内否则 `OutOfRange`；量化语义由驱动处理，核心校验边界。
### 4.3 能力描述与兼容性校验
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimestampCaps {
    pub supported: bool,
    pub resolution_ns: Option<u64>,     // 支持的时间戳最小分辨率（越小越精确）
    pub sources: TimestampSourceMask,   // Virtual/System/Driver 可用来源位图
}
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelCaps {
    pub kind: ChannelType, pub direction: Direction,
    pub resolution_bits: Option<u8>, pub range: Option<Range>,
    pub max_sample_rate_hz: Option<u32>, pub timestamp: TimestampCaps,
    pub frame_len: Option<u16>,          // Bus 定长帧长度
    pub loopback: bool, pub hardware_trigger: bool, // 是否支持回环/硬件触发
    pub safe_state: bool,                // 是否提供 SafeState
    pub max_batch: Option<u32>,          // 单次批量上限；None = 不限（仍受内存约束）
    pub zero_copy_slice: bool,           // 是否原生支持 Bus 切片零拷贝写
}
#[derive(Clone, Debug, PartialEq)]
pub struct DriverCaps {
    pub driver_name: String, pub protocol_version: u16, // 驱动自声明，v0.1 约定为 1
    pub supported_kinds: Vec<ChannelType>, pub max_channels: Option<u32>,
    pub timestamp: TimestampCaps,
    pub supports_loopback: bool, pub supports_fault_injection: bool,
    pub supports_recording: bool, pub supports_safe_state: bool,
    pub platform: PlatformMask,          // 驱动声明的平台支持
}
```
**兼容性校验算法** `caps::validate_compat(cfg, driver_caps, channel_caps) -> Result<(), IoError>`：
1. 配置结构校验：`channel` 非空且 ≤ 128 字节；`kind` 合法；`range` 有限且 `min < max`；`resolution_bits ∈ 1..=64`；`frame_len ∈ 1..=MAX_FRAME_LEN`；`options` 数量/长度受限；否则 `InvalidArgument`。驱动层要求 `driver_name` 匹配注册名、`cfg.kind` 在 `supported_kinds`（`Custom(name)` 精确匹配）、`max_channels` 未超限。
2. 通道与方向：`channel_caps.kind == cfg.kind`；DigitalIn/AnalogIn 为 `In`，DigitalOut/AnalogOut 为 `Out`，Loopback 为 `InOut`；`Custom` 方向由驱动定义。
3. 数值规格：配置 `range` 时要求 `channel_caps.range.contains_range(&cfg.range)`；`resolution_bits` 要求 `caps >= 配置值`；`max_sample_rate_hz` 要求 `cfg <= caps`；`Bus` 要求 `frame_len` 精确相等。
4. 时间戳与特性：`cfg.timestamp != None` 时要求 `timestamp.supported` 且来源位图包含请求来源；`require_loopback`/`require_hardware_trigger` 必须被驱动与通道支持。
5. 任何失败返回 `UnsupportedCapability`（字段 `capability`/`expected`/`actual`），不修改任何设备状态。
### 4.4 驱动、通道、注册表与模拟类型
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
    fn write_batch(&mut self, samples: &[Sample]) -> Result<usize, IoError> { /* 默认逐帧 */ }
    fn write_bus(&mut self, id: u32, payload: &[u8]) -> Result<(), IoError> { /* 默认包装 Sample::Bus */ }
    fn read_bus_into(&mut self, out: &mut [u8]) -> Result<BusRead, IoError> { /* 默认复制路径 */ }
    fn safe_state(&mut self) -> Option<&mut dyn SafeState> { None }
    fn close(&mut self) -> Result<(), IoError>;
}
pub struct DriverRegistry { /* RwLock<HashMap<Arc<str>, Arc<dyn Driver>>> */ }
impl DriverRegistry {
    pub fn new() -> Self;
    pub fn with_builtin_sim() -> Self;      // 注册 "sim" -> SimDriver::new()
    pub fn register<D: Driver + 'static>(&mut self, name: impl Into<String>, driver: D) -> Result<(), IoError>;
    pub fn register_arc(&mut self, name: impl Into<String>, driver: Arc<dyn Driver>) -> Result<(), IoError>;
    pub fn get(&self, name: &str) -> Option<Arc<dyn Driver>>;
    pub fn open(&self, cfg: &ChannelConfig) -> Result<Box<dyn Channel>, IoError>; // 查表 + 能力校验
    pub fn open_from_kv(&self, kv: &KeyValueConfig) -> Result<Box<dyn Channel>, IoError>;
    #[cfg(feature = "doc")]
    pub fn open_from_config(&self, doc: &fh_data::Doc<'_>) -> Result<Box<dyn Channel>, IoError>;
}
pub enum SimBackend { Loopback(LoopbackConfig), Virtual(VirtualConfig), Replay(ReplayConfig) }
pub struct SimDriver { /* Arc<dyn Clock> + 默认 backend */ }
impl SimDriver {
    pub fn new() -> Self; pub fn with_clock(self, clock: Arc<dyn Clock>) -> Self;
    pub fn backend(self, backend: SimBackend) -> Self;
    pub fn open(&self, cfg: &ChannelConfig) -> Result<Box<dyn Channel>, IoError>; // 委托 Driver::open
}
pub enum ReplaySource { Bytes(Arc<[u8]>), File(PathBuf), Script(Vec<ScriptStep>) } // 脚本化输入 FR-07
pub trait SafeState {
    fn safe_output(&self) -> Option<&Sample>;   // 输入类通道返回 None
    fn enter_safe_state(&mut self) -> Result<(), IoError>;
}
```
### 4.5 时钟与错误
```rust
pub trait Clock: Send + Sync { fn now_ns(&self) -> u64; }
pub struct VirtualClock { /* AtomicU64 */ }
impl VirtualClock {
    pub fn new(start_ns: u64) -> Self; pub fn now_ns(&self) -> u64;
    pub fn advance_ns(&mut self, delta_ns: u64) -> Result<u64, IoError>; // checked_add；溢出 InvalidArgument
    pub fn set_ns(&mut self, ns: u64) -> Result<(), IoError>;            // 仅允许前进
}
pub struct SystemClock; // 单调 Instant 锚点；无 panic
```
`IoError` 详见 §8：`ErrorKind` 含 NotFound/Permission/Busy/Timeout/InvalidArgument/UnsupportedCapability/Protocol/Io/Closed/Disconnected/OutOfRange/InvalidFrame/ResourceLimit/Config/Internal；携带 `channel: Option<ChannelId>`、`operation`、`raw_code: Option<i32>`、`detail`。`ChannelId { driver: Arc<str>, channel: Arc<str> }`，tracing/错误中借用 `&str`，热路径不格式化。
## 5. 执行、并发模型与生命周期
### 5.1 同步 trait 与线程安全
- 核心 trait 全同步：`Driver: Send + Sync`（多线程共享打开通道），`Channel: Send`（独占所有权、`&mut self`，不要求 `Sync`）。PRD §10 已裁决同步接口；上层（`fh_mock`/`fh_exec`）可包装为异步任务。
- 通道句柄单属主；驱动内部可变状态自行同步，核心不提供锁。
- `DriverRegistry` 使用 `RwLock<HashMap<Arc<str>, Arc<dyn Driver>>>`；`open` 取读锁克隆 `Arc` 后立即释放，再调用 `driver.open`，避免慢驱动阻塞注册表。重复名默认返回 `InvalidArgument`（显式替换策略见 §15）。核心无全局可变单例。
- `SimDriver` 的故障计数器、状态机位于各自通道实例；关闭重开重置。
### 5.2 打开、关闭与 Drop
1. `Driver::open`：`fh_io.driver` Span → 结构校验 → 驱动能力校验 → 构造通道 → 通道能力校验 → 返回 `Box<dyn Channel>`；失败不泄漏资源，错误带驱动/通道/操作与稳定码。
2. `close` 幂等：首次释放句柄并返回结果，重复返回 `Ok(())`；关闭后读写返回 `Closed`；错误可诊断、不 panic。
3. **Drop**：模拟通道与录制器在 `Drop` 中执行等价于 `close` 的清理（忽略错误、不调用用户回调、不 panic）；trait 文档与 conformance 要求外部驱动遵守。Drop 不自动触发 `SafeState`；`Channel` 不实现 `Clone`，共享由上层外部同步，核心热路径无锁。
### 5.3 批量接口默认实现
- `read_batch`/`write_batch` 默认逐帧调用；遇 `Err` 立即返回（不保证回滚已执行前缀），驱动可覆盖为原子/批处理；读 `Ok(n)` 中 `n < out.len()` 表示暂无更多数据。Sim 后端覆盖批量路径：单次状态访问内完成，摊薄分派与时间戳开销（NFR-03）。
- `write_bus`/`read_bus_into` 为可选零拷贝切片路径：默认实现复制/包装，`caps.zero_copy_slice = true` 的驱动应覆盖；`read_bus_into` 返回 `BusRead { frame_id, len, timestamp }`。批量单次调用受 `MAX_BATCH_ITEMS`（默认 4096）约束，超限 `InvalidArgument`；调用方提供缓冲，核心不分配。
### 5.4 时间戳与确定性时钟
- `TimestampSource::None`：`timestamp = None`（零开销）；`Virtual`：从注入 `Arc<dyn Clock>` 取 `now_ns()`，不自动走表，由测试/上层 `advance_ns` 推进；`System`：单调时钟（`Instant` 锚点，仅开发/诊断）；`Driver`：驱动自报（如硬件时间戳）。
- 所有模拟后端共享同一时钟注入点；`SimDriver::new()` 默认零起点 `VirtualClock`，确定性优先，测试不隐式依赖真实时间。
### 5.5 热路径与分配
- 标量读写：无堆分配、无格式化、无全局锁；Loopback 为单次状态更新/读取。tracing：仅一次 `span_enabled!(Level::TRACE)` 判断；无 subscriber 时返回 `None` Guard、零输出。
- 错误路径（冷路径）允许 `detail: Arc<str>` 等有界分配；成功路径不构造错误文本；配置/回放加载冷路径有界分配（§8）。
## 6. 关键流程与算法
### 6.1 配置 → DriverRegistry → 通道创建
```text
KeyValueConfig / fh_data::Doc ──解析（有界、零 panic）──► ChannelConfig
  ──► registry.get(driver) ──► driver.capabilities() ──► 驱动层能力校验（§4.3 步骤 1）
  ──► driver.open(&cfg) ──► 构造通道 ──► channel_caps() ──► 通道层校验（§4.3 步骤 2–4）
  ├─ 成功：Box<dyn Channel>（info 事件）
  └─ 失败：IoError（driver/channel/operation/稳定码/raw_code）
```
`open_from_config`（feature `doc`）读取 `fh_data::Doc` 字段：`driver`、`channel`、`type`（`digital_in`/`digital_out`/`analog_in`/`analog_out`/`counter`/`bus`/`custom:<name>`）、`range`（`[min,max]`）、`resolution_bits`、`max_sample_rate_hz`、`frame_len`、`timestamp`、`options` 对象；未知字段忽略但受数量上限约束；缺必填/类型不符返回 `Config`/`InvalidArgument`。`open_from_kv` 为等价键值入口（如 `type=analog_out`），语义一致。
### 6.2 Loopback 后端
- 打开校验 `kind` 为 AnalogIn/Out、DigitalIn/Out、Counter、Bus（`Custom` 拒绝或由扩展定义）；`direction = InOut`、`loopback = true`。状态：`last: Option<Sample>`、反相标志 `LoopbackConfig::invert(bool)`（默认 false）、`LoopbackConfig::initial`。
- `write`：校验类型与范围 → 反相变换 → 存 `last`；`read`：返回 `last` 克隆；无写入时返回配置初值，未配置初值返回类型零值。反相：Analog 对称范围取 `-v`，非对称按 `min + max - v` 镜像；Digital 取 `!b`；Counter/Bus 不支持反相（打开时报 `UnsupportedCapability`）。写后立即可读；标量路径零分配。
### 6.3 Virtual 后端
- `VirtualConfig`：`initial: SampleValue`、`static_value: Option<SampleValue>`、`time_fn: Option<TimeFn>`、`faults: Vec<Fault>`、`safe_state: Option<Sample>`、`script: Option<Script>`。
- 值语义：`static_value`（恒为该值）与 `time_fn`（在 `t = clock.now_ns()` 求值，`TimeFn::Constant/Linear/Sine/Table` 全确定性、无随机）**互斥**，同时配置报 `Config`；仅 `initial` 时输入返回初值，输出写后读返回最后写入值；Bus 输入返回模板帧（长度须等于 `frame_len`），输出返回最后写入帧。
- 故障注入（按通道操作计数，1 起算，确定性；仅 `DisconnectAfter` 使用累计操作总数，其余按读/写各自计数；关闭重开重置）：

  > 实现约定：`OutOfRange` 在对应读或写序号命中且 `value` 不在 `caps.range` 时生效；`InvalidFrame` 在第 `nth` 次 Bus 读到时返回 `InvalidFrame`；故障返回的 `IoError.raw_code` 使用 `sim::RAW_CODE_FAULT_*` 常量，回放/脚本耗尽使用 `RAW_CODE_EOF`。

| 故障 | 触发操作 | 行为 | 返回错误 |
|---|---|---|---|
| `Fault::TimeoutOnRead { nth }` | 第 `nth` 次读（批量内某帧） | 不改状态 | `Timeout` |
| `Fault::TimeoutOnWrite { nth }` | 第 `nth` 次写 | 不更新值 | `Timeout` |
| `Fault::DisconnectAfter { ops }` | 累计操作数超过 `ops` | 进入断开态，后续读写失败 | `Disconnected` |
| `Fault::OutOfRange { nth, value }` | 第 `nth` 次读/写注入越界值 | 仅 `value` 不在 range 时生效 | `OutOfRange` |
| `Fault::InvalidFrame { nth, payload }` | 第 `nth` 次 Bus 读 | 返回长度/内容非法帧 | `InvalidFrame` |

- `Script`（FR-07）：`ScriptStep { at_ns: Option<u64>, sample: Sample }`，按虚拟时钟或逐次读激励输入通道；与 `time_fn` 互斥。故障触发仍走统一错误事件（带 `error.code` 与 `fh.*`）。
### 6.4 Replay 后端、录制器与文件格式
格式 v1（确定性、小端、64 字节头，版本号 `1`）：
```text
Header (64B): magic[8]="FHIORPLY"; version u16=1; header_len u16=64; channel_kind u8 (1..7);
  flags u8 (bit0=by_time, 其余必须 0); frame_len u16; reserved u32=0; record_count u32 (≤上限);
  channel_len u16 (≤128); channel bytes...
Record（seq 严格递增，time_ns 单调不减）: seq u32; time_ns u64; flags u8 (bit0=injected_fault);
  payload_len u16 (≤MAX_FRAME_LEN); payload: Digital 1B(0/1) | Analog f64 LE | Counter u64 LE |
  Bus: frame_id u32 LE + 帧数据
```
- 实现冻结格式细节（v1）：固定头 64B 之后紧跟 `channel_len` 字节通道名（UTF-8），`header_len = 64 + channel_len`（`26..64` 为保留零字节，必须为 0）；`frame_len` 对 Bus 必须为 `1..=MAX_FRAME_LEN`，非 Bus 必须为 0；记录载荷 `payload_len` 精确等于该类型载荷长度（Bus 为 `4 + frame_len`，故 Bus 的 `payload_len` 上限为 `MAX_FRAME_LEN + 4`，其余 ≤ `MAX_FRAME_LEN`）；`seq` 严格递增、`time_ns` 单调不减（首条任意），记录 flags 仅 bit0（`injected_fault`）允许；`ReplayConfig.mode` 决定 `ByStep`/`ByTime` 回放语义。
- 解析顺序：校验 magic/version/header_len/flags/reserved → 校验 `record_count`/`channel_len`/`frame_len` 与总大小 ≤ `MAX_REPLAY_BYTES` → 流式逐条解析；长度用 `checked_add` 并与剩余字节比较后才推进/分配；`seq`/`time_ns` 单调性、保留位、载荷精确长度、尾部残留均返回 `Protocol`/`InvalidFrame`，**不 panic、不产生部分生效状态**（解析完成前不创建通道）。ByStep/ByTime 耗尽无数据返回 `Timeout` 且 `raw_code = RAW_CODE_EOF`；`read_bus_into` 在缓冲区小于 `frame_len` 时预检返回 `InvalidArgument`，不消费输入。
- 回放模式：`ByTime` 取 `clock.now_ns()` 返回 `time_ns <= now` 的下一帧（单帧 `read` 无到期帧返回 `Timeout`，批量返回 `Ok(0)`）；`ByStep`（默认）每次读返回下一帧，耗尽返回 `Timeout`（`raw_code` 区分 EOF）。
- 录制器：`Recorder` 包装 `Write`（文件/内存缓冲），`record(&sample)` 写确定性记录；`finish()` 回填 `record_count` 并校验总大小；`Drop` 时 flush（忽略错误）。Loopback/Virtual 可旁路录制，形成「录制 → `ReplaySource::Bytes/File` → 回放」往返测试；`ReplaySource::Script` 将 `ScriptStep` 转为内存记录序列，复用同一回放引擎与时间/步序语义。
### 6.5 SafeState 调用约定
- `Channel::safe_state()` 返回 `Option<&mut dyn SafeState>`；未实现/未配置返回 `None`（`caps.safe_state = false`）。库**不自动触发**：`close`、`Drop`、读写错误、故障注入、断线均不调用 `enter_safe_state`；仅上层（如 FH 执行节点）显式调用时执行。
- `enter_safe_state` 写入 `safe_output` 并返回结果；幂等；已关闭返回 `Closed`；输入通道 `safe_output` 为 `None` 时执行驱动定义动作或返回 `UnsupportedCapability`。模拟后端配置 `safe_state` 时实现：将安全输出写为当前/后续读值；测试断言「故障/关闭/Drop 后写值不变，显式调用后才变化」。
## 7. 公共 API 设计

> 与 PRD §6 草案一致，均为接口草案（待实现）。细化：`DriverRegistry::register` 返回 `Result`（重复注册/非法名可诊断，不 panic）；`Channel` 增补 `write_batch` 与 Bus 切片默认方法；`open_from_config` 由 feature `doc` 启用。

```rust
// 1) trait 与注册
let mut reg = DriverRegistry::with_builtin_sim();     // 或 new() + register("sim", SimDriver::new())?
reg.register("vendor_can", vendor_can::Driver::new())?;
let chan = reg.open_from_config(&cfg_doc)?;           // cfg_doc: fh_data::Doc，feature = "doc"
// 2) 直接使用模拟后端（PRD 草案）
let channel = SimDriver::new()
    .backend(SimBackend::Virtual(
        VirtualConfig::new().initial(0.0).fault(Fault::TimeoutOnRead { nth: 2 }),
    ))
    .open(&ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0)?))?;
// 3) 批量读写（接口草案）
let mut out = [Sample::default_for(&kind); 64];
let n = channel.read_batch(&mut out)?;
let written = channel.write_batch(&samples[..n])?;
// 4) SafeState（显式调用，不自动触发）
if let Some(ss) = channel.safe_state() { ss.enter_safe_state()?; }
// 5) 确定性时钟与回放
let clock = Arc::new(VirtualClock::new(0));
let sim = SimDriver::new().with_clock(clock.clone());
clock.advance_ns(1_000_000)?;
```
- 统一重导出 `fh_io::{Driver, Channel, DriverRegistry, SimDriver, SimBackend, ReplaySource, Sample, ChannelCaps, DriverCaps, ChannelConfig, IoError, SafeState, VirtualClock, ...}`；不新增独立日志 API；`open_from_config` 仅 `feature = "doc"` 导出。
## 8. 错误模型、资源限制与健壮性
### 8.1 错误模型
```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IoError {
    kind: ErrorKind,
    code: ErrorCode,                 // 稳定数值码（u16），与 kind 一一对应
    channel: Option<ChannelId>,      // { driver, channel }
    operation: &'static str,         // "open" | "read" | "write" | "close" | "batch" | "safe_state" | ...
    raw_code: Option<i32>,           // 驱动/协议原始码（OS errno、CAN 错误码等）
    detail: Option<Arc<str>>,        // 冷路径诊断文本
}
impl IoError { // 访问器：kind() / code() / channel() / raw_code() / operation() / detail()
    pub fn kind(&self) -> ErrorKind; pub fn code(&self) -> ErrorCode;
    pub fn channel(&self) -> Option<&ChannelId>; pub fn raw_code(&self) -> Option<i32>;
    pub fn operation(&self) -> &'static str; pub fn detail(&self) -> Option<&str>;
}
impl std::fmt::Display for IoError { /* 稳定格式：code + kind + operation + channel + raw_code */ }
impl std::error::Error for IoError {}
```
| `ErrorKind` | 稳定码 | 典型场景 |
|---|---|---|
| `NotFound` | `0x1001` | 驱动/通道不存在、回放无数据（EOF 以 `raw_code` 区分） |
| `Permission` | `0x1002` | 驱动无权限打开设备 |
| `Busy` | `0x1003` | 设备被占用 |
| `Timeout` | `0x1004` | 故障注入超时、按时间回放无到期帧 |
| `InvalidArgument` | `0x1005` | 参数/样本类型/数值非法、重复注册 |
| `UnsupportedCapability` | `0x1006` | 能力不匹配、不支持的要求 |
| `Protocol` | `0x1007` | 回放/配置格式错误、版本不符 |
| `Io` | `0x1008` | 文件/系统 IO 失败 |
| `Closed` | `0x1009` | 通道已关闭 |
| `Disconnected` | `0x100A` | 故障注入断线/设备掉线 |
| `OutOfRange` | `0x100B` | 写入/注入值超出量程 |
| `InvalidFrame` | `0x100C` | 总线帧长度/内容非法 |
| `ResourceLimit` | `0x100D` | 配置/回放/批量超过上限 |
| `Config` | `0x100E` | 配置缺字段/冲突/解析失败 |
| `Internal` | `0x100F` | 不变量破坏（不得由正常输入触发） |

- 所有公开 `Result` 使用 `IoError`；错误文本仅冷路径构造；`Display` 不 panic。
- **无 panic 泄漏**：库路径禁止 `unwrap/expect/panic!/unreachable!/todo!/unimplemented!` 与可能越界索引；不变量错误返回 `Internal`。外部驱动 panic 不由核心捕获（无 `catch_unwind` 热开销），conformance 以 `catch_unwind` 断言驱动对畸形输入不 panic。
### 8.2 资源上限常量（`config::limits`）
| 常量 | 默认值 | 用途 |
|---|---|---|
| `MAX_CHANNEL_NAME_LEN` / `MAX_FRAME_LEN` | 128 B / 4096 B | 通道名与 Bus 帧长上限 |
| `MAX_BATCH_ITEMS` | 4096 | 单次批量条目 |
| `MAX_CONFIG_NODES` / `MAX_CONFIG_DEPTH` / `MAX_CONFIG_OPTIONS` | 4096 / 16 / 64 | 配置节点、嵌套与 options 上限（键 ≤64 B、值 ≤1024 B） |
| `MAX_CONFIG_BYTES` | 1 MiB | 配置文件字节上限 |
| `MAX_REPLAY_BYTES` / `MAX_REPLAY_RECORDS` | 64 MiB / 1_000_000 | 回放文件与记录上限 |
| `MAX_FAULTS_PER_CHANNEL` / `MAX_SCRIPT_STEPS` | 64 / 1_000_000 | 故障注入与脚本步数上限 |

上限可经 `Limits` 结构在测试中调小验证边界；任何输入先与上限/剩余长度比较再决定遍历或分配。
### 8.3 畸形输入与 Drop 健壮性
- 回放/配置/脚本解析全部使用受检切片与 `checked_*`/`try_into`；拒绝截断、溢出、未知版本、保留位、超限计数；失败不留半初始化通道。`Drop` 清理：模拟通道释放状态与缓冲、录制器 flush/关闭文件、驱动内部句柄由驱动 Drop 关闭；Drop 不 panic、不触发安全态、不写 stdout/stderr。泄漏测试：反复打开/关闭后驱动活跃计数归零；录制器 Drop 后文件可读。
## 9. tracing 与可观测性
完整落地 ARCHITECTURE §8.11，与 `fh_data 0.4.1`/`fh_rpc 1.0.0` 同口径。
### 9.1 依赖与无 subscriber 语义
- `tracing = "0.1"` 为默认必需依赖；不依赖 `tracing-subscriber`/exporter（测试除外）；**从不初始化全局 subscriber**；**从不写 stdout/stderr**（禁止 `println!/eprintln!/dbg!` 与 `io::stdout/stderr` 日志）。
- 无 subscriber 时事件/`span_enabled!` 为 no-op；无后台线程、无全局状态、无需初始化；业务接入任意 subscriber 即获得完整链路。
### 9.2 Span 与字段
| Span 名 | 级别 | 触发点 | 字段 |
|---|---|---|---|
| `fh_io.driver` | `info` | `register`、`open`（非热路径） | `fh.*` 四字段、`driver.name`、`operation` |
| `fh_io.channel`（生命周期） | `info` | `open` 成功/`close`/显式 `safe_state` | `fh.*`、`driver.name`、`channel.id`、`channel.kind`、`operation` |
| `fh_io.channel`（热路径） | `trace` | `read`/`write`/`read_batch`/`write_batch`/`write_bus`/`read_bus_into` | `fh.*`、静态/借用的 `operation`、`channel.id`、`channel.kind` |

- `fh.*` 字段固定为 `fh.trace_id`（32 位小写十六进制，逻辑 u128）、`fh.span_id`（16 位小写十六进制，逻辑 u64）、`fh.parent_span_id`（16 位小写十六进制，可选）、`fh.trace_flags`（u8，bit0=sampled）；事件字段统一 `snake_case`。
- **复用 TraceContext**：`tracing` 模块调用 `fh_data::{TraceContext, with_trace_context, format_trace_id, format_span_id}`（0.4.1 公共 helper）生成/继承/格式化；25 字节布局与 `fh_rpc 1.0.0` 一致。跨库通过当前 Span 或显式 `with_trace_context` 注入；无注入时生成新根 trace。核心不重复实现 hex/线格式/随机 ID。
- 热路径字段全部为静态字面量或栈上十六进制缓冲的 `&str` 借用，零堆分配；`span_enabled!(Level::TRACE)` 未启用时直接跳过 `TraceFields` 构造。
### 9.3 事件与级别
| 事件名 | 级别 | 字段 / 说明 |
|---|---|---|
| `channel.open` / `channel.close` | `info` | 生命周期；`driver.name`、`channel.id` |
| `driver.register` | `debug` | 注册动作；`driver.name` |
| `channel.error` | `error`（`Timeout`/`UnsupportedCapability` 可为 `warn`） | 读写/打开/关闭/批量/能力不匹配/驱动错误；必须含 `fh.trace_id`/`fh.span_id`/`fh.parent_span_id`（如存在）/`fh.trace_flags` + `error.code`、`error.kind`、`operation`、`driver.name`、`channel.id`、`raw_code`（可选） |
| `capability.mismatch` | `warn` | 能力校验失败；`capability`、`expected`、`actual` 与 `fh.*` |
| `driver.error` | `error` | 驱动层错误（核心记录返回的 `IoError`）；`fh.*` + 错误字段 |
| `safe_state.applied` | `info` | 仅显式调用成功时 |

- 错误事件 **100% 带 `fh.*` 字段**：错误为冷路径，发射时用栈缓冲构造当前 `TraceFields`；无 subscriber 时事件宏 no-op、不构造缓冲。热路径成功不发射事件（仅 TRACE Span）；失败进入 `#[cold]` 的 `emit_error`。
### 9.4 驱动 crate 约束与契约测试
- 驱动 crate 遵循同一约束：`tracing` 默认依赖；不得初始化 subscriber、不得写 stdout/stderr、不得引入日志框架；自身事件须含 `fh.*` 字段（经 `fh_data::TraceContext`）；热路径仅 `trace` 级静态字段；错误通过返回 `IoError` 由核心记录或自行以 tracing 事件记录。契约测试（`tests/tracing_contract.rs`，开发依赖 scoped subscriber）：捕获 `fh_io.channel`/`fh_io.driver`，验证字段格式（32/16 位小写 hex、flags 为 u8）、`with_trace_context` 的 parent 关系、每条错误事件含四个 `fh.*` 字段、无 subscriber 时无输出；静态审计 `scripts/check_tracing_baseline.py` 扫描 `src/` 禁止写法；conformance 套件对驱动重复字段断言。
## 10. 性能设计与基准口径
> 以下为 PRD 目标与测量口径，**当前无实测数据**；实现阶段建立基准并记录于 `docs/BENCHMARKS.md`。
- **目标映射**：NFR-01/02/05/06/07 见 §2/§4.3/§8/§11/§13/§14；本节量化门禁为 NFR-03（回环 ≤1 µs/次）、NFR-04（摘要一致）、NFR-08（tracing ≤1%）。
- **设计手段**：标量样本栈内零分配；`Channel: &mut self` 独占无锁；`span_enabled!` 快速门控；错误构造 `#[cold]`；Sim 后端批量单次调用处理；Bus 借用切片写。
- **NFR-03 抽象层开销**：`loopback_abstraction` 基准比较「经 `&mut dyn Channel` 调用 Loopback 的 read+write 小帧（Digital/Analog）」与「直接内存状态基线函数」；Linux x86_64、release（LTO thin）、单线程、1e6 次迭代、7 次中位数；目标抽象层额外开销 **≤ 1 µs/次**。另报批量（64/256 帧）单帧摊薄成本，要求 ≤ 单帧路径。
- **NFR-08 tracing 开销**：配对基准「裸路径」与「含 tracing 埋点同一路径」在无 subscriber 下对比（`span_enabled!` 为 false），7 次中位数取比值；目标 **≤ 1%**，由 `scripts/tracing_overhead.py --check` 门禁；计数分配器断言热路径零分配。
- **NFR-04 确定性与测量方法**：固定脚本（虚拟时钟 + Loopback/Virtual/Replay 序列）对样本字节（value + timestamp LE + 类型/帧长）计算稳定摘要（FNV-1a 64 或 `fh_data::stable_hash`，实现期冻结），重复 100 次与跨平台小端一致。criterion 基准在 `benches/`；`scripts/bench_gate.py` 校验基线（回归容差建议 15% 相对 + PRD 硬线）；耗时断言不放入普通单测（仅分配计数等确定性断言）；报告记录机器、工具链、依赖版本与复现命令。
## 11. 平台适配与特性开关
- 核心跨平台：Linux/Windows/macOS（CI 三平台矩阵）；纯 Rust、edition 2021；仅小端：`#[cfg(target_endian = "big")] compile_error!("fh_io requires a little-endian target")`（NFR-06）；线格式/帧格式全部显式小端字节序。MSRV 1.89；开发/CI 工具链 1.95.0（与 `rust-toolchain.toml` 一致）。
- 驱动通过 `DriverCaps.platform: PlatformMask` 自声明平台（`LINUX`/`WINDOWS`/`MACOS`/`OTHER` 位图，`PlatformMask::current()` 辅助比较）；不支持当前平台时 `open` 返回 `UnsupportedCapability`（`capability = "platform"`）。
- Feature 矩阵：`default` 与 `doc` 均须构建/测试；`--all-features` 为 CI 全量；无平台相关 feature。核心依赖仅 `tracing` + `fh_data 0.4.1`（`default-features=false`），不引入 `serde`/`tokio`/OS 硬件库。
## 12. 安全与信任边界

- **无自动硬件访问/鉴权/安全态**：核心打开通道仅产生逻辑/模拟句柄，真实硬件访问只在外部驱动 `open` 中；不提供访问控制、令牌或加密，部署方以 OS 权限与受信环境隔离设备。核心不因错误/故障/关闭/Drop 自动写安全输出；安全决策与看门狗归 FH 执行节点（FR-08、§7）。
- **驱动信任边界**：外部驱动与核心同进程，拥有其声明的设备权限；核心无法沙箱化驱动。质量由 conformance、推荐清单与 unsafe 评审约束；不捆绑未验证驱动。
- **配置/数值校验与 unsafe 策略**：所有外部输入入口校验；`Range::new` 拒绝 NaN/Inf/倒置；限制解析资源防 DoS；`Custom` 选项由驱动严格校验。核心 `#![forbid(unsafe_code)]`（测试同）；外部驱动 FFI/MMIO 须最小化 `unsafe` 块、逐块 `// SAFETY:` 说明、封装安全 API、配合 conformance 与错误路径测试；模板列出清单。
- **模拟不保证真实时序**：不模拟传播延迟、抖动、电气噪声、硬件溢出；README/DESIGN 显式声明；真实时序在 Linux RT 台架验证（ARCHITECTURE D10）。
## 13. 测试设计
### 13.1 测试层次与必测矩阵
| 层次 | 内容 | 对应 |
|---|---|---|
| 单元/属性测试（proptest） | Sample/Range/Config 校验；错误码/Display；Loopback 变换；Virtual 初值/静态/时间函数/故障计数；回放编解码；录制回填；时钟溢出/回退；随机样本写读一致；任意字节解析回放/配置不 panic；`Range`/批量边界 | FR-01..FR-07、NFR-04/05 |
| 能力兼容矩阵 | 6 类内置类型 × 方向 × 范围/resolution/rate/frame_len/timestamp/loopback/trigger × 通过/拒绝，表驱动断言 `UnsupportedCapability` 字段 | FR-02、NFR-02 |
| 模拟确定性 | 固定虚拟时钟脚本在 Loopback/Virtual/Replay 上摘要 100 次一致，跨测试进程一致 | FR-05/06、NFR-04 |
| 故障注入 | 每种 Fault 的触发序号、前序正常、触发后错误类型/`raw_code`/错误事件；Disconnect 持续失败；重开重置 | FR-06、FR-10 |
| 回放/录制 | 录制→`Bytes`/`File` 回放逐样本一致；ByTime/ByStep；脚本激励；损坏版本/截断/超限/保留位/尾随字节 | FR-06/07、NFR-05 |
| 畸形输入与 fuzz | fuzz 目标 `replay_decode`、`config_kv_decode`、`doc_config`（feature `doc`）；CI 限时 smoke；随机位翻转不 panic/挂起/越界分配 | NFR-05 |
| 驱动 conformance | `fh_io-conformance` 对 Loopback 与示例驱动运行统一套件：trait 语义、能力一致性、错误模型、关闭幂等、Drop 释放、SafeState 不自动触发、tracing 字段契约；打开-关闭-重开计数归零；对象安全/`Send` 编译期断言 | FR-01/03/08、NFR-01/02/05/07 |
| tracing 契约与静态审计 | 捕获 Span/Event 名称/级别/字段；错误事件 100% 含 `fh.*`；`with_trace_context` 继承；扫描禁止 stdout/stderr/subscriber | FR-10、NFR-08 |
| 基准（release） | 回环抽象 ≤1 µs、批量摊薄、tracing 无 subscriber ≤1%、零分配断言 | NFR-03、NFR-08 |
| 文档/API | doctest、`api/fh_io.api` 快照、`cargo doc -D warnings`、文档版本交叉校验、录制器 Drop flush | NFR-01、M3 |
### 13.2 通用规则
- **测试随实现交付**；修复 bug 先写失败回归测试；禁止删除/放宽既有断言（除同步修订文档并说明理由）。
- **确定性**：禁用真实 `sleep` 与宽松时间断言；时间一律 `VirtualClock` + 显式 `advance_ns`；随机固定种子；测试不共享全局状态、不访问网络/本机硬件。
- **覆盖率目标**（NFR-05/NFR-07）：`src/` 核心模块行覆盖 ≥ 90%、分支覆盖 ≥ 80%（`cargo llvm-cov`，不计测试/示例/模板；CI 报告并记录于 `docs/COVERAGE.md`）；安全态/错误路径/上限边界必须覆盖。
- **CI 命令**（脚本随实现加入；当前骨架 CI 仅 fmt/clippy/test/doc）：
```bash
cargo fmt --all -- --check && cargo clippy --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --all-features --no-deps
cargo test --all-features && cargo test --no-default-features && cargo test --features doc
cargo +1.89.0 check --all-targets --all-features
cargo fuzz run replay_decode -- -max_total_time=60 && cargo bench --no-run   # 实现后
python3 scripts/check_tracing_baseline.py && python3 scripts/bench_gate.py  # 实现后
```
## 14. 需求追溯矩阵

| 需求 | 设计章节 | 验证方式 | 里程碑 |
|---|---|---|---|
| FR-01 通道模型 | §4.1–4.4、§5、§6 | 单元 + conformance（对象安全、读写/批量/close、扩展类型） | M0 |
| FR-02 能力描述 | §4.3、§6.1 | 能力兼容矩阵 + 表驱动不匹配用例 | M0 |
| FR-03 驱动 trait 与注册 | §3.4、§4.4、§6.1、§7 | 注册/重复注册/配置实例化（KV 与 `doc`）测试 | M0 |
| FR-04 统一错误模型 | §8.1、§8.3 | 错误码/字段测试、畸形输入不 panic、Display | M0 |
| FR-05 时间戳与确定性 | §4.2、§5.4、§6.3 | 虚拟时钟测试、同输入摘要一致（NFR-04） | M1 |
| FR-06 模拟后端 | §6.2–6.4 | 回环/虚拟/故障注入/回放一致性测试 | M0–M1 |
| FR-07 录制与激励 | §6.3–6.4 | 录制往返、脚本序列、格式容错 | M1 |
| FR-08 安全态辅助 | §4.4、§6.5、§12 | 显式调用测试 + 不自动触发断言 | M1 |
| FR-09 批量与性能 | §5.3、§10 | 批量正确性/摊薄基准、Bus 切片路径 | M1 |
| FR-10 tracing 追溯 | §9 | 契约测试、错误事件字段 100%、静态审计 | M0–M1 |
| NFR-01 接口稳定性 | §2.1、§4、§7、§15 | 对象安全编译断言、API 快照冻结、无核心改动扩展示例 | M0/M3 |
| NFR-02 模拟一致性 | §2.1、§4.3、§6 | conformance 对 sim 与示例驱动同套用例；仅改配置切换测试 | M0–M2 |
| NFR-03 开销 | §10 | 回环基准 ≤1 µs/次 + 批量摊薄 + bench gate | M1–M2 |
| NFR-04 确定性 | §5.4、§6、§10 | 固定脚本摘要 100 次一致 | M1 |
| NFR-05 可靠性 | §8、§12、§13 | 畸形输入/属性/fuzz、Drop 泄漏测试、零 panic 审计 | M0–M2 |
| NFR-06 平台 | §11 | Linux/Windows/macOS CI、MSRV 1.89、小端编译期检查 | M0–M3 |
| NFR-07 扩展性 | §3.4、§13 | 驱动模板 + 示例驱动 + conformance 外部 crate 验证 | M2 |
| NFR-08 tracing 基线 | §9、§10 | 无 subscriber ≤1% 基准门禁、字段契约测试、静态审计 | M0–M2 |
## 15. 开放问题与设计决策

| 议题（PRD §10） | 建议决策（v0.1 设计稿） | 状态 |
|---|---|---|
| 抽象过度/能力不足 | 最小 trait（Driver 3 方法、Channel 核心 5 方法 + 默认扩展）；能力描述 + `Custom` 逃生口；以 Loopback/Virtual/示例驱动 3 类实现验证 | 建议采纳 |
| 同步 vs 异步 | 核心同步 trait；上层在自身执行器包装异步；不引入 `async-trait`/`tokio` | 建议采纳（PRD 已裁决） |
| 模拟与真实偏差 / 驱动生态质量 | 同 trait/同能力校验；Virtual 故障注入；不保证真实时序；核心不捆绑驱动，模板 + conformance + 推荐清单 | 建议采纳 |
| 实时性与分配 | 标量零分配、无锁热路径、批量摊薄、Bus 切片；tracing 快速门控 | 建议采纳 |
| 回放格式版本 / `ByTime` 语义 | 64 字节头 + 版本号 `1`；保留位必须 0；超限/未知版本显式拒绝；解析完成前无副作用；无到期帧单帧 `Timeout`、批量 `Ok(0)` | 建议 M1 冻结 |
| SafeState 形态 | 独立对象安全 trait + `Channel::safe_state() -> Option<&mut dyn SafeState>`；不自动触发 | 建议 M1 冻结 |
| `fh_data` 依赖定位 / conformance 位置 | 辅助依赖（`default-features=false`）提供 `TraceContext`；`Doc` 由 `doc` feature 开启；`fh_rpc` 不进依赖；同仓 `conformance/` 独立可发布 crate，示例驱动 `publish=false` | 建议采纳（M0 复核） |
| 重复注册策略 | 默认拒绝（`InvalidArgument`）；提供显式 `replace`/`replace_arc` 返回旧驱动（已冻结） | 已实现（M0） |
| 驱动 panic 隔离 | 核心不捕获驱动 panic；conformance 以 `catch_unwind` 断言驱动不 panic；FFI 边界由驱动兜底 | 已实现（M2，conformance 覆盖） |
## 16. 变更记录

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.1 | 2026-12-18 | 初始设计稿：架构与模块布局、核心类型接口草案、模拟后端/回放格式、错误与资源上限、tracing 基线、测试与追溯矩阵、开放决策 |
| v0.1-impl | 2026-12-18 | 实现基线与冻结：确认 `replace`/`replace_arc`、回放 v1 头部/载荷细节与错误码、Virtual 故障计数与 `RAW_CODE_*`、`read_bus_into` 预检、vendored `fh_data 0.4.1`、`bench-support` 基准参考 feature；API 快照 `api/fh_io.api` 生成 |
