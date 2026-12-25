//! # strocasso-evidence
//!
//! C-01/C-04/C-07：证据外置、内容寻址、追加-only。
//! **`put` 签名不返回 CommitId**——测量移动 head 在类型层不可表达。
//! Track A 用 `NoopEvidence` 空壳；B0 起用内容寻址实装。

pub mod fs;

pub use fs::FsEvidenceStore;

use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Mutex;
use strocasso_types::{ContentKey, EvidenceEntry, EvidenceKind, ReportId};

#[derive(Debug, thiserror::Error)]
pub enum EvidenceError {
    #[error("evidence store unavailable")]
    Unavailable,
    #[error("duplicate content key with different report")]
    Conflict,
}

/// join 结果：按当前内容指纹匹配（C-04）。
#[derive(Debug, Clone)]
pub struct EvidenceJoin {
    pub status: JoinStatus,
    pub entry: Option<EvidenceEntry>,
    pub report: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinStatus {
    Matched,
    StaleForCurrentContent,
    NotMeasured,
}

/// 证据库接口。注意 put 的返回类型：()`——不是 CommitId（C-07）。
pub trait EvidenceStore: Send + Sync {
    fn put(
        &self,
        entry: EvidenceEntry,
        report: Value,
        target_fingerprint: &ContentKey,
    ) -> Result<(), EvidenceError>;
    fn get(&self, key: &ContentKey) -> Option<EvidenceEntry>;
    fn report(&self, key: &ContentKey) -> Option<Value>;
    fn by_report(&self, id: &ReportId) -> Option<(EvidenceEntry, Value)>;
    /// 描述 join：target 的当前内容指纹 vs 存量证据。
    fn join(&self, target: &str, current_fingerprint: &ContentKey) -> EvidenceJoin;
}

/// Track A 空壳：写入成功但永不可读（A2 验收不依赖 Critic）。
pub struct NoopEvidence;

impl EvidenceStore for NoopEvidence {
    fn put(&self, _: EvidenceEntry, _: Value, _: &ContentKey) -> Result<(), EvidenceError> {
        Ok(())
    }
    fn get(&self, _: &ContentKey) -> Option<EvidenceEntry> {
        None
    }
    fn report(&self, _: &ContentKey) -> Option<Value> {
        None
    }
    fn by_report(&self, _: &ReportId) -> Option<(EvidenceEntry, Value)> {
        None
    }
    fn join(&self, _: &str, _: &ContentKey) -> EvidenceJoin {
        EvidenceJoin {
            status: JoinStatus::NotMeasured,
            entry: None,
            report: None,
        }
    }
}

/// 内存实装（A0 测试 / B0 前的过渡）：内容寻址 + report 索引 + target 指纹索引。
pub struct InMemoryEvidence {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    by_key: BTreeMap<ContentKey, (EvidenceEntry, Value)>,
    by_report: BTreeMap<ReportId, ContentKey>,
    by_target: BTreeMap<String, Vec<(ContentKey, ContentKey)>>, // target → (full_key, fingerprint)
}

impl InMemoryEvidence {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
        }
    }
}

impl Default for InMemoryEvidence {
    fn default() -> Self {
        Self::new()
    }
}

impl EvidenceStore for InMemoryEvidence {
    fn put(
        &self,
        entry: EvidenceEntry,
        report: Value,
        target_fingerprint: &ContentKey,
    ) -> Result<(), EvidenceError> {
        let mut g = self.inner.lock().unwrap();
        let key = entry.content_key;
        if let Some((_, existing)) = g.by_key.get(&key) {
            if existing != &report {
                return Err(EvidenceError::Conflict);
            }
            return Ok(()); // 同内容同报告：幂等
        }
        if let Some(rid) = report.get("report_id").and_then(Value::as_str) {
            g.by_report.insert(ReportId::from(rid), key);
        }
        g.by_target
            .entry(entry.target.clone())
            .or_default()
            .push((key, *target_fingerprint));
        g.by_key.insert(key, (entry, report));
        Ok(())
    }

    fn get(&self, key: &ContentKey) -> Option<EvidenceEntry> {
        self.inner
            .lock()
            .unwrap()
            .by_key
            .get(key)
            .map(|(e, _)| e.clone())
    }

    fn report(&self, key: &ContentKey) -> Option<Value> {
        self.inner
            .lock()
            .unwrap()
            .by_key
            .get(key)
            .map(|(_, r)| r.clone())
    }

    fn by_report(&self, id: &ReportId) -> Option<(EvidenceEntry, Value)> {
        let g = self.inner.lock().unwrap();
        let key = g.by_report.get(id)?;
        g.by_key.get(key).cloned()
    }

    fn join(&self, target: &str, current_fingerprint: &ContentKey) -> EvidenceJoin {
        let g = self.inner.lock().unwrap();
        let Some(entries) = g.by_target.get(target) else {
            return EvidenceJoin {
                status: JoinStatus::NotMeasured,
                entry: None,
                report: None,
            };
        };
        for (key, fp) in entries.iter().rev() {
            if fp == current_fingerprint {
                if let Some((e, r)) = g.by_key.get(key) {
                    return EvidenceJoin {
                        status: JoinStatus::Matched,
                        entry: Some(e.clone()),
                        report: Some(r.clone()),
                    };
                }
            }
        }
        EvidenceJoin {
            status: JoinStatus::StaleForCurrentContent,
            entry: None,
            report: None,
        }
    }
}

/// 证据类型辅助：kind → 来源标签字符串。
pub fn kind_str(k: EvidenceKind) -> &'static str {
    match k {
        EvidenceKind::Computed => "computed",
        EvidenceKind::Measured => "measured",
        EvidenceKind::Judged => "judged",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strocasso_types::{CommitId, ReplayPolicy};

    fn entry(key: ContentKey, target: &str) -> EvidenceEntry {
        EvidenceEntry::new(
            key,
            target,
            EvidenceKind::Measured,
            "sketchclf_v2",
            Some(1),
            "object://e/1",
            CommitId::from("cm_0001"),
            ReplayPolicy::Recompute,
        )
        .unwrap()
    }

    #[test]
    fn join_matches_current_fingerprint_only() {
        let store = InMemoryEvidence::new();
        let fp1 = ContentKey::from_bytes(b"content-v1");
        let fp2 = ContentKey::from_bytes(b"content-v2");
        let key = ContentKey::from_bytes(b"full-key");
        let mut e = entry(key, "st_012");
        e.content_key = key;
        store
            .put(e, serde_json::json!({"report_id": "cr_1", "p": 0.7}), &fp1)
            .unwrap();

        assert_eq!(store.join("st_012", &fp1).status, JoinStatus::Matched);
        assert_eq!(
            store.join("st_012", &fp2).status,
            JoinStatus::StaleForCurrentContent
        );
        assert_eq!(store.join("st_999", &fp1).status, JoinStatus::NotMeasured);
        assert!(store.by_report(&ReportId::from("cr_1")).is_some());
    }
}
