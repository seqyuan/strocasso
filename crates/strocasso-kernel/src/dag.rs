//! commit DAG + head 单行 CAS（C-17：DAG 是内容权威）。
//! A0：内存实装；A2 换 rusqlite（对象先写 + head CAS）+ 内容寻址快照。

use std::collections::{BTreeMap, BTreeSet};
use strocasso_types::{
    Canvas, Commit, CommitId, ElementId, PinnedVersions, Scene, SceneId, Seeds, TxId,
};

#[derive(Debug, thiserror::Error)]
#[error("CAS conflict: branch head moved")]
pub struct CasConflict;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct CommitStore {
    commits: BTreeMap<CommitId, Commit>,
    /// commit → (scene 快照, anchors)。快照策略 A0 全量；A2 周期快照+增量链。
    snapshots: BTreeMap<CommitId, (Scene, BTreeSet<ElementId>)>,
    heads: BTreeMap<String, CommitId>,
    log: Vec<CommitId>,
    counter: u64,
}

impl CommitStore {
    pub fn new(mut root: Scene, pinned: PinnedVersions) -> Self {
        let mut store = Self {
            commits: BTreeMap::new(),
            snapshots: BTreeMap::new(),
            heads: BTreeMap::new(),
            log: Vec::new(),
            counter: 0,
        };
        let id = store.next_id();
        let hash = root.scene_hash().expect("root scene hash");
        root.head = Some(id.clone());
        let commit = Commit {
            commit_id: id.clone(),
            parents: vec![],
            branch: "main".into(),
            tx_id: None,
            scene_hash: hash,
            seeds: Seeds::default(),
            pinned_versions: pinned,
        };
        store.commits.insert(id.clone(), commit);
        store.snapshots.insert(id.clone(), (root, BTreeSet::new()));
        store.heads.insert("main".into(), id.clone());
        store.log.push(id);
        store
    }

    fn next_id(&mut self) -> CommitId {
        self.counter += 1;
        CommitId::from(format!("cm_{:04}", self.counter))
    }

    pub fn head(&self, branch: &str) -> Option<CommitId> {
        self.heads.get(branch).cloned()
    }

    pub fn commit(&self, id: &CommitId) -> Option<&Commit> {
        self.commits.get(id)
    }

    pub fn snapshot(&self, id: &CommitId) -> Option<&(Scene, BTreeSet<ElementId>)> {
        self.snapshots.get(id)
    }

    pub fn log(&self) -> &[CommitId] {
        &self.log
    }

    pub fn branches(&self) -> Vec<String> {
        self.heads.keys().cloned().collect()
    }

    /// 审稿 P10：持久化重建（rusqlite commits 表 + 快照文件 + head 表 → 内存 CommitStore）。
    pub fn from_parts(
        commits: BTreeMap<CommitId, Commit>,
        snapshots: BTreeMap<CommitId, (Scene, BTreeSet<ElementId>)>,
        heads: BTreeMap<String, CommitId>,
        log: Vec<CommitId>,
        counter: u64,
    ) -> Self {
        Self {
            commits,
            snapshots,
            heads,
            log,
            counter,
        }
    }

    pub fn commits(&self) -> &BTreeMap<CommitId, Commit> {
        &self.commits
    }
    pub fn snapshots(&self) -> &BTreeMap<CommitId, (Scene, BTreeSet<ElementId>)> {
        &self.snapshots
    }
    pub fn heads(&self) -> &BTreeMap<String, CommitId> {
        &self.heads
    }
    pub fn counter(&self) -> u64 {
        self.counter
    }

    /// 原子追加：expected 必须仍是该分支 head（单行 CAS 语义）。
    pub fn append(
        &mut self,
        branch: &str,
        expected: &CommitId,
        mut scene: Scene,
        anchors: BTreeSet<ElementId>,
        tx_id: TxId,
        pinned: PinnedVersions,
    ) -> Result<Commit, CasConflict> {
        if self.heads.get(branch) != Some(expected) {
            return Err(CasConflict);
        }
        let id = self.next_id();
        let hash = scene.scene_hash().map_err(|_| CasConflict)?;
        scene.head = Some(id.clone());
        scene.branch = branch.to_owned();
        let commit = Commit {
            commit_id: id.clone(),
            parents: vec![expected.clone()],
            branch: branch.to_owned(),
            tx_id: Some(tx_id),
            scene_hash: hash,
            seeds: Seeds::default(),
            pinned_versions: pinned,
        };
        self.commits.insert(id.clone(), commit.clone());
        self.snapshots.insert(id.clone(), (scene, anchors));
        self.heads.insert(branch.to_owned(), id.clone());
        self.log.push(id);
        Ok(commit)
    }

    /// 分支/回滚/采纳：移动 head（存在性校验）。
    pub fn move_head(&mut self, branch: &str, to: &CommitId) -> Result<(), CasConflict> {
        if !self.snapshots.contains_key(to) {
            return Err(CasConflict);
        }
        self.heads.insert(branch.to_owned(), to.clone());
        Ok(())
    }

    pub fn create_branch(&mut self, name: &str, from: &CommitId) -> Result<(), CasConflict> {
        if !self.snapshots.contains_key(from) || self.heads.contains_key(name) {
            return Err(CasConflict);
        }
        self.heads.insert(name.to_owned(), from.clone());
        Ok(())
    }
}

/// 场景 diff（changes_since_base / diff_commits）。
pub fn diff_scenes(a: &Scene, b: &Scene) -> strocasso_types::Diff {
    let added: Vec<String> = b
        .elements
        .keys()
        .filter(|k| !a.elements.contains_key(*k))
        .map(|k| k.to_string())
        .collect();
    let removed: Vec<String> = a
        .elements
        .keys()
        .filter(|k| !b.elements.contains_key(*k))
        .map(|k| k.to_string())
        .collect();
    let moved: Vec<String> = b
        .elements
        .iter()
        .filter(|(k, v)| {
            a.elements
                .get(*k)
                .map(|old| {
                    strocasso_types::canonical_bytes(old).ok()
                        != strocasso_types::canonical_bytes(v).ok()
                })
                .unwrap_or(false)
        })
        .map(|(k, _)| k.to_string())
        .collect();
    strocasso_types::Diff {
        added,
        removed,
        moved,
        affected_regions: vec![],
    }
}

/// 默认画布场景（测试/CLI 起点）。
pub fn empty_scene(id: &str, canvas: Canvas) -> Scene {
    Scene {
        scene_id: SceneId::from(id),
        head: None,
        branch: "main".into(),
        canvas,
        mode: Default::default(),
        process_visibility: Default::default(),
        layers: vec![
            "background".into(),
            "content".into(),
            "annotation".into(),
            "process".into(),
        ],
        elements: BTreeMap::new(),
        strokes: BTreeMap::new(),
        constraints: BTreeMap::new(),
        themes: BTreeMap::new(),
        economy: Default::default(),
        spatial_index: strocasso_types::SpatialIndexMeta {
            kind: "quadtree".into(),
            rebuilt_at: None,
        },
        semantic_index: BTreeMap::new(),
        process_archive: format!("archive/{id}.jsonl"),
        evidence_store: format!("evidence/{id}/"),
        dod: Default::default(),
    }
}
