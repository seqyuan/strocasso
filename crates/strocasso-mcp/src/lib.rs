//! # strocasso-mcp
//!
//! MCP 适配器：6 端点（apply_ops/query/branch_op/freeze/export/scene_info）。
//! 无权威状态——Kernel 是权威（C-17）；MCP 不是唯一接口（REST/WS/CLI 同内核）。
//! 长任务 A0 同步返回（无 Critic/diffusion）；Job 化在 A2（C-05）。
//! 工具返回 JSON 文本；错误为结构化 JSON（含 repair_options，C-14）。

use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    schemars, tool, tool_handler, tool_router, ServiceExt,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use strocasso_evidence::InMemoryEvidence;
use strocasso_fonts::StubMetrics;
use strocasso_gate::{Gate, LocalGateStub};
use strocasso_kernel::{BranchOp, Kernel, Op};
use strocasso_types::{CommitId, IdempotencyKey, Lod};
use tokio::sync::Mutex;

pub struct ServerState {
    pub kernel: Kernel,
    pub gate: Arc<LocalGateStub>,
    pub store: PathBuf,
}

impl ServerState {
    fn load(store: PathBuf) -> Result<Self, String> {
        let gate = match std::fs::read(store.join("gate.json")) {
            Ok(bytes) => {
                let v: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                Arc::new(LocalGateStub::restore(v).map_err(|e| e.to_string())?)
            }
            Err(_) => Arc::new(LocalGateStub::new()),
        };
        let kernel = Kernel::load(
            &store,
            Arc::new(StubMetrics),
            Arc::new(InMemoryEvidence::new()),
            gate.clone(),
        )
        .map_err(|e| e.to_json().to_string())?;
        Ok(Self {
            kernel,
            gate,
            store,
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
    /// A0: scene_json；svg/png 待 A2
    pub format: String,
    pub gate_token: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct EmptyParams {}

#[tool_router(router = tool_router)]
impl StrocassoServer {
    pub fn new(store: PathBuf) -> Result<Self, String> {
        Ok(Self {
            tool_router: Self::tool_router(),
            state: Arc::new(Mutex::new(ServerState::load(store)?)),
        })
    }

    /// 批量事务：原子提交/拒绝；幂等；retry-on-stale（C-06/C-14）。
    #[tool(
        name = "apply_ops",
        description = "Atomic batch transaction. ops: JSON array of op objects (add_element/set_constraint/anchor/...). Returns tx result with diff + solver_facts, or structured rejection with repair_options."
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
                Ok(serde_json::to_string(&r).unwrap())
            }
            Err(e) => {
                s.persist().ok();
                Err(e.to_json().to_string())
            }
        }
    }

    /// 查询：describe 由 Kernel 单源服务（C-03）。
    #[tool(
        name = "query",
        description = "Query kinds: describe{lod,include_computed} | what_is_at{x_norm,y_norm} | explain_constraint{id} | list_unresolved | resolve{text} | diff_commits{a,b} | scene_info. Structural queries never block on render/evidence."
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
            "render" | "critique" | "propose_strokes" | "job" => {
                return Err(json!({
                    "error": "not_available_in_A0",
                    "kind": p.kind,
                    "hint": "render via CLI; critique/propose_strokes/jobs land in A2/Track B"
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

    /// 导出（闸门 op；A0 仅 scene_json）。
    #[tool(
        name = "export",
        description = "Export scene (A0: scene_json). Gated: requires gate token from human approval; agent cannot self-sign."
    )]
    pub async fn export(&self, Parameters(p): Parameters<ExportParams>) -> Result<String, String> {
        let s = self.state.lock().await;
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
        if p.format != "scene_json" {
            return Err(
                json!({"error": "unsupported_format_in_A0", "format": p.format}).to_string(),
            );
        }
        Ok(serde_json::to_string(s.kernel.scene()).unwrap())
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
    let server = StrocassoServer::new(store)?;
    let service = server.serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    Ok(())
}
