//! # strocasso-solver
//!
//! Cassowary 式增量布局求解（C-13 稳定性 / C-14 错误契约）。
//! 依赖铁律：只依赖 strocasso-types（xtask dep-check 强制）。
//!
//! - 优先级 required/strong/medium/weak；stay 默认 weak，anchor 提升 strong。
//! - required 冲突 → 原子拒绝 + 贪心诊断 v1 + repair_options。
//! - 引用图环检测（提交时 DAG 检查）。
//! - solver_rules_v1：确定性插入序 + 固定容差（见 layout.rs 模块文档）。

mod expr;
mod layout;

pub use expr::{parse_expr, Affine, Attr, ParseCtx, VarRef};
pub use layout::{LayoutSolver, Rect, SolveOutcome, MOVE_EPS, SATISFACTION_EPS, SOLVER_RULES};

use serde_json::Value;
use strocasso_types::ConstraintId;

#[derive(Debug, thiserror::Error)]
pub enum SolveError {
    /// C-14：required 冲突，原子拒绝，状态不变。
    #[error("required constraint conflict: {explanation}")]
    Conflict {
        conflicts: Vec<ConstraintId>,
        explanation: String,
        repair_options: Vec<Value>,
    },
    #[error("cyclic reference: {}", path.join(" -> "))]
    Cycle { path: Vec<String> },
    #[error("parse error in '{expr}': {reason}")]
    Parse { expr: String, reason: String },
    #[error("unknown reference: {reference}")]
    UnknownReference { reference: String },
    #[error("unsupported constraint kind '{kind}': {hint}")]
    Unsupported { kind: String, hint: String },
    #[error("internal solver error: {0}")]
    Internal(String),
}
