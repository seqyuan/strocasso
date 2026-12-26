//! # strocasso-types
//!
//! 契约的类型化编码（contracts.md）：
//! - C-01 内容类型**无** `measured`/`confidence` 字段（编译期强制）。
//! - C-02 `SourceTag` 四源枚举，不混写。
//! - C-06 `IdempotencyKey` 绑定 (actor, scene, ops_hash)，构造即绑定。
//! - C-08 `ApprovalState` 穷尽状态机。
//! - C-10 `canonical_v1` + `ContentKey`；`PinnedVersions` 含字体 pin。
//! - C-05 `MutationValidation` 使静默提交不可表达。
//!
//! schemas/ 由本 crate 经 schemars 生成（ADR-0002 单一事实源）。

mod backend;
mod canonical;
mod content;
mod critic;
mod description;
mod diffusion;
mod events;
mod evidence;
mod gate;
mod glyphs;
mod ids;
mod job;
mod source;
mod version;

pub use backend::{Attr, Rect, RenderBackend};
pub use events::{Event, EventSink, NoopSink};

pub use canonical::{
    canonical_bytes, content_key, parse_canonical, write_canonical, CANONICAL_VERSION,
};
pub use content::*;
pub use critic::*;
pub use description::*;
pub use diffusion::*;
pub use evidence::*;
pub use gate::*;
pub use glyphs::*;
pub use ids::*;
pub use job::*;
pub use source::*;
pub use version::*;

/// 类型层错误。
#[derive(Debug, thiserror::Error)]
pub enum TypesError {
    #[error("non-finite number in canonical content")]
    NonFiniteNumber,
    #[error("invalid hex: {0}")]
    Hex(String),
    #[error("invalid content key length: expected 32 bytes, got {0}")]
    KeyLen(usize),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("judged evidence must use replay_policy=fetch (C-10: 永不重推导)")]
    JudgedMustFetch,
    #[error("computed evidence must use replay_policy=recompute")]
    ComputedMustRecompute,
}

/// 生成全部 JSON Schema（xtask schema-gen 消费）。
pub fn schema_specs() -> Vec<(&'static str, schemars::schema::RootSchema)> {
    vec![
        ("scene", schemars::schema_for!(Scene)),
        ("element", schemars::schema_for!(Element)),
        ("stroke", schemars::schema_for!(Stroke)),
        ("constraint", schemars::schema_for!(Constraint)),
        ("commit", schemars::schema_for!(Commit)),
        ("transaction", schemars::schema_for!(Transaction)),
        (
            "visual_description",
            schemars::schema_for!(VisualDescription),
        ),
        ("critic_report", schemars::schema_for!(CriticReport)),
        ("critic_request", schemars::schema_for!(CriticRequest)),
        ("critic_recognition", schemars::schema_for!(Recognition)),
        ("critic_judgement", schemars::schema_for!(Judgement)),
        ("job", schemars::schema_for!(Job)),
        ("evidence_entry", schemars::schema_for!(EvidenceEntry)),
        ("approval_request", schemars::schema_for!(ApprovalRequest)),
    ]
}
