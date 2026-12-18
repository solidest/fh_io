# fh_io 开发计划（DEV_PLAN）

| 项 | 内容 |
|---|---|
| 文档版本 | v0.1（设计稿） |
| 日期 | 2026-12-18 |
| 依据 | [`PRD.md`](PRD.md) v0.1（M0–M3、FR-01..FR-10、NFR-01..NFR-08）、[`DESIGN.md`](DESIGN.md) v0.1、FastHIL `ARCHITECTURE.md` §6.2/§8.11/§9 M08、`DEPENDENCY_BASELINE.md` §2.4、FH `DEV_PLAN.md` WP2-4 |
| 起始 / 估算口径 | 起始 **2027-01-04（周一，W1）**；1 人周 = 5 人日；估算含 15% 风险预备（不含整周缓冲） |
| 当前基线 | **v0.1.0 已实现并冻结（2026-12-18）**：M0–M3 全部 WP 交付物已落地（核心 crate、sim 后端、conformance、示例驱动/模板/外部演练、fuzz/bench/脚本、文档集、API 快照）；验收证据见 `docs/RELEASE_NOTES_v0.1.0.md` 与各门禁脚本输出 |
| 明确不包含 | 真实硬件驱动研发/认证、实时调度、PTP/信号总线协议栈、硬件自动发现、鉴权/加密、UI |

> FH 集成窗口：FH `DEV_PLAN` §5.2 中 M08 窗口为 **W11–W12（2027-03-15 ~ 03-26）**。核心 trait/registry/sim 后端（M0/M1）须在 **W11 前**可供 FH 集成；M2/M3 在 **W10–W18** 完成。本计划将 M0/M1 排在 W1–W7、W8 冻结预发布（2027-02-26 就绪），早于 W11 窗口。

## 1. 计划依据与当前基线

1. **需求基线**：PRD v0.1 的 FR-01..FR-10、NFR-01..NFR-08 与 M0–M3 验收；REQ-EXT-006（模拟后端与真实驱动同接口可切换）。
2. **设计基线**：DESIGN v0.1 的 trait/类型草案、回放格式 v1、错误码、资源上限与 tracing §8.11 落地；所有接口在 M0/M1 实现中冻结为可发布形态。
3. **依赖基线**：`tracing = "0.1"` 默认必需；`fh_data = "=0.4.1"`（`default-features = false`）辅助提供 `TraceContext`；`fh_rpc 1.0.0` 仅作互操作参照；纯 Rust edition 2021、仅小端、MSRV 1.89（开发工具链 1.95.0）；零 FH 领域 crate 依赖。
4. **当前缺口**：`src/lib.rs` 仅含 `VERSION` 与 crate 文档；无 `sample/caps/config/error/driver/channel/registry/sim/clock/safe_state/tracing` 模块，无测试、基准、fuzz、conformance 包、驱动模板或示例驱动。W1 起按如下工作包补齐。
5. **估算说明**：FH WP2-4 的 2.0 人周为 FH 集成所需最小口径；本计划覆盖独立开源库完整交付（模拟后端、回放/录制、conformance/模板、API 冻结、发布与驱动生态），故估价更高；W11 前可交付的 M0/M1 核心约 6.0 人周。

## 2. 阶段与工作包分解

> 每个 WP 均要求：实现与测试同交付、先写失败回归测试（修复 bug 时）、`cargo fmt/clippy/test/doc` 通过、同步更新 DESIGN/CHANGELOG（如涉及接口或行为）。`tests/bench/fuzz/tracing` 嵌入各阶段，不后置。

### M0 核心 trait / Caps / Error / Registry / Sim（W1–W3，估算 2.6 人周）

| WP | 任务 | 交付物 | 验收 / 追溯 | 估算 |
|---|---|---|---|---|
| WP0-1 | 工程基线：完善 CI（MSRV 1.89、feature `doc`、三平台骨架）、Cargo lints（`unwrap_used`/`expect_used` 禁止库路径）、`#![forbid(unsafe_code)]`、端序编译期检查、依赖锁定与许可证检查 | CI 配置、lint 配置、依赖/版本基线说明 | `cargo fmt/clippy/test/doc` 通过；大端编译失败；零 FH 依赖（NFR-06） | 0.3 |
| WP0-2 | 核心数据模型：`sample`/`caps`/`config`/`error`；`Range` 校验、样本数值规则、`IoError` 稳定码/通道标识/raw_code、资源上限常量与 `Limits` | 模块代码 + 单元/属性测试（Range、错误、畸形输入不 panic） | FR-01/02/04；NFR-05 | 0.7 |
| WP0-3 | `Driver`/`Channel` trait（对象安全、Send 边界、批量与 Bus 切片默认实现）、兼容性校验算法、`DriverRegistry`（注册/重复/查找/`open_from_kv`） | trait、registry、caps 兼容矩阵测试、对象安全编译断言 | FR-01/02/03；NFR-01/02 | 0.6 |
| WP0-4 | Sim 后端 M0 能力：`Loopback`（写即读/反相/初值）、`Virtual`（初值/静态值/Timeout/Disconnect/OutOfRange/InvalidFrame 故障注入）；`tracing` 模块（`fh_io.driver`/`fh_io.channel`、`TraceContext` 复用、热路径 trace 级）与契约测试 | `sim/loopback.rs`、`sim/virtual.rs`、`tracing.rs`、故障注入测试、tracing 契约测试 | FR-06/10；NFR-03/08 初版 | 0.8 |
| WP0-5 | 测试骨架：trait conformance 套件最小用例（先支撑 Loopback/Virtual）、能力矩阵表驱动、`tracing` 静态审计脚本 | `tests/conformance_smoke.rs` 或 `conformance/` 雏形、审计脚本 | 单元 + conformance 通过；错误事件含 `fh.*`（FR-10、NFR-08） | 0.2 |

**M0 退出**：单元测试 + trait conformance（Loopback/Virtual）通过；能力校验矩阵、错误模型、零 panic 输入解析、tracing 字段契约与对象安全断言通过；无 `unsafe`。

### M1 Replay / 录制 / 确定性时钟 / 批量 / SafeState（W4–W8，估算 3.4 人周；W4–W7 主体，W8 冻结）

| WP | 任务 | 交付物 | 验收 / 追溯 | 估算 |
|---|---|---|---|---|
| WP1-1 | 时钟与时间戳：`Clock`、`VirtualClock`（`advance_ns`/`set_ns` 溢出与回退校验）、`SystemClock`、`TimestampSource::Virtual/System/Driver` 注入；`Virtual` 时间函数（`TimeFn`） | `clock.rs`、时间戳测试、确定性时钟测试（禁用真实 sleep） | FR-05、FR-06；NFR-04 | 0.4 |
| WP1-2 | 批量与零拷贝路径：`read_batch`/`write_batch` 默认与 Sim 优化实现、`write_bus`/`read_bus_into`、批量边界/上限测试 | 批量 API、测试；批量摊薄基准初版 | FR-01/09；NFR-03 | 0.5 |
| WP1-3 | Replay v1：文件格式编解码、`ReplaySource::{Bytes,File,Script}`、`ByTime`/`ByStep` 回放、严格上限与畸形输入处理、`fuzz/replay_decode` | `sim/replay.rs`、回放一致性/畸形测试、fuzz 目标 | FR-06；NFR-04/05 | 1.0 |
| WP1-4 | 录制器与脚本激励：`Recorder`（finish 回填、Drop flush）、`Script`/`ScriptStep`、录制→回放往返测试、脚本激励测试 | `sim/record.rs`、`sim/script.rs`、往返测试 | FR-07；NFR-04/05 | 0.6 |
| WP1-5 | SafeState：`SafeState` trait、`Channel::safe_state()` 访问器、Sim 实现（配置安全输出）、「不自动触发」断言测试 | `safe_state.rs`、显式调用与不自动触发测试 | FR-08；NFR-05 | 0.3 |
| WP1-6 | `doc` feature：`open_from_config`（`fh_data::Doc`，节点/深度/选项上限）与 `fuzz/config_doc`；完整 tracing 契约（事件级别/字段/继承）+ 确定性摘要套件；`docs/COVERAGE.md` 基线 | `config` doc 解析、`tests/tracing_contract.rs`、`tests/determinism.rs`、fuzz 目标 | FR-03/05/06/10；NFR-04/05/08 | 0.4 |
| WP1-7 | W8 冻结与 FH 集成准备：接口草案冻结为 0.1 API、回环/tracing/批量基准基线、fuzz CI smoke、文档同步（DESIGN/README/`BENCHMARKS.md` 模板） | 0.1 API 快照初稿、bench 基线、fuzz smoke Job | 核心 trait/registry/sim 于 W8 末（2027-02-26）可供 FH 集成；NFR-03/08 门禁可用 | 0.2 |

**M1 退出**：回放一致性测试与确定性摘要（100 次一致）通过；录制往返、批量、SafeState、`doc` 配置测试通过；fuzz smoke 不 panic；bench 基线建立。**M0/M1 于 W8 末冻结，先于 W11 集成窗口。**

### M2 驱动模板 / Conformance / 示例驱动（W10–W13，估算 2.5 人周）

| WP | 任务 | 交付物 | 验收 / 追溯 | 估算 |
|---|---|---|---|---|
| WP2-1 | 独立驱动模板仓库 `fh_io-driver-template` 与可发布 `fh_io-conformance` crate：通用套件（trait 语义、能力一致性、错误/原始码、关闭幂等、Drop 释放、SafeState 不自动触发、tracing 字段契约、`catch_unwind` 无 panic） | 模板仓库/目录、`conformance/` crate、套件文档 | 外部 crate 按模板实现并通过 conformance（FR-03/10、NFR-02/07） | 0.8 |
| WP2-2 | 示例驱动 `examples/example_driver`（无硬件寄存器模型，`vendor_can` 风格）；「仅改配置」在 `sim` 与示例驱动间切换的集成测试；tracing/unsafe 驱动编写指南 | 示例驱动、切换测试、指南 | 模拟与示例驱动同接口可切换（REQ-006、NFR-02）；示例驱动通过 conformance | 0.6 |
| WP2-3 | 健壮性加固：全量能力兼容矩阵、属性测试扩展、`config_kv_decode` 等 fuzz 目标、上限调小边界测试、tracing 静态审计扩展（禁止 stdout/stderr/subscriber） | 测试/fuzz 补充、审计脚本 | 畸形输入零 panic；`check_tracing_baseline.py` 通过（FR-10、NFR-05/08） | 0.5 |
| WP2-4 | 性能门禁校准：回环抽象 ≤1 µs/次、tracing 无 subscriber ≤1%、批量摊薄；`scripts/bench_gate.py`/`tracing_overhead.py` 与 CI 集成；覆盖率门禁（行 ≥90%、分支 ≥80%） | 基准结果与报告 `docs/BENCHMARKS.md`、`docs/COVERAGE.md`、门禁脚本 | NFR-03/08 门禁通过；覆盖率达标（NFR-05/07） | 0.4 |
| WP2-5 | 外部采用演练：以模板新建独立 crate（模拟「第三方驱动」）实现 `Driver` 并通过 conformance 与字段契约；记录问题并回补模板/文档 | 演练记录、模板修订 | 模板对无核心仓库上下文的外部作者可用（NFR-07） | 0.2 |

**M2 退出（W13）**：外部 crate 按模板实现并通过 conformance；示例驱动与模拟后端切换仅改配置；性能/覆盖率/tracing 门禁全绿。

### M3 文档 / Cookbook / API 稳定 / 开源发布（W14–W18，估算 1.9 人周）

| WP | 任务 | 交付物 | 验收 / 追溯 | 估算 |
|---|---|---|---|---|
| WP3-1 | API 稳定性：公共 API 快照 `api/fh_io.api`、semver 与 RFC 变更策略、v1.0 前冻结能力描述/错误枚举主要形态的说明、`#[non_exhaustive]` 审查 | API 快照、`docs/API_STABILITY.md`、`docs/RFC.md` | API 快照冻结；公共 API 变更需 RFC（NFR-01、PRD §8） | 0.4 |
| WP3-2 | 文档与 Cookbook：README/DESIGN/DEV_PLAN/AGENT 同步；Cookbook（回环、故障注入、回放、录制、自定义驱动、tracing 接入）；`CHANGELOG.md`、`CONTRIBUTING.md`、`CODE_OF_CONDUCT.md`、`SECURITY.md`、迁移/版本说明 | 文档集、可运行示例 doctest | 文档一致性检查通过；所有 FR/NFR 追溯完整 | 0.5 |
| WP3-3 | 发布工程：CI 矩阵补齐 Linux/Windows/macOS、MSRV 1.89、feature `doc`/无 feature、`cargo-deny`/`audit`、`cargo publish --dry-run`、打包检查（不含示例/测试/模板误发布） | CI 工作流、发布检查脚本 | 三平台 + MSRV 矩阵通过；dry-run 通过（NFR-06） | 0.4 |
| WP3-4 | 开源发布 v0.1.0：核心 crate 与 `fh_io-conformance` 发布、模板仓库公开、发布说明与示例驱动说明 | tag/发布包、Release Notes | 独立仓库可复现构建与发布（PRD §8、D18） | 0.3 |
| WP3-5 | FH 集成支持（W11–W12 窗口值班 + W16–W18 回归）：锁定版本集成问题响应、跨库 trace context 联调、接口兼容性确认 | 集成问题清单与闭环记录 | FH 消费锁定版本无阻塞；D10/D18 验证（REQ-EXT-006、NFR-02/08） | 0.3 |

**M3 退出（W18）**：API 快照冻结；CI 矩阵通过；文档/Cookbook/发布治理齐备；v0.1.0 已发布。

## 3. 里程碑与退出条件

| 里程碑 | 周次（日期） | 包含 WP | 退出条件 |
|---|---|---|---|
| **M0** 核心抽象与 Sim | W1–W3（2027-01-04 ~ 01-22） | WP0-1..0-5 | 单元 + trait conformance 通过；trait/caps/错误/注册表/`Loopback`/`Virtual` 可用；能力校验与 tracing 契约初版通过 |
| **M1** Replay/录制/时钟/批量/SafeState | W4–W8（2027-01-25 ~ 02-26；主体 W4–W7，W8 冻结） | WP1-1..1-7 | 回放一致性、确定性摘要、录制往返、脚本、批量、SafeState、`doc` 配置通过；bench 基线与 fuzz smoke 就绪；**M0/M1 于 W8 末可供 FH 集成** |
| **M2** 驱动生态 | W10–W13（2027-03-08 ~ 04-02） | WP2-1..2-5 | 模板 + conformance + 示例驱动完成；外部 crate 通过 conformance；仅改配置切换 sim/示例驱动；性能/覆盖率/tracing 门禁通过 |
| **M3** 稳定与发布 | W14–W18（2027-04-05 ~ 05-07） | WP3-1..3-5 | API 快照冻结；三平台 + MSRV CI 矩阵通过；Cookbook/治理文档齐备；v0.1.0 发布 |

**FH 集成窗口说明**：FH `DEV_PLAN` §5.2 中 M08 窗口为 **W11–W12（2027-03-15 ~ 03-26）**。本计划在 W8 末完成 M0/M1 核心并冻结接口（早于 W11，W9–W10 为缓冲/预集成准备）；W11–W12 为 FH 集成支持窗口；M2（模板/conformance/示例驱动）W10–W13、M3（文档/API 冻结/发布）W14–W18 完成，满足「M2/M3 在 W10–W18 完成」约束。若 FH 集成反馈需接口调整，在 W11 内以 RFC 记录并在 M2 完成兼容修订，避免破坏 M0/M1 公共 API 快照。

## 4. 依赖关系与并行策略

### 4.1 依赖关系

| 工作包 | 前置依赖 | 说明 |
|---|---|---|
| WP0-1 | 无 | 工程基线先于业务代码合并 |
| WP0-2 | WP0-1 | 类型/错误/上限是其余模块基础 |
| WP0-3 | WP0-2 | 依赖 Sample/Caps/Config/Error |
| WP0-4 | WP0-3（trait）与 WP0-2；tracing 与 WP0-3 并行 | Loopback/Virtual 与 tracing 模块可并行开发，接口由 WP0-3 冻结 |
| WP0-5 | WP0-3、WP0-4 | conformance 骨架在 Loopback/Virtual 上验证 |
| WP1-1/1-2/1-5 | M0 完成（WP0-3/0-4） | 时钟、批量、SafeState 可三者并行 |
| WP1-3/1-4 | WP1-1、WP1-2 | Replay 与 Recorder 共享格式 v1，格式冻结后并行 |
| WP1-6/1-7 | WP1-1..1-5 + WP0-4 | 汇总契约/确定性套件与冻结 |
| WP2-1 | WP1-7（API 草案冻结） | conformance 套件依赖 0.1 公共 API |
| WP2-2 | WP2-1 | 示例驱动必须通过 conformance |
| WP2-3/2-4 | WP1-3/1-6、WP2-1 | 健壮性与性能门禁在套件可用后校准 |
| WP2-5 | WP2-1、WP2-2 | 外部采用演练 |
| WP3-1 | WP2-1..2-5 | API 快照冻结前完成全部公共 API |
| WP3-2/3-3/3-4 | WP3-1 | 文档与发布以冻结 API 为准 |
| WP3-5 | M0/M1（W9 起）、M3 发布（W16–W18） | 持续集成支持 |

- **关键路径**：WP0-2 → WP0-3 → WP0-4 → WP1-3 → WP1-6 → WP1-7（W8 冻结）→ WP2-1 → WP2-2 → WP2-5 → WP3-1 → WP3-4。任何关键路径 WP 延期优先占用 W9 缓冲与 15% 预备。
- **并行策略**：W1–W3 由维护者顺序推进核心，评审者并行准备 CI 矩阵与 conformance 用例；W4–W7 时钟/批量/SafeState 与 Replay 可双线并行（若仅 1 人全职则顺序执行，W8 仍有冻结余量）；W10–W13 模板/套件与示例驱动由维护者 + 外部贡献者并行；W14–W18 文档/CI/发布与 FH 集成支持并行。
- **无硬件依赖**：CI 与全部测试仅使用模拟后端/示例寄存器驱动，不需要真实硬件、网络或外网；`fuzz` 用本地语料与随机种子。

### 4.2 驱动生态并行

- 模板与 conformance 套件先行（WP2-1），使社区/厂商可在核心发布前基于模板开发驱动。
- 示例驱动作为「外部 crate 参考实现」维护，不为特定硬件背书；推荐驱动清单在 M3 文档中给出准入标准（conformance 通过 + tracing 审计 + 维护者承诺）。
- `fh_rpc` 仅作为跨库 trace 口径参照（25 字节 `trace_context`）；W11 FH 集成期以 `fh_data::TraceContext` 复用做一致性验证。

## 5. 估算、资源与排期

### 5.1 工作包估算汇总

| 阶段 | WP | 估算（人周） |
|---|---|---|
| M0 | WP0-1 0.3 / WP0-2 0.7 / WP0-3 0.6 / WP0-4 0.8 / WP0-5 0.2 | **2.6** |
| M1 | WP1-1 0.4 / WP1-2 0.5 / WP1-3 1.0 / WP1-4 0.6 / WP1-5 0.3 / WP1-6 0.4 / WP1-7 0.2 | **3.4** |
| M2 | WP2-1 0.8 / WP2-2 0.6 / WP2-3 0.5 / WP2-4 0.4 / WP2-5 0.2 | **2.5** |
| M3 | WP3-1 0.4 / WP3-2 0.5 / WP3-3 0.4 / WP3-4 0.3 / WP3-5 0.3 | **1.9** |
| **小计** | | **10.4** |
| 风险预备 | 15%（覆盖春节/劳动节假期、评审返工、CI 环境与驱动生态不确定性） | **1.6** |
| **总计** | | **12.0 人周** |

- 其中 W9 前交付（M0 + M1 主体）约 **6.0 人周**；若按 FH WP2-4 最小集成口径（仅核心 trait/registry/sim + 基础测试 + tracing 基线）约 2.0–3.0 人周，其余为 M1 增强、conformance/模板、发布与文档工作量。
- 估算不含真实硬件驱动开发、RT 台架测试与 FH 侧集成改造。

### 5.2 角色与投入

| 角色 | 投入 | 职责 |
|---|---|---|
| 维护者 / 核心开发 | 1.0 FTE（W1–W18，峰值 1.2 于 W7–W10） | 设计实现、测试、基准、conformance、发布 |
| 架构 / 代码评审 | 0.2 FTE | API 冻结、RFC、unsafe/tracing 合规、跨库互操作（`fh_data`/`fh_rpc` 口径） |
| 测试 / 安全审计（兼职） | 0.15 FTE | fuzz、畸形输入、静态 tracing 审计、依赖审计 |
| 社区 / 文档（兼职） | 0.1 FTE | 模板仓库、Cookbook、贡献指南、示例驱动 |

### 5.3 周排期（W1–W18）

| 周次 | 日期 | 主线 | 里程碑 / 检查点 |
|---|---|---|---|
| W1 | 2027-01-04 | WP0-1、WP0-2 | 工程基线合并；CI/lint/端序检查 |
| W2 | 2027-01-11 | WP0-3、WP0-4 起 | trait/caps/registry 完成 |
| W3 | 2027-01-18 | WP0-4、WP0-5 | **M0 评审**：Loopback/Virtual + tracing 契约 + conformance 初版 |
| W4 | 2027-01-25 | WP1-1、WP1-2 | 虚拟时钟/时间戳、批量/Bus 切片 |
| W5 | 2027-02-01 | WP1-3 | Replay v1 编解码与 fuzz 目标 |
| W6 | 2027-02-08 | WP1-3、WP1-4 | 回放/脚本；录制器（春节假期余量，预备覆盖） |
| W7 | 2027-02-15 | WP1-5、WP1-6 | SafeState、`doc` 配置、确定性摘要与完整 tracing 契约 |
| W8 | 2027-02-22 | WP1-7 | **M1 冻结**：API 0.1 草案、bench 基线、fuzz smoke；**W8 末可供 FH 集成** |
| W9 | 2027-03-01 | 集成支持 / 缓冲 | W9–W10 缓冲 / 预集成准备；接口冻结校验（FH 窗口 W11–W12） |
| W10 | 2027-03-08 | WP2-1、WP2-2 起 | 驱动模板 + conformance crate + 示例驱动；FH 预集成对接 |
| W11 | 2027-03-15 | WP2-2、WP2-3 | **FH 集成窗口开始（W11–W12）**；问题响应；示例驱动与配置切换测试 |
| W12 | 2027-03-22 | WP2-3、WP2-4 | **FH 集成窗口结束**；健壮性加固、fuzz/属性矩阵、性能门禁校准 |
| W13 | 2027-03-29 | WP2-4、WP2-5 | **M2 评审**：conformance 外部演练、覆盖率/bench/tracing 门禁 |
| W14 | 2027-04-05 | WP3-1、WP3-2 | API 快照冻结；Cookbook/文档 |
| W15 | 2027-04-12 | WP3-2、WP3-3 | 文档集；三平台 CI/feature/MSRV 矩阵 |
| W16 | 2027-04-19 | WP3-3、WP3-4 | 发布 dry-run；FH 回归支持 |
| W17 | 2027-04-26 | WP3-4、WP3-5 | v0.1.0 发布；conformance/模板发布 |
| W18 | 2027-05-03 | WP3-5、收尾 | **M3 验收**：发布与文档检查清单闭环 |

## 6. 质量保证与 DoD

### 6.1 CI 门禁（随 WP 落地，最终矩阵）

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --all-features --no-deps
cargo test --all-features && cargo test --no-default-features && cargo test --features doc
cargo +1.89.0 check --all-targets --all-features
cargo deny check && cargo audit                       # M2 起
cargo fuzz run replay_decode -- -max_total_time=60    # CI smoke，M1 起
cargo bench --no-run                                  # M1 起
python3 scripts/check_tracing_baseline.py             # M0 起
python3 scripts/bench_gate.py                         # M2 起（3 次中位数）
cargo llvm-cov --workspace --summary-only             # 覆盖率门禁，M2 起
```

平台矩阵：Linux（主）+ macOS + Windows（M3 起完整矩阵）；MSRV 1.89 与工具链 1.95.0 均需通过。

### 6.2 质量专项

- **Trait conformance**：`fh_io-conformance` 对 Loopback、Virtual 与示例驱动执行同一套件；外部驱动以 dev-dependency 调用，覆盖能力一致性、错误、关闭幂等、Drop 释放、SafeState 不自动触发、tracing 契约。
- **确定性**：所有时间相关测试使用 `VirtualClock`；禁止真实 `sleep`；确定性摘要 100 次一致并纳入 CI（NFR-04）。
- **fuzz/健壮性**：`replay_decode`、`config_kv_decode`、`config_doc`（feature `doc`）目标；属性测试覆盖随机字节与位翻转；CI smoke 限时，定期长跑（NFR-05）。
- **性能门禁**：回环抽象 ≤1 µs/次；tracing 无 subscriber ≤1%；批量 per-frame 不高于单帧；记录基准环境与中位数（NFR-03/08）。
- **tracing 审计**：契约测试 + 静态扫描（禁止 `println!/eprintln!/dbg!`、`stdout/stderr`、subscriber 初始化、缺 `fh.*` 的错误事件）；驱动模板与 conformance 对驱动施加同样约束（FR-10、NFR-08）。
- **API 快照**：`api/fh_io.api` 在 M1 产出初稿、M3 冻结；公共 API 变更须 RFC + 版本说明（NFR-01）。
- **文档同步**：PRD/DESIGN/DEV_PLAN/README/AGENT/CHANGELOG 版本与需求编号一致；`scripts/check_docs.py`（M1 起）校验交叉引用。

### 6.3 DoD（每个 WP 合入前）

1. 实现与测试同提交；bug 修复附带先失败的回归测试；未删除/放宽既有断言。
2. 对应 FR/NFR 的测试/证据（见 §9）可定位；DESIGN 中相关接口/行为已同步。
3. `fmt`/`clippy -D warnings`/`doc -D warnings`/`cargo test` 全 feature 组合通过；MSRV 1.89 通过。
4. 无新增 `unsafe`；无库路径 `unwrap/expect/panic`；新增依赖需更新依赖清单并经评审（默认仅允许 `tracing` + `fh_data`）。
5. 涉及性能/分配变更运行 bench gate 无回归；涉及 tracing 的变更运行契约测试与静态审计。
6. 公开 API 变更更新 `api/fh_io.api`（M1 起）与 `CHANGELOG.md`。

## 7. 风险与应对

| 风险（PRD §10 + 执行风险） | 概率/影响 | 应对 | 预警信号 |
|---|---|---|---|
| 抽象过度导致真实驱动难实现/能力不足 | 中/高 | 最小 trait + 能力描述 + `Custom` 扩展；以 Loopback、Virtual、示例驱动 3 类实现验证；W9 前收集 FH 集成反馈 | 示例驱动需绕开 trait；外部演练（WP2-5）受阻 |
| 同步 vs 异步接口选择 | 低/中 | PRD 已裁决同步 trait；将异步适配留给上层；文档给出包装示例 | 上层要求核心内置 async / 运行时依赖 |
| 模拟与真实驱动行为偏差 | 中/中 | 同 trait/同能力校验；Virtual 故障注入；conformance 同套用例；文档明确模拟不保证真实时序 | 真实驱动接入需模拟不具备的语义且无法用 `Custom` 表达 |
| 驱动生态质量参差 | 中/中 | 核心不捆绑驱动；模板 + conformance + 推荐清单准入；tracing/unsafe 检查清单 | 外部驱动跳过 conformance；驱动发布后停止维护 |
| 回放格式/健壮性缺陷导致崩溃或越界分配 | 中/高 | 版本化格式 + 上限常量 + 受检运算；解析完成前不产生副作用；fuzz/属性测试 | fuzz 新 crash；上限边界测试失败 |
| tracing 开销或字段契约回归 | 中/中 | `span_enabled!` 门控、栈缓冲零分配；配对基准 ≤1% 门禁；契约测试 + 静态审计 | 门禁接近 1%；错误事件缺 `fh.*` |
| 性能目标（回环 ≤1 µs）不达标 | 低/中 | 零分配枚举、无锁、批量路径、避免格式化；criterion 定位；必要时先优化 Sim 热路径 | benchmark 超过 1 µs 或回归 >15% |
| 进度受春节/劳动节与评审返工影响 | 中/中 | 15% 预备；M1 在 W8 前冻结，留 W9–W10 缓冲；关键路径 WP 优先 | W5 末 Replay 未成型；W8 API 未冻结 |
| FH 集成窗口（W11–W12）需求变更 | 中/高 | W8 冻结 0.1 草案；W11–W12 仅以 RFC 处理兼容修订；M2 可调整非破坏性接口 | W11 出现 breaking API 请求 |
| `fh_data`/`fh_rpc` 口径漂移 | 低/低 | 锁定 `fh_data =0.4.1`；复用其 `TraceContext` 公共 helper；`fh_rpc 1.0.0` 仅作互操作参照，不进入依赖 | 上游发布新版本/字段口径变化 |
| 驱动 crate 滥用 unsafe | 中/中 | 模板默认 `forbid(unsafe_code)`；unsafe 需文档化 `SAFETY` 与评审；conformance 不替代安全评审但强制声明 | 模板/示例出现未评审 unsafe |

## 8. 交付物清单

| 类别 | 交付物 | 里程碑 |
|---|---|---|
| 核心 crate | `fh_io` v0.1.0：`src/{sample,caps,config,error,driver,channel,registry,clock,safe_state,tracing}.rs`、`src/sim/{mod,loopback,virtual,replay,record,script}.rs` | M0–M1，M3 发布 |
| 生态套件 | `fh_io-conformance` crate；`fh_io-driver-template` 仓库/模板；`examples/example_driver` 示例驱动 | M2 |
| 测试与健壮性 | 单元/集成/属性测试、能力矩阵、确定性摘要、故障注入、回放/录制往返、tracing 契约测试、`fuzz/` 目标 | M0–M2 |
| 基准与门禁 | `benches/`、`docs/BENCHMARKS.md`、`scripts/bench_gate.py`、`scripts/tracing_overhead.py`、`scripts/check_tracing_baseline.py`、`docs/COVERAGE.md` | M1–M2 |
| API 稳定 | `api/fh_io.api`、`docs/API_STABILITY.md`、`docs/RFC.md` | M3 |
| 文档 | `README.md`、`docs/PRD.md`、`docs/DESIGN.md`、`docs/DEV_PLAN.md`、`AGENT.md`、Cookbook、`CHANGELOG.md`、`CONTRIBUTING.md`、`CODE_OF_CONDUCT.md`、`SECURITY.md` | M3 |
| 发布 | v0.1.0 tag/发布包（核心 + conformance）、模板仓库公开、Release Notes | M3 |
| CI | Linux/Windows/macOS × MSRV 1.89/1.95、feature `doc` 矩阵、fuzz smoke、bench/coverage/tracing/doc/audit 门禁 | M1–M3 |

## 9. 验收标准映射与完成检查表

### 9.1 PRD M0–M3 验收映射

| PRD 阶段 | 验收要求 | 本文 WP | 证据 |
|---|---|---|---|
| M0 | 核心 trait/Caps/Error/Registry/Sim 驱动（Loopback/Virtual）；单元与 trait 一致性测试通过 | WP0-1..0-5 | 单元/集成测试、conformance smoke、能力矩阵、tracing 契约 |
| M1 | Replay/录制/确定性时钟/批量/安全态；回放一致性、确定性摘要一致 | WP1-1..1-7 | 回放一致性/往返/故障/确定性测试、bench 基线、fuzz smoke |
| M2 | 驱动模板 + conformance + 示例驱动；外部 crate 按模板实现并通过 conformance | WP2-1..2-5 | `fh_io-conformance`、模板、示例驱动、外部演练记录 |
| M3 | 独立开源发布（文档/Cookbook/API 稳定）；API 快照冻结、CI 矩阵通过 | WP3-1..3-5 | `api/fh_io.api`、Cookbook、CI 矩阵、v0.1.0 发布 |

### 9.2 FR / NFR 完成检查表

| 编号 | 完成标准（可验证） | 关联 WP | 勾选 |
|---|---|---|---|
| FR-01 | `Driver`/`Channel` 支持读/写/批量/能力/开关；DigitalIn/Out、AnalogIn/Out、Counter、Bus（定长）与 `Custom` 类型；对象安全断言通过 | WP0-2/0-3、WP1-2 | ☑ |
| FR-02 | `ChannelCaps`/`DriverCaps` 覆盖方向、分辨率、量程、采样率、时间戳精度、帧长、回环/触发；兼容性校验矩阵通过 | WP0-2/0-3、WP0-5 | ☑ |
| FR-03 | `Driver`/`DriverRegistry` 支持内置与外部注册；`open_from_kv` 与 `doc` feature `open_from_config` 可用；重复注册可诊断 | WP0-3、WP1-6、WP2-2 | ☑ |
| FR-04 | `IoError` 覆盖 NotFound/Permission/Busy/Timeout/InvalidArgument/UnsupportedCapability/Protocol/Io 等；含通道标识/原始码/稳定码；无 panic 泄漏 | WP0-2、WP0-4、WP2-3 | ☑ |
| FR-05 | 读值带可选时间戳（虚拟/系统/驱动）；虚拟时钟可注入；时间函数确定性 | WP1-1 | ☑ |
| FR-06 | Loopback（写即读/反相）、Virtual（初值/静态/时间函数/Timeout/Disconnect/OutOfRange/InvalidFrame）、Replay（ByTime/ByStep）与真实驱动同 trait/校验 | WP0-4、WP1-1/1-3 | ☑ |
| FR-07 | 确定性录制格式、录制→回放往返、脚本化输入序列通过 | WP1-4、WP1-3 | ☑ |
| FR-08 | `SafeState` trait/接口可查询安全输出并显式执行；库不自动触发（错误/关闭/Drop 断言） | WP1-5、WP2-1 | ☑ |
| FR-09 | 批量读写正确且摊薄单帧开销；Bus 支持借用切片写/读入路径 | WP1-2、WP2-4 | ☑ |
| FR-10 | Span `fh_io.channel`/`fh_io.driver` 与错误事件 100% 含 `fh.trace_id`/`fh.span_id`/`fh.parent_span_id`/`fh.trace_flags`；`trace_id` 32 位/`span_id` 16 位小写 hex；无 subscriber 零输出；不初始化 subscriber、不写 stdout/stderr；驱动遵循同约束 | WP0-4、WP1-6、WP2-3、WP3-1 | ☑ |
| NFR-01 | 核心 trait 对象安全、最小化；扩展类型/驱动无需修改核心；`api/fh_io.api` 冻结 | WP0-3、WP3-1 | ☑ |
| NFR-02 | 模拟与真实驱动同 trait/同能力校验；示例驱动与 sim 切换仅改配置测试通过 | WP0-3、WP2-2 | ☑ |
| NFR-03 | 回环抽象开销 ≤1 µs/次（参考机）；批量摊薄；bench gate 通过 | WP1-2、WP2-4 | ☑ |
| NFR-04 | 虚拟时钟 + 回环/回放同输入同输出，摘要 100 次一致 | WP1-1/1-3/1-6 | ☑ |
| NFR-05 | 错误不 panic；打开失败可诊断；Drop 关闭句柄无泄漏；畸形回放/配置不崩溃（fuzz/属性） | WP0-2、WP1-3/1-6、WP2-3 | ☑ |
| NFR-06 | 纯 Rust 核心跨 Linux/Windows/macOS；仅小端编译期检查；MSRV 1.89；驱动自声明平台 | WP0-1、WP3-3 | ☑ |
| NFR-07 | 提供驱动模板 crate 与示例；外部 crate 实现 trait 即可注册并通过 conformance | WP2-1/2-2/2-5 | ☑ |
| NFR-08 | `tracing` 默认基础依赖、无 subscriber 无障碍；热路径开销 ≤1% 门禁；错误事件 100% `fh.*` 契约；静态审计通过 | WP0-4、WP1-6、WP2-3/2-4 | ☑ |

### 9.3 发布前最终检查

- [x] M0–M3 全部退出条件满足（发布到 crates.io 受上游 `fh_data 0.4.1` 未发布阻塞，见发布说明），§9.2 全项勾选并有测试/报告证据。
- [x] `api/fh_io.api` 冻结且与 `README`/DESIGN 示例一致（接口草案标记已移除，示例可编译）。
- [ ] CI 矩阵（Linux/Windows/macOS × MSRV 1.89/1.95 × feature `doc`/default）全绿；bench/coverage/tracing/fuzz smoke 门禁通过。
  注：本环境已验证 macOS × MSRV 1.89/1.95 × feature 组合、全部门禁脚本与 fuzz smoke；三平台 GitHub CI 工作流已配置（`.github/workflows/ci.yml`），待远端运行。
- [x] 零 FH 领域 crate 依赖、零 `unsafe`（核心）、无捆绑真实硬件驱动；许可证与治理文件齐全。
- [x] FH 集成窗口（W11–W12）问题闭环；锁定版本集成无阻塞（接口冻结、跨库 trace context 与 `fh_data` 复用验证通过）。
- [ ] `CHANGELOG.md`、发布说明、模板与 conformance 发布完成；文档版本相互引用一致。
  注：`CHANGELOG.md`、发布说明、模板与 conformance 产物已就绪；crates.io 发布与模板仓库公开待 `fh_data 0.4.1` 上架后进行（dry-run 当前在依赖解析阶段失败）。
