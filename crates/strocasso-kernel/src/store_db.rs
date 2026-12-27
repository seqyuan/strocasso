//! 审稿 P10/P11（#9 终态，ADR-0009 A）：redb 纯 Rust 持久化存储。
//!
//! head 行级 CAS + commits/meta 表 + 每 commit 快照文件，替代 state.json 整文件。
//!
//! **并发模型（P11.1 修正）**：redb 对同一文件是**单进程独占锁**（非跨进程 MVCC）。
//! 多写者靠「短开短关 + bounded retry 退避」轮流取锁（open 对 DatabaseAlreadyOpen 重试）；
//! serve watcher 先 stat mtime，未变不 open（避免锁风暴）。flock 已移除（P11）。
//!
//! **引擎选择**：redb（纯 Rust）而非 rusqlite——bundled sqlite 需 x86_64-linux-musl-gcc
//! （本机缺），redb 零 C 依赖保 musl 静态（#15）。#9 意图（持久 head CAS + 嵌入式单文件）不变。
//!
//! 权威边界（C-17）：commit DAG 仍是内容权威；meta.redb 是其持久表示，快照文件不可变。

use crate::chart::ExpansionRec;
use crate::dag::CommitStore;
use crate::error::KernelError;
use crate::TxResult;
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use strocasso_types::{Commit, CommitId, ElementId, IdempotencyKey, Rect, Scene};

const HEAD: TableDefinition<&str, &str> = TableDefinition::new("head");
const COMMITS: TableDefinition<&str, &str> = TableDefinition::new("commits");
const META: TableDefinition<&str, &str> = TableDefinition::new("meta");

/// 工作态（非 commit 内容）：当前 scene/anchors/幂等/计数/上次解/图表展开。
#[derive(Serialize, Deserialize)]
pub struct WorkState {
    pub scene: Scene,
    pub anchors: BTreeSet<ElementId>,
    pub dedup: Vec<(IdempotencyKey, TxResult)>,
    pub tx_counter: u64,
    pub touched: BTreeSet<ElementId>,
    pub values: BTreeMap<ElementId, Rect>,
    pub expansions: BTreeMap<ElementId, ExpansionRec>,
    pub commit_counter: u64,
    /// redo 栈（rollback/undo_last 记录被撤销的 head；apply_ops 新提交清空）。
    #[serde(default)]
    pub redo_stack: Vec<CommitId>,
}

pub struct Loaded {
    pub work: WorkState,
    pub store: CommitStore,
}

fn err(e: impl std::fmt::Display) -> KernelError {
    KernelError::Unsupported(e.to_string())
}

fn db_path(dir: &Path) -> std::path::PathBuf {
    dir.join("meta.redb")
}

/// 打开 redb（不存在则建）。审稿 P11.1：redb 单进程独占锁（非跨进程 MVCC）——
/// 短开短关 + bounded retry 退避，让 serve watcher / CLI / MCP 跨进程轮流取锁。
/// DatabaseAlreadyOpen → 退避重试（5→40ms，最多 ~80 次）；其他错误直返。
pub fn open(dir: &Path) -> Result<Database, KernelError> {
    std::fs::create_dir_all(dir).map_err(err)?;
    let path = db_path(dir);
    let mut delay_ms = 5u64;
    for attempt in 0..80 {
        match Database::create(&path) {
            Ok(db) => return Ok(db),
            Err(redb::DatabaseError::DatabaseAlreadyOpen) if attempt < 79 => {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                delay_ms = (delay_ms + 5).min(40);
            }
            Err(e) => return Err(err(e)),
        }
    }
    Err(KernelError::Unsupported(
        "redb busy: Database already open (retry exhausted)".into(),
    ))
}

/// 持久化：快照文件（不可变）+ commits/head/meta 单事务。
pub fn save(dir: &Path, work: &WorkState, store: &CommitStore) -> Result<(), KernelError> {
    let snap_dir = dir.join("snapshots");
    std::fs::create_dir_all(&snap_dir).map_err(err)?;
    for (id, snap) in store.snapshots() {
        let p = snap_dir.join(format!("{}.json", id.0));
        if !p.exists() {
            let bytes = serde_json::to_vec(snap).map_err(err)?;
            let tmp = p.with_extension("json.tmp");
            std::fs::write(&tmp, bytes).map_err(err)?;
            std::fs::rename(&tmp, &p).map_err(err)?;
        }
    }
    let db = open(dir)?;
    let log_json = serde_json::to_string(store.log()).map_err(err)?;
    let ws_json = serde_json::to_string(work).map_err(err)?;
    let txn = db.begin_write().map_err(err)?;
    // 全量重写 commits/head（A0 规模可接受；保证与内存 store 精确一致）。
    txn.delete_table(COMMITS).map_err(err)?;
    txn.delete_table(HEAD).map_err(err)?;
    {
        let mut ct = txn.open_table(COMMITS).map_err(err)?;
        for (id, commit) in store.commits() {
            let data = serde_json::to_string(commit).map_err(err)?;
            ct.insert(id.0.as_str(), data.as_str()).map_err(err)?;
        }
        let mut ht = txn.open_table(HEAD).map_err(err)?;
        for (branch, id) in store.heads() {
            ht.insert(branch.as_str(), id.0.as_str()).map_err(err)?;
        }
        let mut mt = txn.open_table(META).map_err(err)?;
        mt.insert("workstate", ws_json.as_str()).map_err(err)?;
        mt.insert("log", log_json.as_str()).map_err(err)?;
    }
    txn.commit().map_err(err)?;
    Ok(())
}

/// 读取：meta + commits 表 + head 表 + 快照文件 → 重建 CommitStore。
pub fn load(dir: &Path) -> Result<Loaded, KernelError> {
    let db = open(dir)?;
    let txn = db.begin_read().map_err(err)?;
    let mt = txn.open_table(META).map_err(err)?;
    let ws = mt
        .get("workstate")
        .map_err(err)?
        .ok_or_else(|| KernelError::Unsupported("missing workstate".into()))?
        .value()
        .to_string();
    let work: WorkState = serde_json::from_str(&ws).map_err(err)?;
    let log_json = mt
        .get("log")
        .map_err(err)?
        .ok_or_else(|| KernelError::Unsupported("missing log".into()))?
        .value()
        .to_string();
    let log: Vec<CommitId> = serde_json::from_str(&log_json).map_err(err)?;

    let mut commits = BTreeMap::new();
    let ct = txn.open_table(COMMITS).map_err(err)?;
    for entry in ct.iter().map_err(err)? {
        let (k, v) = entry.map_err(err)?;
        let commit: Commit = serde_json::from_str(v.value()).map_err(err)?;
        commits.insert(CommitId::from(k.value().to_string()), commit);
    }
    let mut heads = BTreeMap::new();
    let ht = txn.open_table(HEAD).map_err(err)?;
    for entry in ht.iter().map_err(err)? {
        let (k, v) = entry.map_err(err)?;
        heads.insert(k.value().to_string(), CommitId::from(v.value().to_string()));
    }
    drop(txn);

    let mut snapshots = BTreeMap::new();
    let snap_dir = dir.join("snapshots");
    for id in commits.keys() {
        let p = snap_dir.join(format!("{}.json", id.0));
        let bytes = std::fs::read(&p).map_err(err)?;
        let snap: (Scene, BTreeSet<ElementId>) = serde_json::from_slice(&bytes).map_err(err)?;
        snapshots.insert(id.clone(), snap);
    }
    let store = CommitStore::from_parts(commits, snapshots, heads, log, work.commit_counter);
    Ok(Loaded { work, store })
}

/// 持久 head 行级 CAS（#9 终态核心）：仅当 expected 仍是 head 才推进。返回是否成功。
pub fn cas_head(
    db: &Database,
    branch: &str,
    expected: &CommitId,
    new: &CommitId,
) -> Result<bool, KernelError> {
    let txn = db.begin_write().map_err(err)?;
    let ok = {
        let mut ht = txn.open_table(HEAD).map_err(err)?;
        let cur = ht.get(branch).map_err(err)?.map(|g| g.value().to_string());
        if cur.as_deref() != Some(expected.0.as_str()) {
            false
        } else {
            ht.insert(branch, new.0.as_str()).map_err(err)?;
            true
        }
    };
    if ok {
        txn.commit().map_err(err)?;
    }
    Ok(ok)
}

/// 审稿 P11：多写者 CAS 提交——仅当 durable head == expected 才写入全量状态。
/// redb 写事务跨进程序列化（替代 flock）；CAS 失败 → 调用方 reload + retry-on-stale。
pub fn save_cas(
    dir: &Path,
    expected: &CommitId,
    work: &WorkState,
    store: &CommitStore,
) -> Result<bool, KernelError> {
    let snap_dir = dir.join("snapshots");
    std::fs::create_dir_all(&snap_dir).map_err(err)?;
    for (id, snap) in store.snapshots() {
        let p = snap_dir.join(format!("{}.json", id.0));
        if !p.exists() {
            let bytes = serde_json::to_vec(snap).map_err(err)?;
            let tmp = p.with_extension("json.tmp");
            std::fs::write(&tmp, bytes).map_err(err)?;
            std::fs::rename(&tmp, &p).map_err(err)?;
        }
    }
    let db = open(dir)?;
    let log_json = serde_json::to_string(store.log()).map_err(err)?;
    let ws_json = serde_json::to_string(work).map_err(err)?;
    let txn = db.begin_write().map_err(err)?;
    let ok = {
        let ht = txn.open_table(HEAD).map_err(err)?;
        let cur = ht.get("main").map_err(err)?.map(|g| g.value().to_string());
        cur.as_deref() == Some(expected.0.as_str())
    };
    if !ok {
        return Ok(false); // drop txn → abort
    }
    txn.delete_table(COMMITS).map_err(err)?;
    txn.delete_table(HEAD).map_err(err)?;
    {
        let mut ct = txn.open_table(COMMITS).map_err(err)?;
        for (id, commit) in store.commits() {
            let data = serde_json::to_string(commit).map_err(err)?;
            ct.insert(id.0.as_str(), data.as_str()).map_err(err)?;
        }
        let mut ht = txn.open_table(HEAD).map_err(err)?;
        for (branch, id) in store.heads() {
            ht.insert(branch.as_str(), id.0.as_str()).map_err(err)?;
        }
        let mut mt = txn.open_table(META).map_err(err)?;
        mt.insert("workstate", ws_json.as_str()).map_err(err)?;
        mt.insert("log", log_json.as_str()).map_err(err)?;
    }
    txn.commit().map_err(err)?;
    Ok(true)
}

/// 审稿 P11：读 durable head（serve watcher 用）。
pub fn durable_head(dir: &Path) -> Result<Option<CommitId>, KernelError> {
    if !db_path(dir).exists() {
        return Ok(None);
    }
    let db = open(dir)?;
    let txn = db.begin_read().map_err(err)?;
    let ht = txn.open_table(HEAD).map_err(err)?;
    let h = ht
        .get("main")
        .map_err(err)?
        .map(|g| CommitId::from(g.value().to_string()));
    Ok(h)
}

/// 存量 state.json → redb 迁移（meta.redb 不存在时）。迁移后 state.json 改名留档。
pub fn migrate_state_json(dir: &Path) -> Result<bool, KernelError> {
    let sj = dir.join("state.json");
    if !sj.exists() || db_path(dir).exists() {
        return Ok(false);
    }
    #[derive(Deserialize)]
    struct Persisted {
        scene: Scene,
        anchors: BTreeSet<ElementId>,
        store: CommitStore,
        dedup: Vec<(IdempotencyKey, TxResult)>,
        tx_counter: u64,
        touched: BTreeSet<ElementId>,
        values: BTreeMap<ElementId, Rect>,
        expansions: BTreeMap<ElementId, ExpansionRec>,
    }
    let bytes = std::fs::read(&sj).map_err(err)?;
    let p: Persisted = serde_json::from_slice(&bytes).map_err(err)?;
    let work = WorkState {
        scene: p.scene,
        anchors: p.anchors,
        dedup: p.dedup,
        tx_counter: p.tx_counter,
        touched: p.touched,
        values: p.values,
        expansions: p.expansions,
        commit_counter: p.store.counter(),
        redo_stack: vec![],
    };
    save(dir, &work, &p.store)?;
    std::fs::rename(&sj, dir.join("state.json.migrated")).map_err(err)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dag::{self, CommitStore};
    use strocasso_types::{Canvas, PinnedVersions, TxId};

    /// 审稿 P10：head 行级 CAS——expected 匹配才推进，冲突拒绝。
    #[test]
    fn cas_head_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let db = open(dir.path()).unwrap();
        let c1 = CommitId::from("cm_0001");
        let c2 = CommitId::from("cm_0002");
        let c3 = CommitId::from("cm_0003");
        let txn = db.begin_write().unwrap();
        {
            let mut ht = txn.open_table(HEAD).unwrap();
            ht.insert("main", c1.0.as_str()).unwrap();
        }
        txn.commit().unwrap();
        assert!(!cas_head(&db, "main", &c2, &c3).unwrap(), "expected 不匹配");
        assert!(
            cas_head(&db, "main", &c1, &c2).unwrap(),
            "expected 匹配推进"
        );
        assert!(
            !cas_head(&db, "main", &c1, &c3).unwrap(),
            "head 已移旧 expected 失败"
        );
    }

    /// 审稿 P10：save→load 往返重建 commits/heads/快照。
    #[test]
    fn save_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let scene = dag::empty_scene("s_rt", Canvas::default());
        let mut store = CommitStore::new(scene.clone(), PinnedVersions::default());
        let head = store.head("main").unwrap();
        let mut scene2 = scene.clone();
        scene2.canvas.w = 999.0;
        let c = store
            .append(
                "main",
                &head,
                scene2,
                BTreeSet::new(),
                TxId::from("tx_1"),
                PinnedVersions::default(),
            )
            .unwrap();
        let work = WorkState {
            scene,
            anchors: BTreeSet::new(),
            dedup: vec![],
            tx_counter: 1,
            touched: BTreeSet::new(),
            values: BTreeMap::new(),
            expansions: BTreeMap::new(),
            commit_counter: store.counter(),
            redo_stack: vec![],
        };
        save(dir.path(), &work, &store).unwrap();
        let loaded = load(dir.path()).unwrap();
        assert_eq!(loaded.store.head("main"), Some(c.commit_id.clone()));
        assert_eq!(loaded.store.log().len(), 2);
        assert_eq!(
            loaded.store.snapshot(&c.commit_id).unwrap().0.canvas.w,
            999.0
        );
        assert_eq!(loaded.work.tx_counter, 1);
    }

    /// 审稿 P10：存量 state.json 迁移到 redb（幂等）。
    #[test]
    fn migrate_state_json_to_redb() {
        let dir = tempfile::tempdir().unwrap();
        let scene = dag::empty_scene("s_mig", Canvas::default());
        let store = CommitStore::new(scene.clone(), PinnedVersions::default());
        let head = store.head("main").unwrap();
        let persisted = serde_json::json!({
            "scene": scene, "anchors": [], "store": store, "dedup": [],
            "tx_counter": 0, "touched": [], "values": {}, "expansions": {}
        });
        std::fs::write(
            dir.path().join("state.json"),
            serde_json::to_vec(&persisted).unwrap(),
        )
        .unwrap();
        assert!(migrate_state_json(dir.path()).unwrap());
        assert!(db_path(dir.path()).exists());
        assert!(!dir.path().join("state.json").exists());
        let loaded = load(dir.path()).unwrap();
        assert_eq!(loaded.store.head("main"), Some(head));
        assert!(!migrate_state_json(dir.path()).unwrap(), "二次迁移幂等");
    }

    /// 审稿 P11.1：redb 独占锁 contention——open 应 bounded retry，持锁者释放后成功。
    #[test]
    fn open_retries_on_contention() {
        let dir = tempfile::tempdir().unwrap();
        let db = open(dir.path()).unwrap(); // 持锁
        let dir2 = dir.path().to_path_buf();
        let h = std::thread::spawn(move || open(&dir2).unwrap()); // 重试等待
        std::thread::sleep(std::time::Duration::from_millis(60));
        drop(db); // 释放
        let db2 = h.join().unwrap(); // 重试后成功
        drop(db2);
    }
}
