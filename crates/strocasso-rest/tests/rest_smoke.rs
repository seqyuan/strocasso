//! REST/WS 集成测试：apply/describe/手势/WS 事件/render job。

use futures_util::StreamExt;
use serde_json::{json, Value};
use std::sync::Arc;
use strocasso_evidence::InMemoryEvidence;
use strocasso_fonts::StubMetrics;
use strocasso_gate::LocalGateStub;
use strocasso_jobs::JobManager;
use strocasso_kernel::Kernel;
use strocasso_render::HeadlessRenderer;
use strocasso_rest::{router, wire_events, RestState};

async fn setup() -> (String, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().to_path_buf();
    let gate = Arc::new(LocalGateStub::new());
    let jobs = JobManager::new();
    let kernel = Kernel::new(
        strocasso_kernel::dag::empty_scene("s_rest", Default::default()),
        Arc::new(StubMetrics),
        Arc::new(InMemoryEvidence::new()),
        gate.clone(),
    );
    let kernel = wire_events(kernel, &jobs);
    kernel.save(&store).unwrap();
    let state = RestState {
        kernel: Arc::new(tokio::sync::Mutex::new(kernel)),
        gate,
        jobs,
        store,
        renderer: Arc::new(HeadlessRenderer::new()),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router(state)).await.unwrap();
    });
    (format!("http://{addr}"), dir)
}

#[tokio::test]
async fn rest_apply_gesture_ws_render() {
    let (base, _dir) = setup().await;
    let client = reqwest::Client::new();

    // apply_ops
    let r: Value = client
        .post(format!("{base}/apply_ops"))
        .json(&json!({"actor": "llm_actor", "intent": "t",
            "ops": [{"op": "add_element", "id": "el_a", "role": "box", "type": "shape",
                     "size": {"w": 200, "h": 100}, "at": {"x": 100, "y": 100}}]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r["status"], "committed");

    // describe
    let d: Value = client
        .get(format!("{base}/describe?lod=full"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(d["elements"].as_array().unwrap().len(), 1);
    assert_eq!(d["canvas"]["w"], 1200.0, "describe 暴露 canvas（P1.4）");

    // WS 订阅
    let ws_url = base.replace("http://", "ws://") + "/events";
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_url).await.unwrap();

    // 手势：begin → 5 preview → end（单 commit）
    let g: Value = client
        .post(format!("{base}/gestures/begin"))
        .json(&json!({"actor": "canvas_user", "element": "el_a"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let gid = g["gesture_id"].as_str().unwrap().to_string();
    for i in 1..=5 {
        let _: Value = client
            .post(format!("{base}/gestures/preview"))
            .json(&json!({"gesture_id": gid, "dx": i as f64 * 10.0, "dy": 0.0}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    }
    let info: Value = client
        .get(format!("{base}/scene_info"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(info["head"], "cm_0002", "预览不移动 head");
    let end: Value = client
        .post(format!("{base}/gestures/end"))
        .json(&json!({"gesture_id": gid}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(end["status"], "committed");
    let info2: Value = client
        .get(format!("{base}/scene_info"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(info2["head"], "cm_0003", "一次手势一个 commit");

    // WS 收到 committed 事件
    let mut got_commit = false;
    for _ in 0..30 {
        if let Some(Ok(tokio_tungstenite::tungstenite::Message::Text(t))) = ws.next().await {
            let e: Value = serde_json::from_str(&t).unwrap();
            if e["event"] == "committed" {
                got_commit = true;
                break;
            }
        }
    }
    assert!(got_commit, "WS 推送 committed");

    // render job
    let j: Value = client
        .post(format!("{base}/render"))
        .json(&json!({"mode": "formal"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let jid = j["job_id"].as_str().unwrap().to_string();
    let mut done = false;
    for _ in 0..50 {
        let s: Value = client
            .get(format!("{base}/jobs/{jid}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if s["job"]["status"] == "succeeded" {
            assert!(s["result"]["png_base64"].as_str().unwrap().len() > 100);
            done = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(done, "render job 完成");

    // 画布页
    let page = client
        .get(format!("{base}/"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(page.contains("Strocasso Canvas"));
}

/// 实时成像接线：draft 快显 job 可产出 PNG；画布页含 draft→formal 管线标记。
#[tokio::test]
async fn canvas_realtime_paint_wiring() {
    let (base, _dir) = setup().await;
    let client = reqwest::Client::new();

    let _: Value = client
        .post(format!("{base}/apply_ops"))
        .json(&json!({"actor": "llm_actor", "intent": "t",
            "ops": [{"op": "add_element", "id": "el_a", "role": "box", "type": "shape",
                     "size": {"w": 200, "h": 100}, "at": {"x": 100, "y": 100}}]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // draft 模式（commit 后快显路径）
    let j: Value = client
        .post(format!("{base}/render"))
        .json(&json!({"mode": "draft"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let jid = j["job_id"].as_str().unwrap().to_string();
    let mut png = String::new();
    for _ in 0..50 {
        let s: Value = client
            .get(format!("{base}/jobs/{jid}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if s["job"]["status"] == "succeeded" {
            png = s["result"]["png_base64"].as_str().unwrap().to_string();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(png.len() > 100, "draft render job 产出 PNG");

    // 画布页含实时成像管线（draft 快显 + 静默 formal + base64 贴图）
    let page = client
        .get(format!("{base}/"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    for marker in [
        "scheduleRender",
        "pumpRender",
        "pokeIdle",
        "data:image/png;base64,",
        "scheduleRender('draft')",
        "scheduleRender('formal')",
    ] {
        assert!(page.contains(marker), "画布页缺少接线标记: {marker}");
    }
}

/// 持久化失败不得把已成功的 commit 变成 500（内存权威，磁盘失败可闻报警）。
#[tokio::test]
async fn persist_failure_does_not_fail_commit() {
    // store 指向普通文件之下 → mkdir/save 必败
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"x").unwrap();
    let store = blocker.join("store");

    let gate = Arc::new(LocalGateStub::new());
    let jobs = JobManager::new();
    let kernel = Kernel::new(
        strocasso_kernel::dag::empty_scene("s_persist", Default::default()),
        Arc::new(StubMetrics),
        Arc::new(InMemoryEvidence::new()),
        gate.clone(),
    );
    let kernel = wire_events(kernel, &jobs);
    let state = RestState {
        kernel: Arc::new(tokio::sync::Mutex::new(kernel)),
        gate,
        jobs,
        store,
        renderer: Arc::new(HeadlessRenderer::new()),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router(state)).await.unwrap();
    });
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{base}/apply_ops"))
        .json(&json!({"actor": "llm_actor", "intent": "t",
            "ops": [{"op": "add_element", "id": "el_a", "role": "box", "type": "shape",
                     "size": {"w": 200, "h": 100}, "at": {"x": 100, "y": 100}}]}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "磁盘失败不得吞掉已成功的 commit");
    let r: Value = resp.json().await.unwrap();
    assert_eq!(r["status"], "committed");
}

/// 审稿 P5.3/P5.4：REST apply 回显 + describe include_computed + /critique 同步。
#[tokio::test]
async fn rest_preview_critique_describe_computed() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().to_path_buf();
    let gate = Arc::new(LocalGateStub::new());
    let jobs = JobManager::new();
    let kernel = Kernel::new(
        strocasso_kernel::dag::empty_scene("s_p5", Default::default()),
        Arc::new(StubMetrics),
        Arc::new(InMemoryEvidence::new()),
        gate.clone(),
    )
    .with_render(Arc::new(HeadlessRenderer::new()))
    .with_critic(Arc::new(strocasso_types::StubCritic));
    let kernel = wire_events(kernel, &jobs);
    kernel.save(&store).unwrap();
    let state = RestState {
        kernel: Arc::new(tokio::sync::Mutex::new(kernel)),
        gate,
        jobs,
        store,
        renderer: Arc::new(HeadlessRenderer::new()),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router(state)).await.unwrap();
    });
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    // apply + preview
    let r: Value = client
        .post(format!("{base}/apply_ops"))
        .json(&json!({"actor": "a", "preview": true, "ops": [
            {"op": "add_stroke", "stroke": {
                "id": "st_r",
                "geometry": {"type": "polyline", "control_points": [[0.2,0.2],[0.8,0.8]], "closure": "open"},
                "semantic_candidates": [{"role": "line", "plausibility": 0.9}]}}]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r["status"], "committed", "apply: {r}");
    assert!(r["preview_png_base64"].as_str().is_some(), "REST preview");

    // describe include_computed + 笔触摘要
    let d: Value = client
        .get(format!("{base}/describe?lod=full&include_computed=true"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(d["strokes"][0]["bbox_norm"].is_array(), "stroke summary");
    assert_eq!(d["strokes"][0]["color"], "#141414");

    // /critique 同步（stub）
    let c: Value = client
        .post(format!("{base}/critique"))
        .json(&json!({"target": "st_r", "loop": "inner"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(c.get("error").is_none(), "critique: {c}");
}

/// 审稿 P6.4：/commits 日志 + 按历史 commit 渲染（回放）。
#[tokio::test]
async fn rest_replay_commits_and_render_at() {
    let (base, _dir) = setup().await;
    let client = reqwest::Client::new();
    for id in ["el_a", "el_b"] {
        let r: Value = client
            .post(format!("{base}/apply_ops"))
            .json(&json!({"actor":"a","ops":[
                {"op":"add_element","id":id,"role":"box","type":"shape",
                 "size":{"w":100,"h":100},"at":{"x":10,"y":10}}]}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(r["status"], "committed");
    }
    let c: Value = client
        .get(format!("{base}/commits"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let commits = c["commits"].as_array().unwrap();
    assert!(commits.len() >= 3, "root + 2 commits: {c}");
    let first = commits[0].as_str().unwrap();
    let j: Value = client
        .post(format!("{base}/render"))
        .json(&json!({"mode":"formal","commit":first}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let jid = j["job_id"].as_str().unwrap();
    let mut png = None;
    for _ in 0..100 {
        let s: Value = client
            .get(format!("{base}/jobs/{jid}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if s["job"]["status"] == "succeeded" {
            png = s["result"]["png_base64"].as_str().map(|x| x.to_string());
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(png.is_some(), "render at commit produced png");
    let e: Value = client
        .post(format!("{base}/render"))
        .json(&json!({"commit":"cm_nope"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(e.get("error").is_some(), "unknown commit rejected");
}

/// 审稿 P7.1/P7.2/P7.3：SSE 事件流推送 stroke_delta + render_ready（agent 实时通道）。
#[tokio::test]
async fn rest_sse_streams_stroke_delta_and_render_ready() {
    use futures_util::StreamExt;
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().to_path_buf();
    let gate = Arc::new(LocalGateStub::new());
    let jobs = JobManager::new();
    let kernel = Kernel::new(
        strocasso_kernel::dag::empty_scene("s_sse", Default::default()),
        Arc::new(StubMetrics),
        Arc::new(InMemoryEvidence::new()),
        gate.clone(),
    )
    .with_render(Arc::new(HeadlessRenderer::new()));
    let kernel = wire_events(kernel, &jobs);
    kernel.save(&store).unwrap();
    let state = RestState {
        kernel: Arc::new(tokio::sync::Mutex::new(kernel)),
        gate,
        jobs,
        store,
        renderer: Arc::new(HeadlessRenderer::new()),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        strocasso_rest::serve_with_listener(state, listener)
            .await
            .unwrap();
    });
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();
    let resp = client
        .get(format!("{base}/events/sse"))
        .send()
        .await
        .unwrap();
    let mut stream = resp.bytes_stream();
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let r: Value = client
        .post(format!("{base}/apply_ops"))
        .json(&json!({"actor":"a","ops":[
            {"op":"add_stroke","stroke":{"id":"s1",
             "geometry":{"type":"polyline","control_points":[[0.1,0.1],[0.5,0.5]],"closure":"open"}}}]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r["status"], "committed");
    let mut buf = String::new();
    let (mut got_delta, mut got_render) = (false, false);
    for _ in 0..100 {
        tokio::select! {
            chunk = stream.next() => {
                if let Some(Ok(bytes)) = chunk {
                    buf.push_str(&String::from_utf8_lossy(&bytes));
                    while let Some(pos) = buf.find("\n\n") {
                        let frame = buf[..pos].to_string();
                        buf.drain(..pos + 2);
                        for line in frame.lines() {
                            if let Some(data) = line.strip_prefix("data: ") {
                                if let Ok(e) = serde_json::from_str::<Value>(data) {
                                    if e["event"] == "stroke_delta" { got_delta = true; }
                                    if e["event"] == "render_ready" {
                                        got_render = true;
                                        assert!(e["png_base64"].as_str().is_some());
                                    }
                                }
                            }
                        }
                    }
                }
            }
            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
        }
        if got_delta && got_render {
            break;
        }
    }
    assert!(got_delta, "SSE 推送 stroke_delta");
    assert!(got_render, "SSE 推送 render_ready");
}

/// 审稿 P8.2：/crdt/merge 无状态合并服务——两 peer 并发编辑收敛。
#[tokio::test]
async fn rest_crdt_merge_converges() {
    use base64::Engine;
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
    let (base, _dir) = setup().await;
    let client = reqwest::Client::new();
    let a = strocasso_crdt::StrokeCrdt::new();
    a.set_peer_id(1).unwrap();
    let b = strocasso_crdt::StrokeCrdt::new();
    b.set_peer_id(2).unwrap();
    a.put_stroke(&stroke("base", 0.0)).unwrap();
    b.import(&a.export_snapshot().unwrap()).unwrap();
    a.put_stroke(&stroke("s_a", 0.2)).unwrap();
    b.put_stroke(&stroke("s_b", 0.4)).unwrap();
    let enc = |d: &strocasso_crdt::StrokeCrdt| {
        base64::engine::general_purpose::STANDARD.encode(d.export_snapshot().unwrap())
    };
    let r: Value = client
        .post(format!("{base}/crdt/merge"))
        .json(&json!({"updates": [enc(&a), enc(&b)]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let strokes = r["strokes"].as_array().unwrap();
    assert_eq!(strokes.len(), 3, "base + s_a + s_b 收敛: {r}");
    assert!(r["snapshot_base64"].as_str().is_some());
}

/// 审稿 P9：/diffuse job 流式推 DiffusionProgress（SSE）+ 终态回写。
#[tokio::test]
async fn p9_diffuse_streams_progress() {
    use futures_util::StreamExt;
    let (base, _dir) = setup().await;
    let client = reqwest::Client::new();
    let r: Value = client
        .post(format!("{base}/apply_ops"))
        .json(&json!({"actor":"a","ops":[
            {"op":"add_element","id":"el_a","role":"box","type":"shape",
             "size":{"w":100,"h":100},"at":{"x":10,"y":10}}]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r["status"], "committed");
    let resp = client
        .get(format!("{base}/events/sse"))
        .send()
        .await
        .unwrap();
    let mut stream = resp.bytes_stream();
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let j: Value = client
        .post(format!("{base}/diffuse"))
        .json(&json!({"target":"el_a","prompt":"fill","seed":7}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let jid = j["job_id"].as_str().unwrap().to_string();
    let mut buf = String::new();
    let mut progress = 0;
    let mut done = false;
    for _ in 0..100 {
        tokio::select! {
            chunk = stream.next() => {
                if let Some(Ok(bytes)) = chunk {
                    buf.push_str(&String::from_utf8_lossy(&bytes));
                    while let Some(pos) = buf.find("\n\n") {
                        let frame = buf[..pos].to_string();
                        buf.drain(..pos + 2);
                        for line in frame.lines() {
                            if let Some(data) = line.strip_prefix("data: ") {
                                if let Ok(e) = serde_json::from_str::<Value>(data) {
                                    if e["event"] == "diffusion_progress" { progress += 1; }
                                }
                            }
                        }
                    }
                }
            }
            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
        }
        let s: Value = client
            .get(format!("{base}/jobs/{jid}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if s["job"]["status"] == "succeeded" {
            done = true;
        }
        if done && progress >= 4 {
            break;
        }
    }
    assert!(progress >= 4, "diffusion 进度帧: {progress}");
    assert!(done, "diffuse job 成功");
}
