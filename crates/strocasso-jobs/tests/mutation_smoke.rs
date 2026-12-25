//! C-05 jobs 装配集成：stale 时产物仍存档；mutation 块回写。

use serde_json::json;
use std::sync::Arc;
use strocasso_evidence::InMemoryEvidence;
use strocasso_fonts::StubMetrics;
use strocasso_gate::LocalGateStub;
use strocasso_jobs::JobManager;
use strocasso_kernel::{Kernel, MutationSpec, Op};
use strocasso_types::{ElementId, JobKind, MutationValidation};
use tokio::sync::Mutex;

#[tokio::test]
async fn mutation_job_stale_keeps_artifact() {
    let kernel = Kernel::new(
        strocasso_kernel::dag::empty_scene("s_mut", Default::default()),
        Arc::new(StubMetrics),
        Arc::new(InMemoryEvidence::new()),
        Arc::new(LocalGateStub::new()),
    );
    let kernel = Arc::new(Mutex::new(kernel));
    {
        let mut k = kernel.lock().await;
        k.apply_ops("u", "t", vec![serde_json::from_value(json!(
            {"op": "add_element", "id": "el_a", "role": "a", "at": {"x": 10, "y": 10}, "size": {"w": 50, "h": 50}}
        )).unwrap()], None, None).unwrap();
    }
    let base = kernel.lock().await.head();
    // 并发编辑闭包内元素 → base 过期且闭包已变。
    {
        let mut k = kernel.lock().await;
        k.apply_ops(
            "u",
            "edit",
            vec![serde_json::from_value(json!(
                {"op": "move", "id": "el_a", "dx": 5, "dy": 0}
            ))
            .unwrap()],
            None,
            None,
        )
        .unwrap();
    }
    let jm = JobManager::new();
    let pinned = MutationSpec {
        actor: "worker".into(),
        intent: "suppress".into(),
        base_commit: base,
        closure: vec![ElementId::from("el_a")],
        ops: vec![],
    };
    let id = jm
        .spawn_mutation(kernel.clone(), JobKind::Suppress, pinned, async {
            Ok((vec![] as Vec<Op>, json!({"artifact_ref": "stub://kept"})))
        })
        .await;
    // 等待完成
    let mut result = None;
    for _ in 0..50 {
        if let Some(r) = jm.result(&id).await {
            result = Some(r);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let r = result.expect("job completed");
    assert_eq!(r["validation"], "stale_rejected");
    assert_eq!(
        r["artifact"]["artifact_ref"], "stub://kept",
        "产物无论提交与否均存档"
    );
    let job = jm.status(&id).await.unwrap();
    let m = job.mutation.unwrap();
    assert_eq!(m.validation, Some(MutationValidation::StaleRejected));
    assert!(m.result_commit.is_none());
}
