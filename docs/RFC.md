# RFC 流程（RFC）

`fh_io` 公共 trait、错误码、回放线格式、tracing 字段契约与 feature 的变更须走 RFC。

## 何时需要 RFC

- 修改 `Driver` / `Channel` / `SafeState` / `Clock` 的方法或语义。
- 新增/删除 `ChannelType` 或 `ErrorKind` 变体、修改 `ErrorCode` 数值。
- 修改回放格式 v1 字段/保留位/校验规则（需要新版本号时同时提供升级路径）。
- 修改 `fh.*` 字段、Span/事件名或级别契约。
- 新增运行依赖或 feature，或改变默认 feature 语义。
- v0.1 冻结后（`api/fh_io.api`）的任何公共 API 破坏性变更。

## RFC 模板

在 `docs/rfc/NNNN-title.md`（或 issue 中标为 `RFC`）填写：

1. **摘要**：一句话说明变更。
2. **动机**：关联 FR/NFR/WP、问题场景与证据。
3. **详细设计**：API/格式/字段变更、兼容性影响、迁移说明。
4. **替代方案**：考虑过的其他方案与取舍。
5. **测试与验收**：新增/修改的测试、conformance/契约/fuzz/bench 影响。
6. **兼容性与版本**：semver 影响、是否需要弃用周期、`api/fh_io.api` 与 `CHANGELOG.md` 更新。
7. **安全/性能/tracing 评估**：`unsafe`、分配、热路径、tracing 契约。
8. **决策记录**：评审结论、日期与批准人。

## 评审与合并

- 至少 1 名维护者 + 1 名评审者批准；涉及错误码/线格式/tracing 的变更需架构评审。
- 合并时同步更新 `docs/DESIGN.md`、`api/fh_io.api`、`CHANGELOG.md` 与相关测试。
- 紧急安全修订可先修复，随后 7 天内补 RFC 记录。

## 已有关键决策

| 决策 | 结论 | 记录 |
|---|---|---|
| 同步 vs 异步核心 trait | 同步 trait；异步适配留给上层 | DESIGN §15 |
| 重复注册策略 | 默认拒绝（`InvalidArgument`），提供显式 `replace`/`replace_arc` | DESIGN §15 |
| 驱动 panic 隔离 | 核心不捕获驱动 panic；conformance 以 `catch_unwind` 断言驱动不 panic | DESIGN §15 |
| `bench-support` feature | 非默认、仅提供关闭 tracing 门的同路径参考通道用于配对基准；不影响默认基线 | DESIGN §3.3 |
