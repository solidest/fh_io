# fh_data

**fh_data** 是一个面向无 schema 文档数据的高性能通用数据树库，纯 Rust 实现：以 **扁平 DOM + 零拷贝解码** 为核心，提供自定义紧凑二进制格式 **FhBin**，以及高性能访问、编辑与追加式构造能力。

- 高性能为项目优先考量的第一目标，并以可重复基准持续验证（结果见 `bench/results/latest.json`）
- 纯 Rust 安全实现，不要求调用方使用 `unsafe`；仅支持小端目标
- `serde` 互操作（显式 feature = `"serde"`，P2，不作为性能关键路径；0.4.0 起格式 feature 不再传递启用 `serde`）
- 外部格式支持 API（JSON / TOML / MessagePack，0.2.0 起默认启用）：**默认构建包含三类支持**（`default = ["formats"]`，features = `"json"` / `"toml"` / `"msgpack"` / `"formats"`，详见 [docs/UPGRADE.md](docs/UPGRADE.md) 与下方映射限制）；可用 `default-features = false` 关闭格式与 `serde` 依赖（`tracing` 故障追溯基线为必需基础依赖，见下文）
- 统一 `tracing` 故障追溯基线（0.3.0 起）：默认启用 trace 级 Span 与错误事件，无 subscriber 时 no-op、不初始化全局 subscriber、不直接写日志；固定 `fh.trace_id`/`fh.span_id`/`fh.parent_span_id`/`fh.trace_flags` 字段（[docs/adr/0003-tracing-baseline.md](docs/adr/0003-tracing-baseline.md)）
- 通用文档/诊断/摘要底座（0.4.0）：`SourceMap` 文本行列定位、零分配结构化 `Diagnostic`、多文档 `merge`/来源追踪/确定性 `diff`/校验式 `patch`、规范化 `canonical_bytes`/`stable_hash` 流式摘要、可选 `schema` 批量校验、零分配流式游标/访问器与内存/`DecodeLimits` 核算（[docs/REFACTOR_REPORT.md](docs/REFACTOR_REPORT.md)、[docs/CANONICAL.md](docs/CANONICAL.md)、[ADR 0004](docs/adr/0004-refactor-0.4.md)）

## 值类型

| 类型 | 含义 |
|---|---|
| `Null` | 空值 |
| `Bool` | 布尔值 |
| `Int` | 有符号 64 位整数（`i64`） |
| `Dec` | IEEE-754 双精度浮点；FhBin 按位型原样逐位往返（保留 `-0.0` 与 `NaN` 位型） |
| `Text` | 逻辑 UTF-8 文本（惰性校验，对外只暴露合法 `&str`；原始字节始终可读） |
| `Bin` | 任意字节串（由 API 构造或 FhBin / MessagePack 解码产生，与 `Text` 无隐式转换；JSON / TOML 无此类型，写入返回错误） |
| `Array` | 有序数组 |
| `Object` | 有序、键唯一映射（保持首次插入顺序，按字节精确比较；键可为任意字节） |

## 核心能力

- **只读文档 `Doc<'a>`**：`Send + Sync`、不可 `Clone`（副本 `to_owned()`、共享 `Arc<Doc>`）；零拷贝解码（`decode` / `decode_owned`）；按类型取值、下标/键/路径（`a.b[2]`）与 RFC 6901 指针查询、遍历、对象索引（`object_index` / `build_indexes`）、普通/严格校验、子树编码（`encode_node_fhbin`）、比较与哈希；`to_mut()` 深拷贝、`to_mut_shallow()` 浅拷贝、`into_builder()` 归还缓冲、`shrink_to_fit()` 容量收缩。
- **可变文档 `DocMut`**：`Send`（不 `Sync`）；`push`、`insert_at`、`insert`（upsert）、`insert_new`（冲突报错且不修改容器）、`insert_text`/`insert_bytes`/`insert_int`/`insert_dec`/`insert_bool`（借用标量/文本/字节直接写入，免去 `Value::Text(String)` 临时分配）、`set`、`set_path`、`remove`、`remove_key`、`take`、`take_key`、`compact`（清理死字节/未引用键并收缩容量）、`shrink_to_fit`、`into_builder()` 归还缓冲、`freeze()`（移动向量，无复制/重排）；标量数组便捷构造 `int_array`/`dec_array`/`f32_array`/`bool_array`；宽对象（>32 成员）编辑使用惰性哈希索引缓存，避免重复线性查重退化。
- **追加式构造器 `DocBuilder<'src>`**：`begin_*`/`end_*`/`key`/标量写入；普通写入与借出式写入（`with_source` + `str_borrowed`/`bytes_borrowed`）；`reset()`、`recycle()`、`recycle_mut()` 缓冲复用（归还缓冲经 `Doc::into_builder()` / `DocMut::into_builder()`）；构造器不做键唯一性检查（由 `validate_strict()` 检出）。
- **FhBin 编解码（version 2）**：紧凑自适应头部（10/14/18 字节）、FixInt/短容器/短文本/短字节 tag、确定性编码、单遍迭代解码（定长栈、深度上限 128）、键字典自适应压缩、严格规范化校验（拒绝非规范 tag）。完整字节布局与校验规则见 [docs/FHBIN_SPEC.md](docs/FHBIN_SPEC.md)。
- **可选解码资源限制**：`DecodeLimits`（节点数/键数/逻辑分配字节上限）+ `decode_with_limits` / `decode_owned_with_limits`，默认 `decode` 不限制且不改变热路径性能；超限返回 `LimitExceeded`。
- **数值辅助**：`parse_i64`/`parse_f64`（拒绝非有限结果与下溢丢精度）、`format_i64`/`format_f64`（最短往返表示；非有限值输出 `NaN`/`inf`/`-inf`）。
- **错误**：`Result<T, Error>`；`Error` 为 `Copy`、无堆分配，携带 `ErrorCode` 与可选位置；`ErrorCode` 为 `#[non_exhaustive]`；`DocMut::text`/`text_bytes`/`bytes` 与数组便捷构造对超限长度返回 `LengthOverflow`；完整错误码与位置约定见 [docs/ERROR_CODES.md](docs/ERROR_CODES.md)。
- **定位与诊断（0.4.0）**：`SourceMap`/`SourceSpan`/`LineCol`（稀疏节点 span + 行起点/UTF-8 续字节表，查找有界内存；JSON/TOML 提供 `*_with_source` 变体）；`Diagnostic<'a>`/`ErrorDetail<'a>` + 固定 128 级 `PathStack`（JSON Pointer、期望/实际 `ValueTag`、字节区间与行列位置）；`Doc::path_of`、`Doc::diagnose_error`。`Error` 仍为 `Copy`/无堆分配。
- **合并、diff/patch（0.4.0）**：`merge`/`merge_with_origin`/`merge_with_strategy`/`merge_with_policy`（覆盖/保留/报错/数组追加 + 自定义策略 hook）；`Origin`/`OriginMap` 追踪来源（文档 ID + `SourceSpan`）；冲突报告含 pointer 与双方来源/tag；`diff`（对象键序无关、数组按下标、字节级确定 `to_bytes`）与 `Patch`/`PatchOp` 校验后应用；`MergeInput` 可选携带 `SourceMap`。
- **规范化内容哈希（0.4.0）**：`CANONICAL_PREFIX` = `fh_data.canonical.v1\0`；对象键按原始字节排序、Text/Bin 域分离、`Dec` NaN/±0 规范化；`canonical_bytes`/`write_canonical`/`write_canonical_node`/`CanonicalSink`/`StableHasher`/`Sha256`/`stable_hash` 与 `Doc::canonical_bytes`/`Doc::stable_hash`；大文档可流式摘要（100k 节点零分配），规范与向量见 [docs/CANONICAL.md](docs/CANONICAL.md)。
- **可选轻量 Schema（0.4.0，`feature = "schema"`）**：`Schema`/`SchemaKind`（类型/范围/枚举/必填/默认值/数组长度/路径约束）、`validate_schema`/`Schema::validate`（一次收集多个错误，带路径、`SourceMap` 行列与错误码）、`Schema::apply_defaults`、`JsonSchemaMapping`/`Schema::to_json_schema`；关闭 feature 时零代码/零依赖。FH 领域语义仍由 `fh_spec` 承担。
- **流式访问与内存核算（0.4.0）**：`DocCursor`（Enter/Leave + 路径，固定栈零分配）、`DocVisitor`/`walk_doc`/`walk_view`（Continue/SkipChildren/Stop）、`DocMemory`/`Doc::memory_usage`/`logical_size` 与 `DecodeLimits::from_memory_usage` 映射。
- **比较与哈希**：类型不同即不等；`Dec` 精确比较（`-0.0 == +0.0`、`NaN == NaN`，无容差）；`Object` 默认顺序无关，`eq_ordered` 要求顺序一致；`Hash` 与相等语义一致。`Doc`/`NodeView` 只实现 `PartialEq`，不实现 `Eq`。跨进程/跨格式内容摘要使用 `stable_hash`（规范化 SHA-256），不依赖 `Hash` 的随机状态。

### 简短示例

```rust
use fh_data::{decode, DocBuilder, DocMut, Value};

let mut b = DocBuilder::new();
b.begin_object().unwrap();
b.key(b"device").unwrap();
b.str("sensor-1").unwrap();
b.key(b"values").unwrap();
b.begin_array().unwrap();
b.int(1).unwrap();
b.dec(2.5).unwrap();
b.end_array().unwrap();
b.end_object().unwrap();
let doc = b.finish().unwrap();

let bytes = doc.encode_fhbin().unwrap();
let decoded = decode(&bytes).unwrap();
assert_eq!(decoded.get_path("values[1]").unwrap().as_f64(), Some(2.5));

let mut m = decoded.to_mut().unwrap();
m.insert(0, b"online", Value::Bool(true)).unwrap();
let frozen = m.freeze();
assert_eq!(frozen.get_path("online").unwrap().as_bool(), Some(true));
```

## 外部格式支持 API（默认启用）

`fh_data` 0.2.0 起默认构建包含 JSON / TOML / MessagePack 三类互操作 API（`default = ["formats"]`）；通过 `default-features = false` 可关闭格式等可选 feature（`tracing`/`getrandom` 基础依赖仍保留）。JSON 与 MessagePack 使用自有严格解析/编码实现（未转义字符串、对象键、MessagePack `str`/`bin` 零拷贝引用输入；`*_owned` 直接移动输入缓冲）；TOML 解析基于 `toml_edit` 最小解析特性（`default-features = false, features = ["parse","unbounded"]`，保留源 span，不引入 `toml`/`serde`），写出为自有确定性实现。格式代码隔离在 `src/format/`，不进入核心 FhBin/访问/构造热路径，详细设计与实施记录见 [docs/UPGRADE.md](docs/UPGRADE.md) 与 [ADR 0004](docs/adr/0004-refactor-0.4.md)。

0.4.0 起格式 feature 与 `serde` 解耦：`json`/`msgpack`/`schema` 无第三方依赖，`toml` 仅依赖 `toml_edit` 解析特性，`formats` 聚合不再传递启用 `serde`。

| Feature | 依赖 | 能力 |
|---|---|---|
| 默认（`default = ["formats"]`） | `formats` | 默认构建包含三类格式 API（不含 `serde`） |
| `json` | 无 | JSON 导入/导出 + `*_with_source` |
| `toml` | `toml_edit`（仅 `parse`/`unbounded`） | TOML 导入/导出 + `*_with_source` |
| `msgpack` | 无 | MessagePack 导入/导出 |
| `formats` | `json` + `toml` + `msgpack` | 聚合启用（不隐含 `serde`/`schema`） |
| `serde` | `serde` | 可选 `Serialize`/`Deserialize` 互操作 |
| `schema` | 无 | 轻量 schema 描述符与批量校验（默认关闭） |

```rust
use fh_data::Doc;

// JSON
let src = r#"{"a":1,"b":["x",true]}"#;
let doc = Doc::from_json(src)?;         // 未转义字符串/键零拷贝借用 src
let s = doc.to_json_string()?;          // 紧凑、确定性输出
let owned = Doc::from_json_owned(s.clone())?; // 移动输入 String，无复制
let mut sink = Vec::new();
doc.write_json(&mut sink)?;             // 流式写入

// TOML（根必须为表；输出 owned 文档）
let tdoc = Doc::from_toml("a = 1\n[t]\nb = \"x\"\n")?;
let toml_out = tdoc.to_toml_string()?;

// MessagePack
let bytes = doc.to_msgpack_vec()?;
let back = Doc::from_msgpack(&bytes)?;  // 零拷贝借用 bytes
let back_owned = Doc::from_msgpack_owned(bytes)?; // 移动 Vec<u8>
let mut mp_sink = Vec::new();
back.write_msgpack(&mut mp_sink)?;
# Ok::<(), fh_data::Error>(())
```

资源限制：JSON / MessagePack / TOML 提供可选的 `from_*_with_limits(..., DecodeLimits)` 接口（`from_json_with_limits`、`from_json_slice_with_limits`、`from_json_owned_with_limits`、`from_msgpack_with_limits`、`from_msgpack_owned_with_limits`、`from_toml_with_limits`），超限返回 `LimitExceeded`；默认接口不受限且保持原有行为。

源位置映射（0.4.0）：`Doc::from_json_with_source` / `from_json_slice_with_source` / `from_json_owned_with_source`、`Doc::from_toml_with_source` / `from_toml_slice_with_source` / `from_toml_owned_with_source` 返回 `(Doc, SourceMap)`；普通接口不收集 span、无额外分配。二进制格式（FhBin/MessagePack）不提供文本行列，仅以字节偏移/节点路径定位。示例见 [docs/COOKBOOK.md](docs/COOKBOOK.md) 与 `examples/refactor.rs`。

格式映射与限制摘要：

- 所有格式均拒绝对象重复键（`DuplicateKey`），深度 ≤ 128，单文档 ≤ 4 GiB；错误轻量无堆分配（新增 `UnsupportedType`、`UnsupportedValue`、`InvalidKeyType`、`ValueOutOfRange`、`InvalidSyntax`，详见 [docs/ERROR_CODES.md](docs/ERROR_CODES.md)）。
- **JSON**：严格 RFC 8259（拒绝注释、尾逗号、单引号、非有限字面量、前导零、未转义控制字符、尾随数据）；整数超 `i64` 返回 `ParseIntOverflow`，浮点溢出/下溢丢精度返回 `NumberOutOfRange`，非法 UTF-8 返回 `InvalidUtf8`；`Bin` 与非有限 `Dec` 无表示，写出返回 `UnsupportedValue`；`Dec` 文本往返始终带小数点/指数以保持类型与位型。
- **TOML**：根必须为 `Object`（空文档解析为空对象），写出根非对象返回 `UnsupportedType`；`Null` / `Bin` 写出返回 `UnsupportedValue`；支持 `nan` / `inf` / `-inf`；日期时间解析为规范化 RFC 3339 文本 `Text`（如 `1979-05-27T07:32:00Z`），反向按普通字符串写出（不可逆）；`Array` 中直接成员全为 `Object` 时使用表数组 `[[...]]` 语法，混合或嵌套不可表示返回 `UnsupportedValue`；对象键非 UTF-8 写出返回 `InvalidUtf8`；输出保持表内标量相对顺序与表出现顺序。
- **MessagePack**：标准 nil/bool/int/float32/64/str/bin/array/map；`str` ↔ `Text`、`bin` ↔ `Bin` 严格区分；`map` 键仅接受 `str`/`bin`（其他类型返回 `InvalidKeyType`），重复键按原始字节返回 `DuplicateKey`；无符号整数 > `i64::MAX` 返回 `ValueOutOfRange`；`ext` 扩展类型返回 `UnsupportedType`；截断返回 `Truncated`，保留 tag `0xc1` 返回 `InvalidTag`，尾随数据返回 `InvalidStructure`；编码保持对象顺序，整数取最短 tag，`Dec` 固定 float64 并保留位型（含 `-0.0` / NaN 位型）；非法 UTF-8 `Text` 写出返回 `InvalidUtf8`；对象键写出时合法 UTF-8 编码为 `str`、否则编码为 `bin` 保持字节往返。

格式性能基准独立于核心 FhBin 基准：`cargo bench --bench formats_bench` 生成 `bench/results/formats_latest.json`，固定语料（典型配置、数组密集、对象密集、字符串密集、小文档）记录解析/生成吞吐、分配次数与字节及与 `serde_json` / MessagePack 三实现的对照，结果汇总见 [docs/FORMAT_BENCHMARK_REPORT.md](docs/FORMAT_BENCHMARK_REPORT.md)。

## 可选 serde 互操作

启用方式（0.4.0 起与格式 feature 解耦）：`features = ["serde"]` 显式启用（默认构建不包含）；可单独 `default-features = false, features = ["serde"]`，或与格式组合使用（`features = ["formats", "serde"]`）。关闭默认 feature 且不启用格式/serde feature 时仅保留必需的 `tracing`/`getrandom` 故障追溯基础依赖。

- 为 `Doc` / `DocView` / `NodeView` 提供 `Serialize`；为 `Doc<'de>` 提供 `Deserialize`（经 `DocBuilder` 构造，产出 owned 文档；生命周期绑定输入）。
- 支持标量根、空容器、深层嵌套（受深度 128 限制）、转义键与对象顺序保持。
- 反序列化字节串经 `visit_bytes`/`visit_byte_buf` 产出 `Bin`；序列化 `Bin` 调用 `serialize_bytes`。**文本类格式（如 JSON）可能把字节串表示为数字数组或拒绝非 UTF-8 键/文本，属于目标格式的有损/不支持表示，非性能关键路径**。
- `Text` 含非法 UTF-8 时序列化返回错误；非有限浮点值的表示由目标格式决定（例如 `serde_json` 将非有限值写为 `null`）。

## 故障追溯与 tracing 基线（0.3.0）

`fh_data` 0.3.0 起接入 FastHIL 8 库统一 `tracing` 基线（ARCHITECTURE §8.11 / [ADR 0003](docs/adr/0003-tracing-baseline.md)）：

- 必需依赖：`tracing = "0.1"`、`getrandom = "0.4"`（非 optional，不可通过 feature 关闭）；不依赖 `tracing-subscriber`/exporter（仅测试 dev-dependency 验证订阅兼容），库不初始化全局 subscriber、不直接写 stdout/stderr、不自建日志抽象。
- Span（仅 `trace` 级）：`fh_data.decode`、`fh_data.encode`、`fh_data.from_json`、`fh_data.to_json`、`fh_data.from_toml`、`fh_data.to_toml`、`fh_data.from_msgpack`、`fh_data.to_msgpack`；字段固定 `fh.trace_id`（32 位小写十六进制）、`fh.span_id`（16 位）、`fh.parent_span_id`（16 位，可选）、`fh.trace_flags`（u8，bit0=sampled）。
- 错误事件：解析/编码/格式/限制错误在当前 Span 内输出 `warn`/`error` 事件（target `fh_data`，消息 `fh_data.error`），静态/借用字段 `code`、`pos`（可选）、`operation`、`format`、`bytes`（可选）；不构造格式化字符串。
- 父级上下文：`Debug`/上层调用方可通过 `fh_data::TraceContext` 与 `fh_data::with_trace_context(ctx, || ...)` 注入当前 trace context（`trace_id`/`span_id`/`trace_flags`，与 25 字节线格式一致）；子 Span 继承 `trace_id`/`trace_flags` 并设置 `fh.parent_span_id`，嵌套调用自动继承；无上下文时生成新的非零根 trace 标识。
- 无 subscriber 快速路径：先检查 `tracing::span_enabled!(Level::TRACE)`，未启用时不生成随机 ID、不分配；无 subscriber 额外开销实测 ≤0.13%（`bench/results/tracing_overhead.json`），无新增堆分配，并由 `bench/check_regression.py` 门禁校验。应用侧配置任意 `tracing` subscriber 即可捕获全部 Span/Event（测试见 `tests/tracing_contract.rs`）。

```rust
use fh_data::{with_trace_context, Doc, TraceContext};

let ctx = TraceContext::new(0x0123456789abcdef_fedcba9876543210, 0x1122334455667788, 1);
with_trace_context(ctx, || {
    let doc = Doc::from_json(r#"{"a":1}"#).unwrap(); // Span 继承 ctx 并设置 parent_span_id
    let _ = doc.to_json_string().unwrap();
});
```

## 限制与未包含

- 仅支持小端目标；单文档上限 4 GiB（`u32` 长度字段）；嵌套深度上限 128。
- FhBin 为单一确定格式，当前仅支持 `version = 2`；已移除的 version 1 及未来未知版本返回 `UnsupportedVersion`，不做跨版本兼容解析，也不承诺与外部二进制格式兼容。
- 不提供内存池/Arena API、节点级引用共享与 SIMD 加速（纯安全标量实现）。
- 不提供 YAML、Lua 绑定、HTTP/WebSocket 或具体业务协议；JSON / TOML / MessagePack 支持为默认启用的格式适配 API（见 [docs/UPGRADE.md](docs/UPGRADE.md)），其他文本文档格式不提供。
- 库不跟踪 `Cargo.lock`（由消费方 FH workspace 锁定传递依赖）；0.4.0 提供可选领域中立 `schema` 校验原语，但 FH 配置语义/策略仍由 `fh_spec` 承担。
- 扁平前序布局下数组随机下标访问为 O(i)（不承诺大数组 O(1)）；访问热路径零分配、不 panic（越界/类型不符返回 `None` 或约定默认值）。

## 性能

基准固定语料、单线程、`--release`/bench 构建（`lto = "thin"`、`codegen-units = 1`）、7 次测量取中位数；本机结果（Apple M5 Max，macOS，rustc 1.95.0）记录于 `bench/results/latest.json`，并与 `rmp-serde`、`rmpv`、`zerompk` 三个主流 MessagePack 实现按同一语料对照（**所有对照取三者最优数**：载荷取最小、吞吐取最大、延迟取最小）；EiData 同进程对标为 3 次完整运行的中位数（`bench/run_eidata_compare_median.py`）：

| 指标 | 达标线 | 目标 | 实测（参考） |
|---|---:|---:|---:|
| FhBin 编码（典型文档） | ≥ 1.0 GB/s | ≥ 2.0 GB/s | **3.48 GB/s** |
| FhBin 解码（典型文档） | ≥ 200 M nodes/s 且 ≥ 2.4 GB/s | ≥ 250 M nodes/s | **268.7 M nodes/s** |
| 对象键查找（8 成员） | ≤ 25 ns | ≤ 12 ns | **9.4 ns** |
| 大对象索引查找 | ≤ 80 ns | ≤ 40 ns | **8.56 ns** |
| 顺序遍历 | ≥ 150 M nodes/s | 更高 | **7,951 M nodes/s** |
| 子树跳过 | ≤ 10 ns | ≤ 5 ns | **0.286 ns** |
| 标量取值 | ≤ 2 ns | ≤ 1 ns | **0.261 ns** |
| 小数组随机访问（i ≤ 8） | ≤ 15 ns | ≤ 8 ns | **1.604 ns** |
| 可变文档构造（典型小对象） | ≥ 10 M/s | ≥ 15 M/s | **17.0 M/s** |
| 追加式构造（新建 / 复用） | ≥ 10 / ≥ 15 M/s | ≥ 15 / ≥ 25 M/s | **17.4 / 36.3 M/s** |

FhBin v2 将载荷明显压缩：MessagePack 其余语料载荷比中位 **1.004**（`deep_nested` 2.178→**1.093**、`numeric_dense` 1.068→**1.032**、`small_doc` 1.609→**1.217**）、重复键语料 **0.238×**（减少 76.2%）；EiData 对标载荷 `small` 0.769×、`config_1m` 0.887×、`large_*` 0.890×。

与 MessagePack 对照结论（详见 `bench/results/latest.json` 与 [docs/BENCHMARK_REPORT.md](docs/BENCHMARK_REPORT.md)，基线取三实现最优值）：编码吞吐比中位 **1.472×**、解码吞吐比中位 **3.831×**；小文档编码/解码延迟分别快 **1.59× / 1.85×**；全部目标通过。相对 EiData 0.4.0 同进程对标：`strings_1m`/`wide_10k` 编解码 **1.17×/1.36×**、**1.15×/1.17×**，`small` 解码 **1.28×**（分配 2 次 / 328 B），`strings_1m` 解码分配 **288 KB**（较优化前 -28%），容器/大规模编码约 **1.26×~1.27×**，构造/遍历/访问均达到 ≥0.85× 目标（`docmut_eidata7_borrowed` 1.32×；原残余项 `ints_100k` 编码与小数组访问已分别优化至 **1.209× / 1.042×**）。v2 详细设计与实际体积见 [docs/adr/0001-fhbin-v2-format.md](docs/adr/0001-fhbin-v2-format.md)。

## 测试与开发

```bash
cargo build
cargo test                                   # 默认构建（核心 + formats，不含 serde；schema 默认关闭）
cargo test --no-default-features             # 关闭格式/serde/schema 可选 feature（仅保留 tracing/getrandom 基础依赖）
cargo test --no-default-features --features serde   # 仅 serde
cargo test --no-default-features --features json    # 单独格式 feature（toml / msgpack 同理，均不再传递启用 serde）
cargo test --no-default-features --features schema  # 仅轻量 schema 校验（零第三方依赖）
cargo test --no-default-features --features formats # 格式聚合（不含 serde/schema）
cargo test --no-default-features --features formats,serde # 格式 + serde
cargo test --all-features                    # 全 feature 组合（含 schema）
cargo clippy --all-targets --all-features -- -D warnings
cargo fmt --all -- --check
cargo bench                                  # 核心 FhBin/访问/构造基准 + MessagePack 对照 + 格式基准 + 重构能力基准
cargo bench --bench formats_bench            # 仅运行 JSON / TOML / MessagePack 格式基准
cargo bench --bench refactor_bench           # 仅运行 SourceMap/diff-patch/稳定哈希/流式遍历基准
python3 bench/tracing_overhead.py            # 无 subscriber tracing 开销与分配门禁（3-run median）
cargo run --example basic                    # 端到端 API 示例
python3 bench/run_eidata_compare_median.py 3 # 3 次完整 EiData 对标中位数
./bench/run_bench_gate.sh                    # 真实基准 + 门禁（自动检测外部 EiData 仓库）
python3 bench/check_regression.py            # 基准回归门禁（--skip-eidata 可跳过外部对标）
```

CI（`.github/workflows/ci.yml`）执行 fmt、clippy、examples 构建、文档构建、Rust 1.85 MSRV（库目标）检查、feature 矩阵测试与已提交制品门禁；`.github/workflows/bench.yml` 在自托管 benchmark runner 上运行真实基准门禁；`.github/workflows/nightly.yml` 运行 Miri（核心测试 + `format_matrix` 跨格式一致性测试）与 `cargo-fuzz`（`fuzz/` 含 `fhbin_decode` 与 `format_json`/`format_toml`/`format_msgpack` 目标及种子语料）。

测试覆盖 AC-01～AC-14（核心库、格式支持 API 与 0.4.0 重构底座）：FhBin 往返与确定性、畸形/截断/位翻转输入、零拷贝与分配预算、访问/路径/索引、编辑原子性与不变量、构造器/借出式写入/缓冲复用、比较/哈希/数值边界、深层与大规模、serde 往返、UTF-8 惰性语义；另含 JSON/TOML/MessagePack conformance 用例、随机文档属性/差分测试、格式分配与 writer 失败路径、TOML 词法深度扫描、错误位置/Display 契约、资源限制、doctests/compile-fail 契约与并发读测试。

## 文档

- `docs/PRD.md`：需求基线（数据模型、功能需求、性能目标、行为规格、验收标准）
- `docs/DESIGN.md`：技术设计（数据结构、内存布局、FhBin 设计、API 形态与关键算法）
- [docs/FHBIN_SPEC.md](docs/FHBIN_SPEC.md)：FhBin 格式规范（字节布局、校验规则与版本演进，唯一事实源）
- [docs/UPGRADE.md](docs/UPGRADE.md)：JSON / TOML / MessagePack 格式支持升级方案（API 设计、feature 策略、映射规则与实施阶段）
- [docs/BENCHMARK_REPORT.md](docs/BENCHMARK_REPORT.md)：基准测试报告（PRD 6.2 / 6.3、MessagePack 对照与 EiData 对标，含结论与复现方法）
- [docs/OPTIMIZATION_PLAN.md](docs/OPTIMIZATION_PLAN.md)：优化改进方案与三轮实施结果（含 FhBin v2、DecodeLimits、API/工程升级）
- [docs/ERROR_CODES.md](docs/ERROR_CODES.md)：错误码、位置/辅助字段约定与触发场景
- [docs/API_STABILITY.md](docs/API_STABILITY.md)：公共 API 快照锁定（`api/fh_data.api`）与版本冻结策略
- [docs/CANONICAL.md](docs/CANONICAL.md)：规范化内容形式与稳定摘要规范（`fh_data.canonical.v1`）与测试向量
- [docs/REFACTOR_REPORT.md](docs/REFACTOR_REPORT.md)：0.4.0 重构实施、验收证据、基准与阻塞项
- [docs/adr/README.md](docs/adr/README.md)：架构决策记录索引（[FhBin v2 唯一格式](docs/adr/0001-fhbin-v2-format.md)、[DecodeLimits](docs/adr/0002-decode-limits.md)、[tracing 基线](docs/adr/0003-tracing-baseline.md)、[0.4.0 重构](docs/adr/0004-refactor-0.4.md)）
- [docs/COOKBOOK.md](docs/COOKBOOK.md)：场景化使用指南（零拷贝、构造/复用、编辑、宽对象索引、资源限制、v2 迁移、SourceMap/诊断、merge/diff/patch、稳定摘要、schema、流式访问）
- [`examples/basic.rs`](examples/basic.rs)、[`examples/refactor.rs`](examples/refactor.rs)：端到端核心与 0.4.0 重构 API 示例
- `bench/results/latest.json` / `bench/results/latest_no_default.json` / `bench/results/baseline.json`：完整原始指标、环境快照与基线（含 MessagePack 对照逐语料结果；`latest_no_default.json` 为 `--no-default-features` 核心对照）；`bench/results/formats_latest.json` 为格式适配基准；`bench/results/refactor_latest.json`（基线 `refactor_baseline.json`）为 0.4.0 重构能力基准；`bench/results/eidata_compare_baseline.json` 为升级前 v0.1.0 EiData 对标基线，`bench/results/eidata_compare.json` 为当前 3-run median 结果
- `bench/run_bench_gate.sh`、`bench/run_eidata_compare_median.py`、`bench/check_regression.py`：真实基准门禁、多次中位数汇总与回归检查脚本
- `CHANGELOG.md`：版本变更记录（0.2.0 格式支持与 FhBin v2；0.3.0 统一 tracing 基线；0.4.0 诊断/合并/diff/摘要/schema/流式重构）
- [CONTRIBUTING.md](CONTRIBUTING.md)：贡献指南与 8 库统一 tracing 基线、约束与发布节奏
