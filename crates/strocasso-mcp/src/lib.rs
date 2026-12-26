//! # strocasso-mcp
//!
//! MCP 适配器：6 端点（apply_ops/query/branch_op/freeze/export/scene_info）。
//! 无权威状态——Kernel 是权威（C-17）；MCP 不是唯一接口（REST/WS/CLI 同内核）。
//! 长任务：内环 critique 同步（廉价）；外环 request_critique 经 JobManager 异步（B0，ADR-0006）。
//! 工具返回 JSON 文本；错误为结构化 JSON（含 repair_options，C-14）。

use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    schemars, tool, tool_handler, tool_router, ServiceExt,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use strocasso_evidence::FsEvidenceStore;
use strocasso_fonts::InterMetrics;
use strocasso_gate::{Gate, LocalGateStub};
use strocasso_jobs::JobManager;
use strocasso_kernel::{BranchOp, Kernel, Op};
use strocasso_types::{
    CommitId, CriticBackend, CriticLoop, CritiqueOpts, IdempotencyKey, JobId, JobKind, Lod,
    RenderBackend, RenderMode,
};
use tokio::sync::Mutex;

pub struct ServerState {
    pub kernel: Kernel,
    pub gate: Arc<LocalGateStub>,
    pub store: PathBuf,
    pub jobs: JobManager,
}

impl ServerState {
    fn load(
        store: PathBuf,
        render: Option<Arc<dyn RenderBackend>>,
        critic: Option<Arc<dyn CriticBackend>>,
    ) -> Result<Self, String> {
        let gate = match std::fs::read(store.join("gate.json")) {
            Ok(bytes) => {
                let v: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                Arc::new(LocalGateStub::restore(v).map_err(|e| e.to_string())?)
            }
            Err(_) => Arc::new(LocalGateStub::new()),
        };
        // B0：证据持久化——judged 工件跨进程重放只取回（C-10）。
        let evidence =
            Arc::new(FsEvidenceStore::open(store.join("evidence")).map_err(|e| e.to_string())?);
        let mut kernel = Kernel::load(
            &store,
            Arc::new(InterMetrics::new()),
            evidence,
            gate.clone(),
        )
        .map_err(|e| e.to_json().to_string())?;
        if let Some(r) = render {
            kernel = kernel.with_render(r);
        }
        if let Some(c) = critic {
            kernel = kernel.with_critic(c);
        }
        Ok(Self {
            kernel,
            gate,
            store,
            jobs: JobManager::new(),
        })
    }

    fn persist(&self) -> Result<(), String> {
        self.kernel
            .save(&self.store)
            .map_err(|e| e.to_json().to_string())?;
        std::fs::create_dir_all(&self.store).map_err(|e| e.to_string())?;
        std::fs::write(
            self.store.join("gate.json"),
            serde_json::to_vec_pretty(&self.gate.snapshot()).unwrap(),
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[derive(Clone)]
pub struct StrocassoServer {
    tool_router: ToolRouter<Self>,
    state: Arc<Mutex<ServerState>>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ApplyParams {
    pub actor: String,
    #[serde(default)]
    pub intent: String,
    pub ops: Vec<Value>,
    pub base_commit: Option<String>,
    #[serde(default)]
    pub idempotent: bool,
    /// 审稿 P5.3：提交后回显画面（缺省 true）。小步提交 → 看画面 → 再继续。
    #[serde(default = "default_preview")]
    pub preview: bool,
}

fn default_preview() -> bool {
    true
}

/// PNG → base64（与 REST render job 结果同格式）。
fn png_b64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct QueryParams {
    /// describe | what_is_at | explain_constraint | list_unresolved | resolve | diff_commits | scene_info
    pub kind: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct BranchParams {
    /// serde(BranchOp): {"branch_op":"branch","name":...} / rollback / adopt / diff
    #[serde(flatten)]
    pub op: Value,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct FreezeParams {
    pub actor: String,
    pub targets: Vec<String>,
    pub reason: String,
    pub evidence: Option<String>,
    pub override_reason: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ExportParams {
    pub actor: String,
    /// scene_json | svg（C-15 消毒）
    pub format: String,
    pub gate_token: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct EmptyParams {}

#[tool_router(router = tool_router)]
impl StrocassoServer {
    pub fn new(store: PathBuf) -> Result<Self, String> {
        Self::with_backends(store, None, None)
    }

    /// B0：组合根注入 Render/Critic 后端（mcp ✗→ render 铁律：装配在 cli）。
    pub fn with_backends(
        store: PathBuf,
        render: Option<Arc<dyn RenderBackend>>,
        critic: Option<Arc<dyn CriticBackend>>,
    ) -> Result<Self, String> {
        Ok(Self {
            tool_router: Self::tool_router(),
            state: Arc::new(Mutex::new(ServerState::load(store, render, critic)?)),
        })
    }

    /// 事务提交：原子提交/拒绝；幂等；retry-on-stale（C-06/C-14）。
    #[tool(
        name = "apply_ops",
        description = "Atomic transaction. Prefer small incremental commits (8-20 ops), then look at the returned preview_png_base64 (or query render) before continuing. ops: JSON array (add_stroke/add_primitive/add_element/set_constraint/set_stroke_style/set_canvas/...). Returns tx result with diff + solver_facts + preview, or structured rejection with repair_options."
    )]
    pub async fn apply_ops(
        &self,
        Parameters(p): Parameters<ApplyParams>,
    ) -> Result<String, String> {
        let mut s = self.state.lock().await;
        let parsed: Vec<Op> = serde_json::from_value(Value::Array(p.ops.clone()))
            .map_err(|e| json!({"error": format!("op schema: {e}")}).to_string())?;
        let idem = if p.idempotent {
            let canonical = serde_json::to_value(&parsed).map_err(|e| e.to_string())?;
            Some(
                IdempotencyKey::new(
                    &p.actor,
                    s.kernel.scene().scene_id.clone(),
                    canonical.as_array().unwrap(),
                )
                .map_err(|e| e.to_string())?,
            )
        } else {
            None
        };
        let base = p.base_commit.map(CommitId::from);
        match s.kernel.apply_ops(&p.actor, &p.intent, parsed, base, idem) {
            Ok(r) => {
                s.persist()?;
                let mut v = serde_json::to_value(&r).unwrap();
                // 审稿 P5.3：回显画面（agent 的眼睛）。渲染失败不阻断提交。
                if p.preview {
                    if let Ok(bytes) = s.kernel.render_png(RenderMode::Formal) {
                        v["preview_png_base64"] = json!(png_b64(&bytes));
                        v["preview_mime"] = json!("image/png");
                    }
                }
                Ok(v.to_string())
            }
            Err(e) => {
                s.persist().ok();
                Err(e.to_json().to_string())
            }
        }
    }

    /// 查询：describe 由 Kernel 单源服务（C-03）；critique 测量不移动 head（C-07）。
    #[tool(
        name = "query",
        description = "Query kinds: describe{lod,include_computed} | what_is_at{x_norm,y_norm} | explain_constraint{id} | list_unresolved | resolve{text} | diff_commits{a,b} | scene_info | render{mode?} (PNG base64, agent's eyes) | critique{target,loop?,questions?,seed?,roles?} (sync inner) | request_critique{target,loop?,questions?} (async job) | job{id}. Structural queries never block on render/evidence."
    )]
    pub async fn query(&self, Parameters(p): Parameters<QueryParams>) -> Result<String, String> {
        let mut s = self.state.lock().await;
        let v = match p.kind.as_str() {
            "describe" => {
                let lod = match p
                    .params
                    .get("lod")
                    .and_then(Value::as_str)
                    .unwrap_or("relations")
                {
                    "regions" => Lod::Regions,
                    "full" => Lod::Full,
                    _ => Lod::Relations,
                };
                let ic = p
                    .params
                    .get("include_computed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let d = match p.params.get("region").and_then(Value::as_array) {
                    Some(a) if a.len() == 4 => {
                        let r: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
                        s.kernel.describe_region(lod, ic, [r[0], r[1], r[2], r[3]])
                    }
                    _ => s.kernel.describe(lod, ic),
                };
                serde_json::to_value(d).unwrap()
            }
            "elements_in_region" => {
                let a = p
                    .params
                    .get("region")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let r: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
                if r.len() != 4 {
                    return Err(json!({"error": "region must be [x,y,w,h] normalized"}).to_string());
                }
                json!(s.kernel.elements_in_region([r[0], r[1], r[2], r[3]]))
            }
            "children_of" => {
                let id = strocasso_types::ElementId::from(
                    p.params.get("id").and_then(Value::as_str).unwrap_or(""),
                );
                json!(s.kernel.children_of(&id))
            }
            "what_is_at" => {
                let x = p
                    .params
                    .get("x_norm")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let y = p
                    .params
                    .get("y_norm")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                json!(s.kernel.what_is_at(x, y))
            }
            "explain_constraint" => {
                let id = p.params.get("id").and_then(Value::as_str).unwrap_or("");
                s.kernel
                    .explain_constraint(&strocasso_types::ConstraintId::from(id))
            }
            "list_unresolved" => serde_json::to_value(s.kernel.list_unresolved()).unwrap(),
            "resolve" => {
                let t = p.params.get("text").and_then(Value::as_str).unwrap_or("");
                json!(s.kernel.resolve(t))
            }
            "diff_commits" => {
                let a = CommitId::from(p.params.get("a").and_then(Value::as_str).unwrap_or(""));
                let b = CommitId::from(p.params.get("b").and_then(Value::as_str).unwrap_or(""));
                s.kernel
                    .branch_op("mcp", BranchOp::Diff { a, b })
                    .map_err(|e| e.to_json().to_string())?
            }
            "scene_info" => s.kernel.scene_info(),
            "critique" => {
                let (target, loop_kind, opts, actor) =
                    parse_critique(&p.params, CriticLoop::Inner)?;
                let report = s
                    .kernel
                    .request_critique(&actor, &target, loop_kind, opts)
                    .map_err(|e| e.to_json().to_string())?;
                // C-07：state.json 不重写；证据已经 FsEvidenceStore 落盘。
                serde_json::to_value(report).unwrap()
            }
            "request_critique" => {
                let (target, loop_kind, opts, actor) =
                    parse_critique(&p.params, CriticLoop::Outer)?;
                let idem = format!(
                    "critique:{target}:{}:{:?}:{}",
                    if loop_kind == CriticLoop::Outer {
                        "outer"
                    } else {
                        "inner"
                    },
                    opts.seed,
                    opts.questions.join("|")
                );
                let state = self.state.clone();
                let jobs = s.jobs.clone();
                let jid = jobs
                    .spawn(JobKind::Critique, Some(idem), async move {
                        let mut st = state.lock().await;
                        let report = st
                            .kernel
                            .request_critique(&actor, &target, loop_kind, opts)
                            .map_err(|e| e.to_json().to_string())?;
                        Ok(serde_json::to_value(report).unwrap())
                    })
                    .await;
                json!({"job_id": jid, "kind": "critique", "poll": {"kind": "job", "params": {"id": jid}}})
            }
            "job" => {
                let id = JobId::from(p.params.get("id").and_then(Value::as_str).unwrap_or(""));
                json!({"job": s.jobs.status(&id).await, "result": s.jobs.result(&id).await})
            }
            "render" => {
                // 审稿 P5.3：渲染是查询函数——在 agent 接口上成立。
                let mode_str = p
                    .params
                    .get("mode")
                    .and_then(Value::as_str)
                    .unwrap_or("formal");
                let mode = match mode_str {
                    "draft" => RenderMode::Draft,
                    "line_only" => RenderMode::LineOnly,
                    "underdrawing" => RenderMode::Underdrawing,
                    "debug" => RenderMode::Debug,
                    _ => RenderMode::Formal,
                };
                let bytes = s
                    .kernel
                    .render_png(mode)
                    .map_err(|e| e.to_json().to_string())?;
                json!({
                    "png_base64": png_b64(&bytes),
                    "mime": "image/png",
                    "mode": mode_str,
                    "canvas": {"w": s.kernel.scene().canvas.w, "h": s.kernel.scene().canvas.h},
                })
            }
            "propose_strokes" => {
                return Err(json!({
                    "error": "not_available_in_A0",
                    "kind": p.kind,
                    "hint": "propose_strokes lands in B1"
                })
                .to_string());
            }
            other => {
                return Err(json!({"error": format!("unknown query kind: {other}")}).to_string())
            }
        };
        Ok(v.to_string())
    }

    /// 分支/回滚/采纳/比较。
    #[tool(
        name = "branch_op",
        description = "Branch operations: {branch_op: branch|rollback|adopt|diff, ...}. adopt requires gate token."
    )]
    pub async fn branch_op(
        &self,
        Parameters(p): Parameters<BranchParams>,
    ) -> Result<String, String> {
        let mut s = self.state.lock().await;
        let op: BranchOp = serde_json::from_value(p.op)
            .map_err(|e| json!({"error": e.to_string()}).to_string())?;
        let r = s
            .kernel
            .branch_op("mcp_agent", op)
            .map_err(|e| e.to_json().to_string())?;
        s.persist()?;
        Ok(r.to_string())
    }

    /// 冻结/接受（C-12：需证据或显式 override）。
    #[tool(
        name = "freeze",
        description = "Freeze targets with reason. Perceptual freeze requires measured/judged evidence report_id or explicit override_reason (audited). declared-only cannot freeze."
    )]
    pub async fn freeze(&self, Parameters(p): Parameters<FreezeParams>) -> Result<String, String> {
        let mut s = self.state.lock().await;
        let op = Op::Freeze {
            targets: p.targets,
            reason: p.reason,
            evidence: p.evidence,
            override_reason: p.override_reason,
        };
        match s.kernel.apply_ops(&p.actor, "freeze", vec![op], None, None) {
            Ok(r) => {
                s.persist()?;
                Ok(serde_json::to_string(&r).unwrap())
            }
            Err(e) => Err(e.to_json().to_string()),
        }
    }

    /// 导出（闸门 op；scene_json / svg，C-15 消毒）。
    #[tool(
        name = "export",
        description = "Export scene (scene_json | svg). Gated: requires gate token from human approval; agent cannot self-sign. SVG is sanitized (no script/external refs, C-15)."
    )]
    pub async fn export(&self, Parameters(p): Parameters<ExportParams>) -> Result<String, String> {
        let mut s = self.state.lock().await;
        let target = json!({"format": p.format});
        match s
            .gate
            .authorize(&p.actor, "export", &target, p.gate_token.as_deref())
        {
            strocasso_gate::GateOutcome::Allowed => {}
            strocasso_gate::GateOutcome::Required { request_id } => {
                s.persist().ok();
                return Err(
                    json!({"error": "gate_required", "request_id": request_id, "op": "export"})
                        .to_string(),
                );
            }
            strocasso_gate::GateOutcome::Denied { reason } => {
                return Err(json!({"error": "gate_denied", "reason": reason}).to_string());
            }
        }
        match p.format.as_str() {
            "scene_json" => Ok(serde_json::to_string(s.kernel.scene()).unwrap()),
            "svg" => s.kernel.export_svg().map_err(|e| e.to_json().to_string()),
            other => Err(json!({"error": "unsupported_format", "format": other}).to_string()),
        }
    }

    /// 场景信息。
    #[tool(
        name = "scene_info",
        description = "Current head, branch, mode, layers, economy, dod, branches."
    )]
    pub async fn scene_info(
        &self,
        Parameters(_): Parameters<EmptyParams>,
    ) -> Result<String, String> {
        let s = self.state.lock().await;
        Ok(s.kernel.scene_info().to_string())
    }
}

#[tool_handler(router = self.tool_router)]
impl rmcp::ServerHandler for StrocassoServer {}

/// stdio 服务（形态 A：agent 经 MCP 接入）。
pub async fn serve_stdio(store: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    serve_stdio_with_backends(store, None, None).await
}

/// B0：组合根（cli）注入后端；mcp ✗→ render（铁律）。
pub async fn serve_stdio_with_backends(
    store: PathBuf,
    render: Option<Arc<dyn RenderBackend>>,
    critic: Option<Arc<dyn CriticBackend>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let server = StrocassoServer::with_backends(store, render, critic)?;
    let service = server.serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    Ok(())
}

/// critique 参数解析（critique/request_critique 共用）。
fn parse_critique(
    params: &Value,
    default_loop: CriticLoop,
) -> Result<(String, CriticLoop, CritiqueOpts, String), String> {
    let target = params
        .get("target")
        .and_then(Value::as_str)
        .ok_or_else(|| json!({"error": "critique requires target"}).to_string())?
        .to_owned();
    let loop_kind = match params.get("loop").and_then(Value::as_str) {
        Some("outer") => CriticLoop::Outer,
        Some("inner") => CriticLoop::Inner,
        _ => default_loop,
    };
    let str_arr = |key: &str| -> Option<Vec<String>> {
        params.get(key).and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
    };
    let opts = CritiqueOpts {
        questions: str_arr("questions").unwrap_or_default(),
        seed: params.get("seed").and_then(Value::as_u64),
        roles: str_arr("roles"),
    };
    let actor = params
        .get("actor")
        .and_then(Value::as_str)
        .unwrap_or("mcp_agent")
        .to_owned();
    Ok((target, loop_kind, opts, actor))
}
