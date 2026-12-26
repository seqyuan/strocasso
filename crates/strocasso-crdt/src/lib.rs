//! # strocasso-crdt
//!
//! 服务端 Loro CRDT 合并引擎（审稿 P8.2）。多客户端并发笔触编辑的**收敛层**：
//! 各 peer 持本地 LoroDoc，编辑产生 update，互相 import 后确定性收敛。
//!
//! **权威边界（C-17）**：本 crate 是合并引擎，不是内容权威。commit DAG 仍是唯一权威；
//! 收敛后的 stroke 经既有 apply 路径提交。把 CRDT 提升为权威写路径（替代 flock 单写者，
//! open_questions #9 终态）需 ADR 决策——本批仅交付合并基础与收敛证明。
//!
//! 合并语义：stroke 以 id 为键存于 LoroMap，值为 stroke canonical JSON。
//! 不同 stroke 并发编辑 → 都保留；同一 stroke 并发编辑 → Loro LWW 确定性裁决。

use loro::LoroDoc;
use serde_json::Value;
use strocasso_types::Stroke;

#[derive(Debug, thiserror::Error)]
pub enum CrdtError {
    #[error("loro: {0}")]
    Loro(String),
    #[error("serde: {0}")]
    Serde(String),
}

/// 笔触 CRDT 文档。线程内使用（LoroDoc 非 Sync）；服务端每会话一个。
pub struct StrokeCrdt {
    doc: LoroDoc,
}

impl Default for StrokeCrdt {
    fn default() -> Self {
        Self::new()
    }
}

impl StrokeCrdt {
    pub fn new() -> Self {
        Self {
            doc: LoroDoc::new(),
        }
    }

    /// 设置 peer id（并发裁决的确定性 tiebreak）。
    pub fn set_peer_id(&self, id: u64) -> Result<(), CrdtError> {
        self.doc
            .set_peer_id(id)
            .map_err(|e| CrdtError::Loro(e.to_string()))
    }

    pub fn put_stroke(&self, st: &Stroke) -> Result<(), CrdtError> {
        let map = self.doc.get_map("strokes");
        let v = serde_json::to_value(st).map_err(|e| CrdtError::Serde(e.to_string()))?;
        map.insert(&st.id.0, v)
            .map_err(|e| CrdtError::Loro(e.to_string()))?;
        Ok(())
    }

    pub fn remove_stroke(&self, id: &str) -> Result<(), CrdtError> {
        let map = self.doc.get_map("strokes");
        map.delete(id).map_err(|e| CrdtError::Loro(e.to_string()))?;
        Ok(())
    }

    /// 物化合并后的 stroke（按 id 排序，确定性）。
    pub fn strokes(&self) -> Vec<Stroke> {
        let map = self.doc.get_map("strokes");
        let deep = map.get_deep_value();
        let json = serde_json::to_value(deep).unwrap_or(Value::Null);
        let mut out = Vec::new();
        if let Value::Object(m) = json {
            for (_k, v) in m {
                if let Ok(st) = serde_json::from_value::<Stroke>(v) {
                    out.push(st);
                }
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// 导出全量快照（同步用）。
    pub fn export_snapshot(&self) -> Result<Vec<u8>, CrdtError> {
        self.doc
            .export(loro::ExportMode::Snapshot)
            .map_err(|e| CrdtError::Loro(e.to_string()))
    }

    /// 导入对端快照/update（合并）。
    pub fn import(&self, bytes: &[u8]) -> Result<(), CrdtError> {
        self.doc
            .import(bytes)
            .map_err(|e| CrdtError::Loro(e.to_string()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strocasso_types::*;

    fn stroke(id: &str, x: f64) -> Stroke {
        Stroke {
            id: StrokeId::from(id),
            geometry: Geometry {
                kind: GeometryKind::Polyline,
                control_points: vec![[x, 0.1], [x + 0.1, 0.8]],
                closure: Closure::Open,
            },
            dynamics: Dynamics::default(),
            brush: Brush::default(),
            style: StrokeStyle::default(),
            primitive: None,
            detached: false,
            semantic_candidates: vec![],
            intent: StrokeIntent::default(),
            economy_cost: EconomyCost::default(),
            state: StrokeState::default(),
            layer: "content".into(),
            z: 0,
            parent: None,
            provenance: Provenance::default(),
        }
    }

    /// 收敛证明：两 peer 并发编辑不同 stroke，互导快照后状态一致。
    #[test]
    fn concurrent_edits_converge() {
        let a = StrokeCrdt::new();
        a.set_peer_id(1).unwrap();
        let b = StrokeCrdt::new();
        b.set_peer_id(2).unwrap();
        // 共同起点
        a.put_stroke(&stroke("base", 0.0)).unwrap();
        b.import(&a.export_snapshot().unwrap()).unwrap();
        // 并发：a 加 s_a，b 加 s_b（互不知晓）
        a.put_stroke(&stroke("s_a", 0.2)).unwrap();
        b.put_stroke(&stroke("s_b", 0.4)).unwrap();
        // 互相合并
        a.import(&b.export_snapshot().unwrap()).unwrap();
        b.import(&a.export_snapshot().unwrap()).unwrap();
        let sa = a.strokes();
        let sb = b.strokes();
        assert_eq!(sa.len(), 3, "base + s_a + s_b");
        assert_eq!(
            serde_json::to_value(&sa).unwrap(),
            serde_json::to_value(&sb).unwrap(),
            "两 peer 收敛到同一状态"
        );
        let ids: Vec<&str> = sa.iter().map(|s| s.id.0.as_str()).collect();
        assert_eq!(ids, vec!["base", "s_a", "s_b"]);
    }

    /// 同一 stroke 并发编辑 → LWW 确定性裁决（两 peer 一致）。
    #[test]
    fn concurrent_same_stroke_lww_consistent() {
        let a = StrokeCrdt::new();
        a.set_peer_id(1).unwrap();
        let b = StrokeCrdt::new();
        b.set_peer_id(2).unwrap();
        a.put_stroke(&stroke("dup", 0.0)).unwrap();
        b.import(&a.export_snapshot().unwrap()).unwrap();
        a.put_stroke(&stroke("dup", 0.3)).unwrap();
        b.put_stroke(&stroke("dup", 0.6)).unwrap();
        a.import(&b.export_snapshot().unwrap()).unwrap();
        b.import(&a.export_snapshot().unwrap()).unwrap();
        assert_eq!(
            serde_json::to_value(a.strokes()).unwrap(),
            serde_json::to_value(b.strokes()).unwrap(),
            "同键并发裁决一致"
        );
        assert_eq!(a.strokes().len(), 1);
    }
}
