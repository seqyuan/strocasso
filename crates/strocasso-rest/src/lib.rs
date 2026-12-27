//! # strocasso-rest
//!
//! REST/WS 给 UI（v0.6 §5.3）：与 MCP 同一内核，权威在 Kernel。
//! 手势：begin → preview（非权威，WS 广播）→ end（单 commit，C-16）。
//! 长任务：JobManager + /events WS 订阅。最小画布：人机同编参考实现。

use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, State,
    },
    response::{Html, IntoResponse},
    routing::{get, post},
    Json, Router,
};
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use strocasso_gate::{Gate, LocalGateStub};
use strocasso_jobs::JobManager;
use strocasso_kernel::{Kernel, Op};
use strocasso_render::HeadlessRenderer;
use strocasso_types::{
    CriticLoop, CritiqueOpts, Diff, ElementId, Event, EventSink, JobKind, Lod, Rect, RenderMode,
    Stroke, StrokeId,
};
use tokio::sync::Mutex;

#[derive(Clone)]
pub struct RestState {
    pub kernel: Arc<Mutex<Kernel>>,
    pub gate: Arc<LocalGateStub>,
    pub jobs: JobManager,
    pub store: PathBuf,
    pub renderer: Arc<HeadlessRenderer>,
}

/// 持久化失败不得把已成功的 commit 变成 500（会诱导客户端重试），
/// 但必须可闻报警——静默 .ok() 即丢状态（审稿 P3.11 关联缺陷）。
async fn persist(state: &RestState) -> Result<(), String> {
    let k = state.kernel.lock().await;
    std::fs::create_dir_all(&state.store).map_err(|e| format!("mkdir store: {e}"))?;
    k.save(&state.store)
        .map_err(|e| format!("save state: {}", e.to_json()))?;
    let gate = serde_json::to_vec_pretty(&state.gate.snapshot())
        .map_err(|e| format!("serialize gate: {e}"))?;
    std::fs::write(state.store.join("gate.json"), gate).map_err(|e| format!("write gate: {e}"))?;
    Ok(())
}

pub fn router(state: RestState) -> Router {
    Router::new()
        .route("/", get(canvas_page))
        .route("/apply_ops", post(apply_ops))
        .route("/describe", get(describe))
        .route("/scene_info", get(scene_info))
        .route("/critique", post(critique_sync))
        .route("/gate/requests", get(gate_requests))
        .route("/gate/approve", post(gate_approve))
        .route("/gestures/begin", post(gesture_begin))
        .route("/gestures/preview", post(gesture_preview))
        .route("/gestures/end", post(gesture_end))
        .route("/gestures/cancel", post(gesture_cancel))
        .route("/render", post(render_job))
        .route("/commits", get(commits))
        .route("/crdt/merge", post(crdt_merge))
        .route("/diffuse", post(diffuse_job))
        .route("/mutations", post(mutation_job))
        .route("/jobs/{id}", get(job_status))
        .route("/events", get(ws_events))
        .route("/events/sse", get(events_sse))
        .with_state(state)
}

pub async fn serve(
    state: RestState,
    addr: std::net::SocketAddr,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    serve_with_listener(state, listener).await
}

/// 审稿 P7.2：预绑 listener 版本（测试可预知端口）。启动渲染 reactor + HTTP 服务。
pub async fn serve_with_listener(
    state: RestState,
    listener: tokio::net::TcpListener,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    spawn_render_reactor(state.clone());
    spawn_db_watcher(state.clone());
    axum::serve(listener, router(state)).await?;
    Ok(())
}

/// 审稿 P11/P11.1：多写者 DB watcher——mtime 闸门 + 轮询 durable head。外部进程（CLI 直写）
/// 推进时重载内存内核 + 发 Committed/StrokeDelta（reactor 随之渲染，画布看见外部写入）。
/// mtime 未变不 open（避免 150ms 锁风暴）；reload 失败不标记 mtime（下轮重试）。
fn spawn_db_watcher(s: RestState) {
    tokio::spawn(async move {
        let mut last_mtime: Option<std::time::SystemTime> = None;
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            let mtime = std::fs::metadata(s.store.join("meta.redb"))
                .and_then(|m| m.modified())
                .ok();
            if mtime.is_none() || mtime == last_mtime {
                continue;
            }
            let mut k = s.kernel.lock().await;
            let old_strokes = k.scene().strokes.clone();
            let new_head = match k.reload_external() {
                Ok(Some(h)) => h,
                Ok(None) => {
                    last_mtime = mtime; // head 未变（serve 自身写入），已处理
                    continue;
                }
                Err(_) => continue, // open 忙等失败：不标记 mtime，下轮重试
            };
            last_mtime = mtime;
            let new_strokes = k.scene().strokes.clone();
            drop(k);
            let (added, updated, removed) = stroke_delta(&old_strokes, &new_strokes);
            let diff = Diff {
                added: added.iter().map(|st| st.id.0.clone()).collect(),
                removed: removed.clone(),
                moved: updated.iter().map(|st| st.id.0.clone()).collect(),
                affected_regions: vec![],
            };
            s.jobs.events.emit(Event::Committed {
                commit: new_head.clone(),
                diff,
            });
            if !added.is_empty() || !updated.is_empty() || !removed.is_empty() {
                s.jobs.events.emit(Event::StrokeDelta {
                    commit: new_head,
                    added,
                    updated,
                    removed,
                });
            }
        }
    });
}

fn stroke_delta(
    old: &std::collections::BTreeMap<StrokeId, Stroke>,
    new: &std::collections::BTreeMap<StrokeId, Stroke>,
) -> (Vec<Stroke>, Vec<Stroke>, Vec<String>) {
    let mut added = Vec::new();
    let mut updated = Vec::new();
    let mut removed = Vec::new();
    for (id, st) in new {
        match old.get(id) {
            None => added.push(st.clone()),
            Some(o) => {
                let changed = serde_json::to_value(&st.geometry).unwrap()
                    != serde_json::to_value(&o.geometry).unwrap()
                    || serde_json::to_value(&st.style).unwrap()
                        != serde_json::to_value(&o.style).unwrap()
                    || st.z != o.z
                    || st.state != o.state
                    || st.layer != o.layer
                    || st.parent != o.parent;
                if changed {
                    updated.push(st.clone());
                }
            }
        }
    }
    for id in old.keys() {
        if !new.contains_key(id) {
            removed.push(id.0.clone());
        }
    }
    (added, updated, removed)
}

/// 审稿 P7.2：渲染 reactor。订阅事件总线，Committed 后 draft 渲染并广播 RenderReady——
/// 图像主动推给所有订阅者（人+agent），取代 poll。渲染后端未装配则静默跳过。
fn spawn_render_reactor(s: RestState) {
    let mut rx = s.jobs.events.subscribe();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(Event::Committed { commit, .. }) => {
                    // 审稿 P8.1：每 commit spawn 渐进渲染（不阻 reactor 循环）。
                    let s2 = s.clone();
                    tokio::spawn(async move {
                        let (scene, values) = {
                            let mut k = s2.kernel.lock().await;
                            let d = k.describe(Lod::Full, false);
                            let values: std::collections::BTreeMap<ElementId, Rect> = d
                                .elements
                                .iter()
                                .map(|e| {
                                    let [x, y, w, h] = e.bbox_px;
                                    (e.id.clone(), Rect { x, y, w, h })
                                })
                                .collect();
                            (k.scene().clone(), values)
                        };
                        let bus = s2.jobs.events.clone();
                        let c = commit.clone();
                        let final_png = s2.renderer.render_progressive(
                            &scene,
                            &values,
                            RenderMode::Draft,
                            8,
                            |drawn, total, bytes| {
                                bus.emit(Event::RenderProgress {
                                    commit: c.clone(),
                                    mode: "draft".into(),
                                    png_base64: base64::engine::general_purpose::STANDARD
                                        .encode(bytes),
                                    drawn,
                                    total,
                                });
                            },
                        );
                        if let Ok(bytes) = final_png {
                            bus.emit(Event::RenderReady {
                                commit,
                                mode: "draft".into(),
                                png_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
                            });
                        }
                    });
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    });
}

/// 审稿 P7.3：SSE 事件流——agent 实时订阅通道（harness 无关，长连接 HTTP，取代 poll）。
/// 转发总线全部事件（Committed/StrokeDelta/RenderReady/手势/job）。
async fn events_sse(
    State(s): State<RestState>,
) -> Sse<impl futures_core::Stream<Item = Result<SseEvent, std::convert::Infallible>>> {
    let stream = async_stream::stream! {
        let mut rx = s.jobs.events.subscribe();
        loop {
            match rx.recv().await {
                Ok(e) => yield Ok::<_, std::convert::Infallible>(
                    SseEvent::default().data(serde_json::to_string(&e).unwrap()),
                ),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    };
    Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn canvas_page() -> Html<&'static str> {
    Html(include_str!("canvas.html"))
}

#[derive(Deserialize)]
struct ApplyBody {
    actor: String,
    #[serde(default)]
    intent: String,
    ops: Vec<Value>,
    #[serde(default)]
    base_commit: Option<String>,
    #[serde(default)]
    idempotent: bool,
    /// 审稿 P5.3：提交后回显画面（REST 缺省 false；画布自有成像管线）。
    #[serde(default)]
    preview: bool,
}

async fn apply_ops(State(s): State<RestState>, Json(b): Json<ApplyBody>) -> impl IntoResponse {
    let parsed: Result<Vec<Op>, _> = serde_json::from_value(Value::Array(b.ops));
    let ops = match parsed {
        Ok(o) => o,
        Err(e) => {
            return (
                axum::http::StatusCode::BAD_REQUEST,
                Json(json!({"error": e.to_string()})),
            )
        }
    };
    let mut k = s.kernel.lock().await;
    let base = b.base_commit.clone().map(strocasso_types::CommitId::from);
    let idem = if b.idempotent {
        let canonical = serde_json::to_value(&ops).unwrap();
        match strocasso_types::IdempotencyKey::new(
            &b.actor,
            k.scene().scene_id.clone(),
            canonical.as_array().unwrap(),
        ) {
            Ok(key) => Some(key),
            Err(e) => {
                return (
                    axum::http::StatusCode::BAD_REQUEST,
                    Json(json!({"error": e.to_string()})),
                )
            }
        }
    } else {
        None
    };
    match k.apply_ops(&b.actor, &b.intent, ops, base, idem) {
        Ok(r) => {
            let mut v = serde_json::to_value(&r).unwrap();
            // 审稿 P5.3：可选回显（渲染失败不阻断提交）。
            if b.preview {
                if let Ok(bytes) = k.render_png(RenderMode::Formal) {
                    v["preview_png_base64"] =
                        json!(base64::engine::general_purpose::STANDARD.encode(bytes));
                    v["preview_mime"] = json!("image/png");
                }
            }
            drop(k);
            if let Err(e) = persist(&s).await {
                eprintln!("persist failed (commit in memory, disk may lag): {e}");
            }
            (axum::http::StatusCode::OK, Json(v))
        }
        Err(e) => (axum::http::StatusCode::CONFLICT, Json(e.to_json())),
    }
}

async fn describe(
    State(s): State<RestState>,
    axum::extract::Query(q): axum::extract::Query<std::collections::BTreeMap<String, String>>,
) -> impl IntoResponse {
    let lod = match q.get("lod").map(String::as_str).unwrap_or("full") {
        "relations" => Lod::Relations,
        "regions" => Lod::Regions,
        _ => Lod::Full,
    };
    let ic = q
        .get("include_computed")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false);
    let mut k = s.kernel.lock().await;
    Json(serde_json::to_value(k.describe(lod, ic)).unwrap())
}

#[derive(Deserialize)]
struct CritiqueBody {
    #[serde(default = "default_critique_actor")]
    actor: String,
    target: String,
    /// inner | outer（缺省 inner）
    #[serde(default, rename = "loop")]
    loop_kind: String,
    #[serde(default)]
    questions: Vec<String>,
    #[serde(default)]
    seed: Option<u64>,
    #[serde(default)]
    roles: Option<Vec<String>>,
}
fn default_critique_actor() -> String {
    "rest_agent".into()
}

/// 审稿 P5.4：同步 critique（内环廉价）。C-07：不移动 head、不重写 state.json；
/// 证据经 FsEvidenceStore 落盘。外环长任务走 MCP request_critique job。
async fn critique_sync(
    State(s): State<RestState>,
    Json(b): Json<CritiqueBody>,
) -> impl IntoResponse {
    let loop_kind = if b.loop_kind == "outer" {
        CriticLoop::Outer
    } else {
        CriticLoop::Inner
    };
    let opts = CritiqueOpts {
        questions: b.questions,
        seed: b.seed,
        roles: b.roles,
    };
    let mut k = s.kernel.lock().await;
    match k.request_critique(&b.actor, &b.target, loop_kind, opts) {
        Ok(report) => Json(serde_json::to_value(report).unwrap()),
        Err(e) => Json(e.to_json()),
    }
}

async fn scene_info(State(s): State<RestState>) -> impl IntoResponse {
    let k = s.kernel.lock().await;
    Json(k.scene_info())
}

async fn gate_requests(State(s): State<RestState>) -> impl IntoResponse {
    Json(serde_json::to_value(s.gate.requests()).unwrap())
}

#[derive(Deserialize)]
struct ApproveBody {
    request: String,
    #[serde(default = "default_approver")]
    by: String,
}
fn default_approver() -> String {
    "canvas_user".into()
}

async fn gate_approve(State(s): State<RestState>, Json(b): Json<ApproveBody>) -> impl IntoResponse {
    let rid = strocasso_types::RequestId::from(b.request);
    match s.gate.approve(&rid, &b.by) {
        Ok(token) => {
            if let Err(e) = persist(&s).await {
                eprintln!("persist failed (gate approval in memory, disk may lag): {e}");
            }
            Json(json!({"token": token}))
        }
        Err(e) => Json(json!({"error": e.to_string()})),
    }
}

#[derive(Deserialize)]
struct BeginBody {
    actor: String,
    element: String,
}

async fn gesture_begin(State(s): State<RestState>, Json(b): Json<BeginBody>) -> impl IntoResponse {
    let mut k = s.kernel.lock().await;
    match k.begin_gesture(&b.actor, &ElementId::from(b.element)) {
        Ok(gid) => Json(json!({"gesture_id": gid})),
        Err(e) => Json(e.to_json()),
    }
}

#[derive(Deserialize)]
struct PreviewBody {
    gesture_id: String,
    dx: f64,
    dy: f64,
}

async fn gesture_preview(
    State(s): State<RestState>,
    Json(b): Json<PreviewBody>,
) -> impl IntoResponse {
    let mut k = s.kernel.lock().await;
    match k.gesture_preview(&b.gesture_id, b.dx, b.dy) {
        Ok(r) => Json(json!({"preview": r})),
        Err(e) => Json(e.to_json()),
    }
}

#[derive(Deserialize)]
struct GidBody {
    gesture_id: String,
}

async fn gesture_end(State(s): State<RestState>, Json(b): Json<GidBody>) -> impl IntoResponse {
    let mut k = s.kernel.lock().await;
    let r = k.end_gesture(&b.gesture_id);
    drop(k);
    if let Err(e) = persist(&s).await {
        eprintln!("persist failed (gesture commit in memory, disk may lag): {e}");
    }
    match r {
        Ok(t) => Json(serde_json::to_value(t).unwrap()),
        Err(e) => Json(e.to_json()),
    }
}

async fn gesture_cancel(State(s): State<RestState>, Json(b): Json<GidBody>) -> impl IntoResponse {
    let mut k = s.kernel.lock().await;
    k.cancel_gesture(&b.gesture_id);
    Json(json!({"cancelled": b.gesture_id}))
}

#[derive(Deserialize)]
struct RenderBody {
    #[serde(default = "default_mode")]
    mode: String,
    /// 审稿 P6.4：回放——指定历史 commit；缺省 head。
    #[serde(default)]
    commit: Option<String>,
}
fn default_mode() -> String {
    "formal".into()
}

/// 审稿 P9：diffusion worker 工厂（env gated）。STROCASSO_DIFFUSION=sidecar/real →
/// Python sidecar（real 后端由 python 侧 STROCASSO_DIFFUSION=real 选择）；缺省 StubDiffusion。
fn diffusion_worker() -> Arc<dyn strocasso_types::DiffusionWorker> {
    match std::env::var("STROCASSO_DIFFUSION").as_deref() {
        Ok("sidecar") | Ok("real") => {
            let python =
                std::env::var("STROCASSO_SIDECAR_PYTHON").unwrap_or_else(|_| "python3".into());
            let script = std::env::var("STROCASSO_DIFFUSION_SCRIPT")
                .unwrap_or_else(|_| "sidecar/diffusion.py".into());
            let mut sc = strocasso_jobs::sidecar::SidecarDiffusion::new(python, script);
            if let Ok(hf) = std::env::var("HF_HOME") {
                sc = sc.with_env("HF_HOME", hf);
            }
            Arc::new(sc)
        }
        _ => Arc::new(strocasso_types::StubDiffusion),
    }
}

#[derive(Deserialize)]
struct DiffuseBody {
    target: String,
    #[serde(default)]
    prompt: String,
    #[serde(default)]
    seed: u64,
}

/// 审稿 P9：流式 diffusion job——逐 step 推 DiffusionProgress，终态 C-18 内容层回写。
async fn diffuse_job(State(s): State<RestState>, Json(b): Json<DiffuseBody>) -> impl IntoResponse {
    let jobs = s.jobs.clone();
    let id = jobs
        .spawn(JobKind::Diffusion, None, async move {
            let s2 = s.clone();
            let res = tokio::task::spawn_blocking(move || {
                let worker = diffusion_worker();
                let mut k = s2.kernel.blocking_lock();
                let bus = s2.jobs.events.clone();
                let target = b.target.clone();
                k.diffusion_writeback_stream(
                    worker.as_ref(),
                    &ElementId::from(b.target.clone()),
                    &b.prompt,
                    b.seed,
                    &mut |p| {
                        bus.emit(Event::DiffusionProgress {
                            target: target.clone(),
                            step: p.step,
                            total: p.total,
                            png_base64: p.png_base64,
                        });
                    },
                )
            })
            .await
            .map_err(|e| e.to_string())?;
            match res {
                Ok(o) => Ok(json!({
                    "validation": o.validation(),
                    "result_commit": o.tx().and_then(|t| t.result_commit.clone()),
                })),
                Err(e) => Err(e.to_json().to_string()),
            }
        })
        .await;
    Json(json!({"job_id": id}))
}

/// 审稿 P6.4：commit 日志（回放时间轴）。
async fn commits(State(s): State<RestState>) -> impl IntoResponse {
    let k = s.kernel.lock().await;
    Json(json!({"commits": k.commit_log(), "head": k.head()}))
}

#[derive(Deserialize)]
struct CrdtMergeBody {
    /// 各 peer 的 Loro 快照/update（base64）。
    updates: Vec<String>,
}

/// 审稿 P8.2：无状态 CRDT 合并服务——多 peer 并发编辑收敛为一致 stroke 集。
/// 不持有权威状态（C-17）：收敛结果由客户端经 apply_ops 提交，commit DAG 仍唯一权威。
async fn crdt_merge(Json(b): Json<CrdtMergeBody>) -> impl IntoResponse {
    use base64::Engine;
    let doc = strocasso_crdt::StrokeCrdt::new();
    for u in &b.updates {
        match base64::engine::general_purpose::STANDARD.decode(u) {
            Ok(bytes) => {
                if let Err(e) = doc.import(&bytes) {
                    return Json(json!({"error": e.to_string()}));
                }
            }
            Err(e) => return Json(json!({"error": format!("base64: {e}")})),
        }
    }
    let snapshot = doc.export_snapshot().unwrap_or_default();
    Json(json!({
        "strokes": doc.strokes(),
        "snapshot_base64": base64::engine::general_purpose::STANDARD.encode(snapshot),
    }))
}

async fn render_job(State(s): State<RestState>, Json(b): Json<RenderBody>) -> impl IntoResponse {
    let (scene, values) = {
        let mut k = s.kernel.lock().await;
        if let Some(c) = &b.commit {
            match k.snapshot_for_render(&strocasso_types::CommitId::from(c.clone())) {
                Ok(sv) => sv,
                Err(e) => return Json(e.to_json()),
            }
        } else {
            let d = k.describe(Lod::Full, false);
            let values: std::collections::BTreeMap<ElementId, Rect> = d
                .elements
                .iter()
                .map(|e| {
                    let [x, y, w, h] = e.bbox_px;
                    (e.id.clone(), Rect { x, y, w, h })
                })
                .collect();
            (k.scene().clone(), values)
        }
    };
    let renderer = s.renderer.clone();
    let mode = match b.mode.as_str() {
        "draft" => RenderMode::Draft,
        "line_only" => RenderMode::LineOnly,
        _ => RenderMode::Formal,
    };
    let id = s
        .jobs
        .spawn(JobKind::Render, None, async move {
            let bytes = renderer
                .render_png(&scene, &values, mode)
                .map_err(|e| e.to_string())?;
            Ok(json!({"png_base64": base64::engine::general_purpose::STANDARD.encode(bytes)}))
        })
        .await;
    Json(json!({"job_id": id}))
}

#[derive(Deserialize)]
struct MutationBody {
    actor: String,
    #[serde(default)]
    intent: String,
    base_commit: String,
    closure: Vec<String>,
    ops: Vec<Value>,
}

/// C-05：变更型 job（三分支验证）。
async fn mutation_job(
    State(s): State<RestState>,
    Json(b): Json<MutationBody>,
) -> impl IntoResponse {
    let ops: Result<Vec<Op>, _> = serde_json::from_value(Value::Array(b.ops));
    let ops = match ops {
        Ok(o) => o,
        Err(e) => return Json(json!({"error": e.to_string()})),
    };
    let pinned = strocasso_kernel::MutationSpec {
        actor: b.actor,
        intent: b.intent,
        base_commit: strocasso_types::CommitId::from(b.base_commit),
        closure: b.closure.into_iter().map(ElementId::from).collect(),
        ops: vec![],
    };
    let id = s
        .jobs
        .spawn_mutation(s.kernel.clone(), JobKind::Suppress, pinned, async move {
            Ok((ops, json!({"artifact": null})))
        })
        .await;
    Json(json!({"job_id": id}))
}

async fn job_status(State(s): State<RestState>, Path(id): Path<String>) -> impl IntoResponse {
    let jid = strocasso_types::JobId::from(id);
    match s.jobs.status(&jid).await {
        Some(job) => {
            let result = s.jobs.result(&jid).await;
            Json(json!({"job": job, "result": result}))
        }
        None => Json(json!({"error": "unknown job"})),
    }
}

async fn ws_events(State(s): State<RestState>, ws: WebSocketUpgrade) -> impl IntoResponse {
    ws.on_upgrade(move |socket| ws_forward(socket, s))
}

async fn ws_forward(mut socket: WebSocket, s: RestState) {
    let mut rx = s.jobs.events.subscribe();
    // kernel 事件桥：kernel 的 EventSink 就是 jobs.events（装配时注入）。
    loop {
        tokio::select! {
            ev = rx.recv() => {
                match ev {
                    Ok(e) => {
                        let txt = serde_json::to_string(&e).unwrap();
                        if socket.send(Message::text(txt)).await.is_err() { break; }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
            msg = socket.recv() => {
                match msg {
                    Some(Ok(Message::Close(_))) | None => break,
                    _ => {}
                }
            }
        }
    }
}

/// 装配：kernel 事件注入 jobs 总线（进程可合，边界不可合）。
pub fn wire_events(kernel: Kernel, jobs: &JobManager) -> Kernel {
    kernel.with_events(Arc::new(jobs.events.clone()))
}

#[allow(unused)]
fn _event_type_check(e: Event) -> Event {
    e
}
