# AGENT.md

本文件约束在本仓库工作的 AI Agent 与人类贡献者。`fh_io` 是 FastHIL M08 的独立开源硬件通道抽象与模拟后端库。

| 项 | 内容 |
|---|---|
| 文档版本 | v0.1 |
| 日期 | 2026-12-18 |
| 当前状态 | **v0.1.0 已实现并冻结**：核心 crate、模拟后端、conformance、示例驱动/模板、fuzz/bench/脚本/文档与 API 快照均已完成；门禁结果见 `docs/RELEASE_NOTES_v0.1.0.md` |
| 产品边界 | 纯 Rust（edition 2021，MSRV 1.89，仅小端，MIT OR Apache-2.0）核心（trait + 模拟后端）+ 外部驱动生态；**不捆绑真实硬件驱动** |

## 1. 权威文档与同步规则

| 文档 | 角色 | 规则 |
|---|---|---|
| [`docs/PRD.md`](docs/PRD.md) (v0.1) | 需求基线：FR-01..FR-10、NFR-01..NFR-08、M0–M3 | 需求变更先改 PRD 并经评审；编号不得复用 |
| [`docs/DESIGN.md`](docs/DESIGN.md) (v0.1) | 技术设计基线：类型/trait、模拟后端、回放格式、错误/上限、tracing、追溯矩阵 | 实现必须与 DESIGN 一致；偏离先改 DESIGN 再改代码 |
| [`docs/DEV_PLAN.md`](docs/DEV_PLAN.md) (v0.1) | 阶段/WP、排期、门禁与验收映射 | 新增范围须映射到 WP 与 FR/NFR |
| [`README.md`](README.md) | 用户入口：状态、特性、边界、接口草案 | 状态/接口变化同步更新；不得声称未实现的特性或未测数字 |
| `CHANGELOG.md`（实现后建立并持续更新） | 版本与行为变更记录 | 任何用户可见变更须记录；不足时先建条目 |

- **文档一致性**：PRD/DESIGN/DEV_PLAN/README/AGENT 的版本与 FR/NFR 编号须一致；文档脚本（`scripts/check_docs.py`，实现后加入）纳入 CI。
- **实现前先读**：动手前先读 DESIGN 对应章节与 PRD 追溯矩阵，不自创与设计冲突的公共 API、错误码或回放线格式。
- **状态诚实**：骨架阶段的所有 Rust 片段标注「接口草案（待实现）」；基准数字仅引用 PRD 目标，实现并实测前不得写入测量结论。

## 2. 仓库边界（不可越线）

1. **零 FH 领域依赖**：禁止依赖 `fh_spec`、`fh_sdk`、`fh_fault`、`fh_control`、`fh_exec`、`fh_mock` 等 FH crate，也不得反向把 `fh_io` 业务逻辑塞入核心。
2. **不捆绑真实硬件驱动**：核心 `src/` 仅含 trait、能力/错误、注册表、模拟后端（Loopback/Virtual/Replay/录制/脚本）、时钟、安全态与 tracing；真实驱动只允许存在于独立 crate/示例目录（`examples/` 下的示例驱动 `publish = false`）。
3. **无网络/云/外设访问**：库与测试不得访问网络、云服务、真实设备或依赖本机环境变量；模拟与测试完全本地、确定性。
4. **依赖白名单**：
   - 运行依赖仅允许：`tracing = "0.1"`（必需）、`fh_data = "=0.4.1"`（`default-features = false`，仅 `TraceContext`/`doc` 辅助，vendored 于 `vendor/fh_data`）。
   - 测试/基准/模糊测试允许 dev-dependencies：`tracing-subscriber`（仅测试捕获）、`criterion`、`proptest`、fuzz 工具；**不得**进入正常依赖。
   - 禁止 `tracing-subscriber`/exporter、日志框架、`tokio`、`serde`、`unsafe` FFI 库进入核心依赖；新增依赖须走 RFC/评审并更新 DESIGN §3.3。
   - `bench-support` 为非默认 feature，仅提供关闭 tracing 门控的参考通道用于配对基准；不得改变默认 tracing 基线或成为默认 feature。
5. **不做**：实时调度、信号总线、硬件自动发现、设备树、配置 UI、鉴权/加密、`no_std`、异步核心 trait。

## 3. 工作流程

1. **读设计与需求**：确认目标 WP、FR/NFR、DESIGN 章节与验收方式；接口或行为不清时先补/改 DESIGN。
2. **失败测试先行**：新功能先写测试（单元/契约/集成）；修复 bug 先写可复现失败的回归测试，再修复使其通过。禁止先改实现再补测试。
3. **最小改动**：只改达成目标所需代码；不顺手重构无关模块、不改公共 API 未列入设计的内容、不放宽既有测试/断言。
4. **保持热路径性质**：读写标量不引入堆分配、锁、格式化字符串或高于 `trace` 级的事件；错误路径使用 `#[cold]`。
5. **跑门禁**：提交前执行 §10 检查清单；新增 feature 组合/平台相关改动需在对应组合下验证。
6. **同步文档**：公共 API/行为/格式/上限变化同步更新 DESIGN、README（若用户可见）、`CHANGELOG`（实现后）与 `api/fh_io.api`（M1 起）；PRD 变更需评审。
7. **报告证据**：交付说明列出执行的命令与结果；未执行的检查明确标注，不臆测通过。

### 3.1 完成定义（DoD）

- 代码与测试同提交；对应 FR/NFR 的验证用例可定位；未删除/放宽既有断言。
- `fmt`、`clippy -D warnings`、`doc -D warnings`、全 feature 测试矩阵与 MSRV 1.89 检查通过。
- 新增/变更公共项已写入 DESIGN 与 API 快照（M1 起）；行为变化已记入 `CHANGELOG.md`。
- 涉及性能、分配或 tracing 的改动附带基准/契约/审计结果；未达标项有书面说明与后续 WP。
- 无新增 `unsafe`、无库路径 panic 写法、无越界依赖；外部驱动相关改动通过 conformance。

### 3.2 典型任务阅读顺序

1. 新功能/修 bug：`docs/PRD.md` 对应 FR/NFR → `docs/DESIGN.md` 相关章节与 §14 追溯矩阵 → `docs/DEV_PLAN.md` 对应 WP → 本文件 §4–§8。
2. 新增驱动：`docs/DESIGN.md` §3.4/§4/§9.4 → 驱动模板（M2 交付）→ conformance 套件。
3. 发布/API 变更：`docs/DESIGN.md` §15 → `docs/DEV_PLAN.md` §9 → API 快照与 `CHANGELOG.md`。

## 4. 强制测试清单（不得删减或弱化）

| 测试项 | 要求 | 追溯 |
|---|---|---|
| 能力兼容矩阵 | 6 类内置类型 × 方向 × 范围/分辨率/采样率/帧长/时间戳/回环/触发 × 通过/拒绝；表驱动断言 `UnsupportedCapability` 字段 | FR-02、NFR-02 |
| 模拟确定性 | 固定 `VirtualClock` 脚本在 Loopback/Virtual/Replay 上确定性摘要 100 次一致（跨进程/小端一致） | FR-05、NFR-04 |
| 故障注入 | 每种 Fault 的触发序号、前序正常、触发后错误类型/`raw_code`/错误事件；Disconnect 持续失败；重开重置 | FR-06、FR-10 |
| 回放/录制往返 | 录制 → `ReplaySource::Bytes`/`File` 回放逐样本一致；ByTime/ByStep；脚本激励；格式错误用例（版本/截断/超限/保留位/尾随字节） | FR-06/07、NFR-05 |
| 畸形输入/fuzz | `replay_decode`、`config_kv_decode`、`config_doc` 目标；随机字节/位翻转不得 panic/挂起/越界分配；上限调小边界用例 | NFR-05 |
| 驱动 conformance | `fh_io-conformance` 对 Loopback、Virtual、示例驱动及外部驱动运行统一套件（trait 语义、能力、错误、关闭幂等、Drop 释放、SafeState 不自动触发、tracing 契约） | FR-03/08、NFR-02/07 |
| 确定性时钟 | 所有时间相关测试用 `VirtualClock` + 显式 `advance_ns`；**禁止真实 `sleep`** 与宽松时间断言；随机固定种子 | FR-05、NFR-04 |
| 生命周期/泄漏 | 打开-关闭-重开计数归零；Drop 清理；录制器 Drop flush；对象安全/`Send` 编译期断言 | FR-01、NFR-01/05 |
| 基准门禁 | 回环抽象 ≤1 µs/次；批量摊薄；tracing 无 subscriber ≤1%；无 subscriber 热路径零分配（计数分配器） | NFR-03/08 |
| tracing 契约 | 捕获 `fh_io.channel`/`fh_io.driver` 名称/级别/字段；错误事件 100% 含 `fh.*`；`with_trace_context` 继承；无 subscriber 无输出；静态审计禁止 stdout/stderr/subscriber | FR-10、NFR-08 |
| 安全态 | 显式调用生效；故障/关闭/Drop 前后写值不变（不自动触发）；重复调用幂等；关闭后返回 `Closed` | FR-08 |

- **不可弱化**：不得删除、跳过（`#[ignore]` 须注明原因与待办）或放宽断言来让 CI 变绿；如确需调整，先修订文档并说明理由。
- **耗时断言**只在基准/门禁中进行，不放入普通单元测试（确定性分配计数除外）。
- 外部驱动作者须在自身 crate 的 `tests/` 中 dev-dependency 引入 `fh_io-conformance` 并运行套件。

## 5. 健壮性规则（零 panic 输入）

1. **输入解析零 panic**：配置（键值/`Doc`）、回放文件、脚本、样本字节流全部以受检切片、`checked_add`/`checked_mul`/`saturating_*`、`try_into` 处理；先校验长度与上限再分配/遍历；拒绝截断、溢出、未知版本、非零保留位、尾随字节。
2. **有界资源**：严格使用 DESIGN §8.2 上限（`MAX_FRAME_LEN=4096`、`MAX_BATCH_ITEMS=4096`、`MAX_CONFIG_*`、`MAX_REPLAY_BYTES=64 MiB`、`MAX_REPLAY_RECORDS=1_000_000` 等）；解析完成前不产生部分生效状态（不创建半初始化通道）。
3. **禁止库路径 `unwrap`/`expect`**：库代码不得使用 `unwrap()`/`expect()`/`panic!`/`unreachable!`/`todo!`/`unimplemented!`/`todo!()` 与可能越界索引；不变量失败返回 `IoError`/`Internal`。Cargo lints 禁止 `unwrap_used`/`expect_used`；测试模块可显式 `#[allow]`，但不得用其掩盖畸形输入用例。
4. **RAII 与 Drop**：模拟通道/录制器/驱动句柄在 `Drop` 中释放资源；`close()` 幂等；Drop 不 panic、不调用用户回调、不自动触发 `SafeState`、不写 stdout/stderr。
5. **结构化错误**：统一返回 `IoError`（稳定 `ErrorCode` + `ErrorKind` + 通道标识 + `operation` + 可选 `raw_code`/`detail`）；错误文本仅冷路径构造；`Display` 不 panic。
6. **数值校验**：`Range` 拒绝 NaN/Inf/倒置；Analog 样本必须有限且在量程内；虚拟时钟推进使用 `checked_add`，禁止回退。
7. **外部驱动 panic**：核心不为驱动调用增加 `catch_unwind`；conformance 用 `catch_unwind` 断言驱动对畸形输入不 panic，驱动负责自身边界兜底。

## 6. unsafe 与依赖策略

- **核心**：`#![forbid(unsafe_code)]`；测试代码同样禁止（除经评审的基准辅助）。模拟后端与抽象层必须是安全 Rust。
- **外部驱动**：FFI/MMIO 的 `unsafe` 必须最小化到最小块、逐块 `// SAFETY:` 说明前置条件与不变量、封装为安全 API、覆盖错误/边界测试；模板默认 `forbid(unsafe_code)`，解除须在驱动 README 记录理由与评审。
- **依赖变更**：仅白名单依赖允许；升级/新增须说明理由、许可证（MIT/Apache-2.0 兼容）、MSRV 与安全审计结果，并同步 DESIGN §3.3 与依赖清单。禁止引入网络/异步运行时/日志框架。
- **feature 变更**：`doc` 为唯一既有可选 feature；新增 feature 须非默认、不改变默认 tracing 基线、不引入新运行依赖（或经 RFC）。

## 7. tracing 约束（ARCHITECTURE §8.11，精确执行）

- **依赖**：`tracing = "0.1"` 为默认必需依赖，不得置于可选 feature 之后；不依赖 `tracing-subscriber`/exporter（仅测试 scoped 捕获）；**从不初始化全局 subscriber**；**从不写 stdout/stderr**（禁止 `println!/eprintln!/dbg!` 及 `io::stdout/stderr` 日志）。
- **Span 名**：仅 `fh_io.channel`、`fh_io.driver`（`<crate>.<operation>`）；字段统一 `snake_case`。
- **固定字段**：`fh.trace_id`（32 位小写十六进制，逻辑 u128）、`fh.span_id`（16 位小写十六进制，逻辑 u64）、`fh.parent_span_id`（16 位小写十六进制，可选）、`fh.trace_flags`（u8，bit0=sampled）。**复用 `fh_data 0.4.1` 的 `TraceContext`/`with_trace_context`/`format_*` helper，不得重复实现 hex/25 字节线格式/随机 ID**。
- **级别**：`error`/`warn` 故障与告警；`info` 生命周期（open/close/driver）；`debug` 控制操作（注册）；`trace` 周期/热路径（read/write/batch/bus 仅 `trace` 级）。热路径先 `span_enabled!(Level::TRACE)` 门控。
- **错误事件**：`channel.error`/`driver.error`/`capability.mismatch` 必须 100% 携带 `fh.trace_id`、`fh.span_id`、`fh.parent_span_id`（如存在）、`fh.trace_flags`，以及 `error.code`、`error.kind`、`operation`、`driver.name`、`channel.id`、可选 `raw_code`；错误发射为 `#[cold]`。
- **零分配**：热路径字段只能为静态字面量或栈上十六进制缓冲的 `&str` 借用；禁止格式化字符串；无 subscriber 时 no-op、无后台线程/全局状态。
- **驱动 crate 同样约束**：不得自建日志/初始化 subscriber/写 stdout/stderr；自身事件须带 `fh.*` 字段（经 `fh_data::TraceContext`）；热路径仅 trace 级；错误通过返回 `IoError` 由核心记录或自行以 tracing 记录；conformance 与静态审计覆盖。

## 8. 性能与基准门禁

- **目标（PRD，非实测）**：回环抽象额外开销 **≤ 1 µs/次**小帧读写（参考机）；批量 per-frame ≤ 单帧；tracing 无 subscriber 额外开销 **≤ 1%**；无 subscriber 热路径零分配。
- **基准口径**：criterion 置于 `benches/`，release（LTO thin），7 次中位数；对比基线（Loopback vs 直接内存函数；带埋点 vs 裸路径）；记录机器/工具链/依赖版本于 `docs/BENCHMARKS.md`。
- **门禁**：`scripts/bench_gate.py`（相对回归建议 15% + PRD 硬线）与 `scripts/tracing_overhead.py --check` 纳入 CI（M2 起）；超限须定位并优化，不得先放宽门禁；如需 waiver 须书面说明并经评审。
- **热路径禁止**：新增分配、锁、系统调用、格式化、日志输出；`Loopback`/`Virtual` 标量路径零分配由计数分配器断言。

## 9. 禁止行为

- 引入 FH 领域 crate 或把真实硬件驱动/厂商 SDK 放进核心 crate。
- 初始化全局 subscriber、写 stdout/stderr、引入日志/导出框架、在库依赖中引入 `tracing-subscriber`。
- 在库路径使用 `unwrap/expect/panic!/unreachable!/todo!/unimplemented!` 或未受检索引/算术。
- 删除/弱化测试断言、用 `#[ignore]` 掩盖失败、用真实 `sleep` 或宽松时间断言。
- 允许 `SafeState` 自动触发、在 Drop/错误中写安全输出、在 Drop 中 panic 或执行用户回调。
- 修改 `docs/PRD.md` 需求编号/验收而不评审；声称未实现的功能或未测量性能数字。
- 访问网络、真实硬件或本机环境变量；把 `unsafe` 引入核心/模拟后端。
- 未经 RFC 修改公共 trait/错误码/回放格式/字段契约。

## 10. 提交前检查清单

```bash
# 基础门禁（当前骨架 CI 即运行前四项；实现后逐项启用）
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --all-features --no-deps
cargo test --all-features
cargo test --no-default-features
cargo test --features doc
cargo +1.89.0 check --all-targets --all-features
# 实现后（M1/M2 起）
cargo fuzz run replay_decode -- -max_total_time=60
cargo bench --no-run
python3 scripts/check_tracing_baseline.py
python3 scripts/bench_gate.py
python3 scripts/check_docs.py
cargo llvm-cov --workspace --summary-only
cargo deny check && cargo audit
```

逐项确认：

- [ ] 已读对应 DESIGN/PRD 章节；改动范围最小；无越界功能或新依赖。
- [ ] 新功能/修复附带测试（bug 修复先有失败回归测试）；对应 FR/NFR 的测试存在且未被弱化。
- [ ] 所有测试确定性（`VirtualClock`、固定种子、无真实 sleep/网络/硬件）。
- [ ] 库路径无 `unwrap/expect/panic`、无 `unsafe`；输入解析有界且畸形输入用例通过。
- [ ] tracing 符合 §7：Span/事件名、`fh.*` 字段、级别、零分配、无 stdout/subscriber；驱动相关改动同样检查。
- [ ] 热路径未引入分配/锁/格式化；性能相关改动已跑基准门禁（或说明未涉及）。
- [ ] 文档已同步（DESIGN/README/CHANGELOG/API 快照）；接口草案标记与实现状态诚实。
- [ ] 提交信息说明变更、验证命令与结果、关联 FR/NFR/WP。
