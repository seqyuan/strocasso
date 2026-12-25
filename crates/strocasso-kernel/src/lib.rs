//! # strocasso-kernel（A0 占位）
//!
//! 将实现：Scene 权威、commit DAG + head CAS、apply_ops 原子提交/拒绝、
//! 幂等去重、describe（relations 优先/LOD/降级）、派生索引。
//!
//! 依赖铁律：kernel ✗→ render（C-03/C-17，xtask dep-check 强制）。
//! 行为契约测试先行为 ignored（ADR-0004），实现落地即去 ignore。

/// 内核 API 使用的内容类型（单一事实源：strocasso-types）。
pub use strocasso_types as types;
