//! 内容寻址文件证据库（A2 实装）：追加-only，原子写，重启可恢复。
//! 键 = content_key hex；TTL/归档策略后续（§19.30）。

use crate::{EvidenceError, EvidenceJoin, EvidenceStore, InMemoryEvidence};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use strocasso_types::{ContentKey, EvidenceEntry, ReportId};

#[derive(Serialize, Deserialize)]
struct Stored {
    entry: EvidenceEntry,
    report: Value,
    fingerprint: ContentKey,
}

pub struct FsEvidenceStore {
    root: PathBuf,
    mem: InMemoryEvidence,
}

impl FsEvidenceStore {
    pub fn open(root: PathBuf) -> Result<Self, EvidenceError> {
        std::fs::create_dir_all(&root).map_err(|_| EvidenceError::Unavailable)?;
        let mem = InMemoryEvidence::new();
        let mut entries: Vec<_> = std::fs::read_dir(&root)
            .map_err(|_| EvidenceError::Unavailable)?
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().map(|x| x == "json").unwrap_or(false))
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let bytes = std::fs::read(e.path()).map_err(|_| EvidenceError::Unavailable)?;
            let s: Stored =
                serde_json::from_slice(&bytes).map_err(|_| EvidenceError::Unavailable)?;
            mem.put(s.entry, s.report, &s.fingerprint)?;
        }
        Ok(Self { root, mem })
    }
}

impl EvidenceStore for FsEvidenceStore {
    fn put(
        &self,
        entry: EvidenceEntry,
        report: Value,
        target_fingerprint: &ContentKey,
    ) -> Result<(), EvidenceError> {
        self.mem
            .put(entry.clone(), report.clone(), target_fingerprint)?;
        let s = Stored {
            entry: entry.clone(),
            report,
            fingerprint: *target_fingerprint,
        };
        let path = self
            .root
            .join(format!("{}.json", entry.content_key.to_hex()));
        let tmp = self
            .root
            .join(format!("{}.json.tmp", entry.content_key.to_hex()));
        std::fs::write(&tmp, serde_json::to_vec_pretty(&s).unwrap())
            .map_err(|_| EvidenceError::Unavailable)?;
        std::fs::rename(&tmp, &path).map_err(|_| EvidenceError::Unavailable)?;
        Ok(())
    }

    fn get(&self, key: &ContentKey) -> Option<EvidenceEntry> {
        self.mem.get(key)
    }

    fn report(&self, key: &ContentKey) -> Option<Value> {
        self.mem.report(key)
    }

    fn by_report(&self, id: &ReportId) -> Option<(EvidenceEntry, Value)> {
        self.mem.by_report(id)
    }

    fn join(&self, target: &str, current_fingerprint: &ContentKey) -> EvidenceJoin {
        self.mem.join(target, current_fingerprint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strocasso_types::{CommitId, EvidenceKind, ReplayPolicy};

    #[test]
    fn fs_append_only_and_reopen() {
        let dir = std::env::temp_dir().join(format!("strocasso_ev_{}", std::process::id()));
        let store = FsEvidenceStore::open(dir.clone()).unwrap();
        let fp = ContentKey::from_bytes(b"content");
        let key = ContentKey::from_bytes(b"key1");
        let entry = EvidenceEntry::new(
            key,
            "st_1",
            EvidenceKind::Measured,
            "clf_v1",
            Some(1),
            "object://e/1",
            CommitId::from("cm_1"),
            ReplayPolicy::Recompute,
        )
        .unwrap();
        store
            .put(entry, serde_json::json!({"report_id": "cr_1"}), &fp)
            .unwrap();
        assert!(dir.join(format!("{}.json", key.to_hex())).exists());
        // 重启恢复
        let store2 = FsEvidenceStore::open(dir.clone()).unwrap();
        assert_eq!(store2.join("st_1", &fp).status, crate::JoinStatus::Matched);
        assert!(store2.by_report(&ReportId::from("cr_1")).is_some());
        std::fs::remove_dir_all(&dir).ok();
    }
}
