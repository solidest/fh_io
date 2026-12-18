//! # fh_io
//!
//! 硬件通道统一抽象与模拟后端（FastHIL 独立开源库）。
//!
//! 当前为仓库初始化骨架：接口与实现按 `docs/DESIGN.md` 与 `docs/DEV_PLAN.md` 推进。
//! 需求基线见 `docs/PRD.md`；AI 编码约束见根目录 `AGENT.md`。

#![warn(missing_docs)]

/// 当前库版本（与 `Cargo.toml` 一致）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
