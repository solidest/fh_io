# API 稳定性策略（API_STABILITY）

| 项 | 内容 |
|---|---|
| 文档版本 | v0.1 |
| 日期 | 2026-12-18 |
| 适用版本 | `fh_io` 0.1.x、`fh_io-conformance` 0.1.x |
| 快照 | [`api/fh_io.api`](../api/fh_io.api)（`python3 scripts/api_snapshot.py` 校验/更新） |

## 1. 版本语义（Semver）

- `0.x` 阶段：次版本号（minor）内可做向后不兼容调整，但必须通过 RFC（见 [`RFC.md`](RFC.md)）并在 `CHANGELOG.md` 说明迁移方式。
- `1.0` 起：工具生成 API 快照冻结；破坏性变更仅允许在 major 版本，deprecation 至少保留一个 minor 版本。
- `fh_io-conformance` 与核心 crate 独立版本化；conformance 使用与核心兼容的版本区间。

## 2. v1.0 前冻结的主要形态

以下公共形态在 v0.1 已冻结，变更需 RFC：

| 类别 | 冻结内容 |
|---|---|
| Trait | `Driver`（3 方法）、`Channel`（核心方法 + 默认扩展）、`SafeState`、`Clock` 的对象安全形态 |
| 通道类型 | `ChannelType` 现有变体及 `Custom(String)` 扩展口 |
| 能力描述 | `ChannelCaps` / `DriverCaps` 全部字段与 `validate_compat` 语义 |
| 错误模型 | `ErrorKind` / `ErrorCode` 数值（`0x1001..=0x100F`）一一映射 |
| 配置 | `ChannelConfig` 字段、`KeyValueConfig` 键、`doc` 配置字段名 |
| 回放格式 | v1 线格式（magic、64B 固定头 + 通道名、记录布局、保留位为 0、未知版本拒绝） |
| tracing | Span/事件名、`fh.*` 字段契约、级别约定 |
| feature | `doc`（配置解析）、`bench-support`（仅基准参考实现，非默认） |

## 3. `#[non_exhaustive]` 审查

- `ErrorKind` 与 `ChannelType` 保持**穷尽**枚举（不标注 `#[non_exhaustive]`）：匹配驱动/错误是核心契约，v1.0 前形态冻结；扩展通道类型使用 `ChannelType::Custom(String)`。
- 配置与能力结构体为公开字段结构体（非 `#[non_exhaustive]`），字段顺序与名称冻结；新增字段属于破坏性变更，需 RFC 与 minor 版本说明。
- 公开错误结构体字段私有，仅通过访问器暴露，避免新增可选字段造成破坏性变更。

## 4. 快照校验

```bash
python3 scripts/api_snapshot.py --update   # 修改公共 API 后更新 api/fh_io.api
python3 scripts/api_snapshot.py            # CI 校验：任何公共 API 差异失败
```

快照由 rustdoc JSON 生成，忽略文档文本与源码位置，仅跟踪公共项、字段、变体、trait/inherent 方法与签名。

## 5. 驱动 crate 兼容性

- 驱动 crate 锁定 `fh_io` 版本（如 `fh_io = "=0.1.0"`）并声明 `DriverCaps.protocol_version = 1`。
- 驱动升级通过 `fh_io-conformance` 校验；核心协议版本不兼容时 `open` 返回 `UnsupportedCapability`（`capability = "protocol_version"`）。
