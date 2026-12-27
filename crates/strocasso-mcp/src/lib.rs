//! # strocasso-mcp
//!
//! MCP 适配器：6 工具（apply_ops/query/branch_op/freeze/export/scene_info）与 2 文档资源
//! （cookbook.md / mcp_tools.yaml，编译期嵌入，resources/list + resources/read）。
//! 无权威状态——Kernel 是权威（C-17）；MCP 不是唯一接口（REST/WS/CLI 同内核）。
//! 长任务：内环 critique 同步（廉价）；外环 request_critique 经 JobManager 异步（B0，ADR-0006）。
//! 工具返回 JSON 文本；错误为结构化 JSON（含 repair_options，C-14）。

use rmcp::service::RequestContext;
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{
        Implementation, ListResourcesResult, PaginatedRequestParams, ReadResourceRequestParams,
        ReadResourceResponse, ReadResourceResult, Resource, ResourceContents, ResultType,
        ServerCapabilities, ServerConfig,
    },
    schemars, tool, tool_handler, tool_router, ErrorData as McpError, RoleServer, ServiceExt,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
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

/// 单 store 上下文（kernel + gate + 目录）。MCP 可同时服务多个 store（review P0：多场景）。
pub struct StoreCtx {
    pub kernel: Kernel,
    pub gate: Arc<LocalGateStub>,
    pub store: PathBuf,
}

impl StoreCtx {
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

/// 打开或自动初始化一个 store 目录（review：换图不必重启 server）。
/// - 已初始化（meta.redb / state.json）→ Kernel::load；
/// - 目录不存在或为空 → 自动 init 新场景（scene_id 取目录名，规范化失败则 s_001）；
/// - 目录存在但非空且不是 store → 明确拒绝（不污染任意目录）。
fn open_store(
    path: &Path,
    render: Option<Arc<dyn RenderBackend>>,
    critic: Option<Arc<dyn CriticBackend>>,
) -> Result<StoreCtx, String> {
    let initialized = path.join("meta.redb").exists() || path.join("state.json").exists();
    if !initialized {
        if path.exists() {
            let non_empty = std::fs::read_dir(path)
                .map_err(|e| e.to_string())?
                .next()
                .is_some();
            if non_empty {
                return Err(json!({
                    "error": "not_a_store",
                    "store": path.display().to_string(),
                    "hint": "目录已存在但不是 strocasso store（无 meta.redb/state.json）；换路径或先 init"
                })
                .to_string());
            }
        }
        std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
        let scene_id = path
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| {
                s.chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect::<String>()
            })
            .filter(|s: &String| !s.is_empty())
            .unwrap_or_else(|| "s_001".into());
        let gate = Arc::new(LocalGateStub::new());
        let evidence =
            Arc::new(FsEvidenceStore::open(path.join("evidence")).map_err(|e| e.to_string())?);
        let scene = strocasso_kernel::dag::empty_scene(&scene_id, Default::default());
        let k = Kernel::new(scene, Arc::new(InterMetrics::new()), evidence, gate.clone());
        k.save(path).map_err(|e| e.to_json().to_string())?;
        std::fs::write(
            path.join("gate.json"),
            serde_json::to_vec_pretty(&gate.snapshot()).unwrap(),
        )
        .map_err(|e| e.to_string())?;
        eprintln!(
            "strocasso-mcp: store {} not initialized → auto-init scene {}",
            path.display(),
            scene_id
        );
    }
    let gate = match std::fs::read(path.join("gate.json")) {
        Ok(bytes) => {
            let v: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            Arc::new(LocalGateStub::restore(v).map_err(|e| e.to_string())?)
        }
        Err(_) => Arc::new(LocalGateStub::new()),
    };
    // B0：证据持久化——judged 工件跨进程重放只取回（C-10）。
    let evidence =
        Arc::new(FsEvidenceStore::open(path.join("evidence")).map_err(|e| e.to_string())?);
    let mut kernel = Kernel::load(path, Arc::new(InterMetrics::new()), evidence, gate.clone())
        .map_err(|e| e.to_json().to_string())?;
    if let Some(r) = render {
        kernel = kernel.with_render(r);
    }
    if let Some(c) = critic {
        kernel = kernel.with_critic(c);
    }
    Ok(StoreCtx {
        kernel,
        gate,
        store: path.to_path_buf(),
    })
}

pub struct ServerState {
    default_store: PathBuf,
    stores: BTreeMap<PathBuf, StoreCtx>,
    render: Option<Arc<dyn RenderBackend>>,
    critic: Option<Arc<dyn CriticBackend>>,
    pub jobs: JobManager,
}

impl ServerState {
    fn new(
        store: PathBuf,
        render: Option<Arc<dyn RenderBackend>>,
        critic: Option<Arc<dyn CriticBackend>>,
    ) -> Result<Self, String> {
        let ctx = open_store(&store, render.clone(), critic.clone())?;
        let mut stores = BTreeMap::new();
        stores.insert(store.clone(), ctx);
        Ok(Self {
            default_store: store,
            stores,
            render,
            critic,
            jobs: JobManager::new(),
        })
    }

    /// 按可选 store 参数取上下文（缺省 = 服务启动的 --store）。
    /// 相对路径按服务进程 cwd 解析；已存在的路径做 canonicalize 去重。
    fn ctx(&mut self, store: Option<&str>) -> Result<&mut StoreCtx, String> {
        let path = match store {
            Some(s) if !s.trim().is_empty() => {
                let raw = PathBuf::from(s);
                let abs = if raw.is_absolute() {
                    raw
                } else {
                    std::env::current_dir()
                        .map_err(|e| e.to_string())?
                        .join(raw)
                };
                std::fs::canonicalize(&abs).unwrap_or(abs)
            }
            _ => self.default_store.clone(),
        };
        if !self.stores.contains_key(&path) {
            let ctx = open_store(&path, self.render.clone(), self.critic.clone())?;
            self.stores.insert(path.clone(), ctx);
        }
        Ok(self.stores.get_mut(&path).unwrap())
    }
}

#[derive(Clone)]
pub struct StrocassoServer {
    tool_router: ToolRouter<Self>,
    state: Arc<Mutex<ServerState>>,
}

/// tools/list 里 `ops` 的 schema：Op 联合数组（自包含，来自 kernel 的 schemars 0.8 生成）。
/// rmcp 3.17 用 schemars 1.x，双版本 trait 不兼容——故用 kernel 导出的 Value 桥接。
struct OpsSchema;

impl schemars::JsonSchema for OpsSchema {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Ops".into()
    }
    fn json_schema(_gen: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let value = json!({
            "type": "array",
            "description": "Op 联合（serde tag=op；未知字段拒绝）。",
            "items": strocasso_kernel::op_schema_value(),
        });
        schemars::Schema::try_from(value).expect("ops schema is an object")
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ApplyParams {
    /// 可选：目标 store 目录（缺省=服务 --store；不存在/空目录自动 init 新场景）。
    #[serde(default)]
    pub store: Option<String>,
    pub actor: String,
    #[serde(default)]
    pub intent: String,
    /// Op 联合（tools/list 内嵌完整 schema；未知字段拒绝）。
    #[schemars(with = "OpsSchema")]
    pub ops: Vec<Value>,
    pub base_commit: Option<String>,
    #[serde(default)]
    pub idempotent: bool,
    /// 干跑校验：只执行+求解并返回 diff/solver_facts，不提交、不移动 head、不写去重表。
    #[serde(default)]
    pub dry_run: bool,
    /// 审稿 P5.3：提交后回显画面（缺省 true）。小步提交 → 看画面 → 再继续。
    #[serde(default = "default_preview")]
    pub preview: bool,
    /// 预览缩略图：最长边像素上限（降低 base64 体积；缺省原尺寸）。
    #[serde(default)]
    pub preview_max_px: Option<u32>,
    /// 预览落盘路径：给出则写 PNG 文件，返回 preview_path/preview_bytes，不回 base64。
    #[serde(default)]
    pub preview_path: Option<String>,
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
    /// 可选：目标 store 目录（缺省=服务 --store）。
    #[serde(default)]
    pub store: Option<String>,
    /// describe | what_is_at | explain_constraint | list_unresolved | resolve | diff_commits | scene_info
    pub kind: String,
    #[serde(default)]
    pub params: Value,
}

/// branch_op 参数（扁平：顶层即 branch_op 标签 + 各变体字段，与 BranchOp 的 serde 形状一致）。
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BranchParams {
    /// 可选：目标 store 目录（缺省=服务 --store）。
    #[serde(default)]
    pub store: Option<String>,
    /// branch | rollback | undo_last | redo | adopt | diff
    pub branch_op: String,
    /// branch 需要：新分支名
    pub name: Option<String>,
    /// branch 可选：起点 commit（缺省当前 head）
    pub from: Option<String>,
    /// rollback 需要：要撤销的 commit（head 回到它的 parent，即「撤销该 commit」）
    pub commit: Option<String>,
    /// adopt 需要：被采纳的分支名
    pub branch: Option<String>,
    /// adopt 可选：人工审批签发的闸门 token
    pub gate_token: Option<String>,
    /// diff 需要：起点 commit
    pub a: Option<String>,
    /// diff 需要：终点 commit
    pub b: Option<String>,
    /// undo_last 可选：回退的 commit 数（缺省 1）
    pub steps: Option<u32>,
}

impl BranchParams {
    fn into_op(self) -> Result<BranchOp, String> {
        let missing = |field: &str| {
            json!({"error": format!("branch_op {} requires {field}", self.branch_op)}).to_string()
        };
        match self.branch_op.as_str() {
            "branch" => Ok(BranchOp::Branch {
                name: self.name.ok_or_else(|| missing("name"))?,
                from: self.from.map(CommitId::from),
            }),
            "rollback" => Ok(BranchOp::Rollback {
                commit: CommitId::from(self.commit.ok_or_else(|| missing("commit"))?),
            }),
            "adopt" => Ok(BranchOp::Adopt {
                branch: self.branch.ok_or_else(|| missing("branch"))?,
                gate_token: self.gate_token,
            }),
            "undo_last" => Ok(BranchOp::UndoLast { steps: self.steps }),
            "redo" => Ok(BranchOp::Redo),
            "diff" => Ok(BranchOp::Diff {
                a: CommitId::from(self.a.ok_or_else(|| missing("a"))?),
                b: CommitId::from(self.b.ok_or_else(|| missing("b"))?),
            }),
            other => Err(json!({
                "error": format!("unknown branch_op: {other}"),
                "allowed": ["branch", "rollback", "undo_last", "redo", "adopt", "diff"]
            })
            .to_string()),
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct FreezeParams {
    /// 可选：目标 store 目录（缺省=服务 --store）。
    #[serde(default)]
    pub store: Option<String>,
    pub actor: String,
    pub targets: Vec<String>,
    pub reason: String,
    pub evidence: Option<String>,
    pub override_reason: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ExportParams {
    /// 可选：目标 store 目录（缺省=服务 --store）。
    #[serde(default)]
    pub store: Option<String>,
    pub actor: String,
    /// scene_json | svg（C-15 消毒）
    pub format: String,
    pub gate_token: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SceneInfoParams {
    /// 可选：目标 store 目录（缺省=服务 --store）。
    #[serde(default)]
    pub store: Option<String>,
}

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
            state: Arc::new(Mutex::new(ServerState::new(store, render, critic)?)),
        })
    }

    /// 事务提交：原子提交/拒绝；幂等；retry-on-stale（C-06/C-14）；dry_run 干跑校验。
    #[tool(
        name = "apply_ops",
        description = "Atomic transaction. Prefer small incremental commits (8-20 ops), then look at the returned preview_png_base64 (or preview_path file / query render) before continuing. ops: JSON array of Op (see the ops schema on this tool, each variant has an example; unknown fields are rejected). dry_run:true validates+simulates without committing (same rejection contract, head unchanged). preview_max_px shrinks the preview thumbnail; preview_path writes the PNG to a file and returns preview_path instead of base64. store: optional target store dir (default server --store; missing/empty dir auto-inits a new scene)."
    )]
    pub async fn apply_ops(
        &self,
        Parameters(p): Parameters<ApplyParams>,
    ) -> Result<String, String> {
        let parsed: Vec<Op> = serde_json::from_value(Value::Array(p.ops.clone()))
            .map_err(|e| json!({"error": format!("op schema: {e}")}).to_string())?;
        let mut s = self.state.lock().await;
        let ctx = s.ctx(p.store.as_deref())?;
        let base = p.base_commit.clone().map(CommitId::from);
        if p.dry_run {
            return match ctx.kernel.validate_ops(&p.actor, &parsed, base) {
                Ok(rep) => Ok(json!({
                    "status": "dry_run",
                    "valid": rep.valid,
                    "head": ctx.kernel.head(),
                    "diff": rep.diff,
                    "solver_facts": rep.solver_facts,
                    "affected_regions": rep.affected_regions,
                    "warnings": rep.warnings,
                    "hints": rep.hints,
                })
                .to_string()),
                Err(e) => Err(e.to_json().to_string()),
            };
        }
        let idem = if p.idempotent {
            let canonical = serde_json::to_value(&parsed).map_err(|e| e.to_string())?;
            Some(
                IdempotencyKey::new(
                    &p.actor,
                    ctx.kernel.scene().scene_id.clone(),
                    canonical.as_array().unwrap(),
                )
                .map_err(|e| e.to_string())?,
            )
        } else {
            None
        };
        match ctx
            .kernel
            .apply_ops(&p.actor, &p.intent, parsed, base, idem)
        {
            Ok(r) => {
                ctx.persist()?;
                let mut v = serde_json::to_value(&r).unwrap();
                // 审稿 P5.3：回显画面（agent 的眼睛）。渲染失败不阻断提交。
                if p.preview {
                    if let Ok(bytes) = ctx
                        .kernel
                        .render_png_sized(RenderMode::Formal, p.preview_max_px)
                    {
                        if let Some(out) = p.preview_path.as_deref() {
                            let path = write_preview(out, &bytes)?;
                            v["preview_path"] = json!(path);
                            v["preview_bytes"] = json!(bytes.len());
                        } else {
                            v["preview_png_base64"] = json!(png_b64(&bytes));
                        }
                        v["preview_mime"] = json!("image/png");
                        if let Some(m) = p.preview_max_px {
                            v["preview_max_px"] = json!(m);
                        }
                    }
                }
                Ok(v.to_string())
            }
            Err(e) => {
                ctx.persist().ok();
                Err(e.to_json().to_string())
            }
        }
    }

    /// 查询：describe 由 Kernel 单源服务（C-03）；critique 测量不移动 head（C-07）。
    #[tool(
        name = "query",
        description = "Query kinds: describe{lod,include_computed,region?} | what_is_at{x_norm,y_norm} | explain_constraint{id} | list_unresolved | resolve{text} | diff_commits{a,b} | scene_info | render{mode?,max_px?,path?} (PNG base64; path writes a file and returns {path,bytes}; max_px thumbnail) | critique{target,loop?,questions?,seed?,roles?} (sync inner) | request_critique{target,loop?,questions?} (async job) | job{id}. store: optional target store dir (default server --store). Structural queries never block on render/evidence."
    )]
    pub async fn query(&self, Parameters(p): Parameters<QueryParams>) -> Result<String, String> {
        let mut s = self.state.lock().await;
        let jobs = s.jobs.clone();
        let ctx = s.ctx(p.store.as_deref())?;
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
                        ctx.kernel
                            .describe_region(lod, ic, [r[0], r[1], r[2], r[3]])
                    }
                    _ => ctx.kernel.describe(lod, ic),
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
                json!(ctx.kernel.elements_in_region([r[0], r[1], r[2], r[3]]))
            }
            "children_of" => {
                let id = strocasso_types::ElementId::from(
                    p.params.get("id").and_then(Value::as_str).unwrap_or(""),
                );
                json!(ctx.kernel.children_of(&id))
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
                json!(ctx.kernel.what_is_at(x, y))
            }
            "explain_constraint" => {
                let id = p.params.get("id").and_then(Value::as_str).unwrap_or("");
                ctx.kernel
                    .explain_constraint(&strocasso_types::ConstraintId::from(id))
            }
            "list_unresolved" => serde_json::to_value(ctx.kernel.list_unresolved()).unwrap(),
            "resolve" => {
                let t = p.params.get("text").and_then(Value::as_str).unwrap_or("");
                json!(ctx.kernel.resolve(t))
            }
            "diff_commits" => {
                let a = CommitId::from(p.params.get("a").and_then(Value::as_str).unwrap_or(""));
                let b = CommitId::from(p.params.get("b").and_then(Value::as_str).unwrap_or(""));
                ctx.kernel
                    .branch_op("mcp", BranchOp::Diff { a, b })
                    .map_err(|e| e.to_json().to_string())?
            }
            "scene_info" => ctx.kernel.scene_info(),
            "critique" => {
                let (target, loop_kind, opts, actor) =
                    parse_critique(&p.params, CriticLoop::Inner)?;
                let report = ctx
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
                let store_arg = p.store.clone();
                let jid = jobs
                    .spawn(JobKind::Critique, Some(idem), async move {
                        let mut st = state.lock().await;
                        let ctx = st.ctx(store_arg.as_deref())?;
                        let report = ctx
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
                json!({"job": jobs.status(&id).await, "result": jobs.result(&id).await})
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
                let max_px = p
                    .params
                    .get("max_px")
                    .and_then(Value::as_u64)
                    .map(|v| v as u32);
                let bytes = ctx
                    .kernel
                    .render_png_sized(mode, max_px)
                    .map_err(|e| e.to_json().to_string())?;
                let canvas = json!({
                    "w": ctx.kernel.scene().canvas.w,
                    "h": ctx.kernel.scene().canvas.h
                });
                if let Some(out) = p.params.get("path").and_then(Value::as_str) {
                    let path = write_preview(out, &bytes)?;
                    json!({
                        "path": path,
                        "bytes": bytes.len(),
                        "mime": "image/png",
                        "mode": mode_str,
                        "canvas": canvas,
                        "max_px": max_px,
                    })
                } else {
                    json!({
                        "png_base64": png_b64(&bytes),
                        "mime": "image/png",
                        "mode": mode_str,
                        "canvas": canvas,
                        "max_px": max_px,
                    })
                }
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

    /// 分支/回滚/撤销/重做/采纳/比较。
    #[tool(
        name = "branch_op",
        description = "Branch operations (flat args, no nesting): {branch_op:'branch', name, from?} | {branch_op:'rollback', commit} = UNDO that commit (head := commit.parent) | {branch_op:'undo_last', steps?} = undo last N commits (default 1) | {branch_op:'redo'} = replay last rollback/undo_last | {branch_op:'adopt', branch, gate_token?} (gated) | {branch_op:'diff', a, b}. store: optional target store dir."
    )]
    pub async fn branch_op(
        &self,
        Parameters(p): Parameters<BranchParams>,
    ) -> Result<String, String> {
        let store_arg = p.store.clone();
        let op = p.into_op()?;
        let mut s = self.state.lock().await;
        let ctx = s.ctx(store_arg.as_deref())?;
        let r = ctx
            .kernel
            .branch_op("mcp_agent", op)
            .map_err(|e| e.to_json().to_string())?;
        ctx.persist()?;
        Ok(r.to_string())
    }

    /// 冻结/接受（C-12：需证据或显式 override）。
    #[tool(
        name = "freeze",
        description = "Freeze targets with reason. Perceptual freeze requires measured/judged evidence report_id or explicit override_reason (audited). declared-only cannot freeze. store: optional target store dir."
    )]
    pub async fn freeze(&self, Parameters(p): Parameters<FreezeParams>) -> Result<String, String> {
        let mut s = self.state.lock().await;
        let ctx = s.ctx(p.store.as_deref())?;
        let op = Op::Freeze {
            targets: p.targets,
            reason: p.reason,
            evidence: p.evidence,
            override_reason: p.override_reason,
        };
        match ctx
            .kernel
            .apply_ops(&p.actor, "freeze", vec![op], None, None)
        {
            Ok(r) => {
                ctx.persist()?;
                Ok(serde_json::to_string(&r).unwrap())
            }
            Err(e) => Err(e.to_json().to_string()),
        }
    }

    /// 导出（闸门 op；scene_json / svg，C-15 消毒）。
    #[tool(
        name = "export",
        description = "Export scene (scene_json | svg). Gated: requires gate token from human approval; agent cannot self-sign. SVG is sanitized (no script/external refs, C-15). store: optional target store dir."
    )]
    pub async fn export(&self, Parameters(p): Parameters<ExportParams>) -> Result<String, String> {
        let mut s = self.state.lock().await;
        let ctx = s.ctx(p.store.as_deref())?;
        let target = json!({"format": p.format});
        match ctx
            .gate
            .authorize(&p.actor, "export", &target, p.gate_token.as_deref())
        {
            strocasso_gate::GateOutcome::Allowed => {}
            strocasso_gate::GateOutcome::Required { request_id } => {
                ctx.persist().ok();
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
            "scene_json" => Ok(serde_json::to_string(ctx.kernel.scene()).unwrap()),
            "svg" => ctx.kernel.export_svg().map_err(|e| e.to_json().to_string()),
            other => Err(json!({"error": "unsupported_format", "format": other}).to_string()),
        }
    }

    /// 场景信息。
    #[tool(
        name = "scene_info",
        description = "Current head, branch, mode, layers, economy, dod, branches. store: optional target store dir (default server --store)."
    )]
    pub async fn scene_info(
        &self,
        Parameters(p): Parameters<SceneInfoParams>,
    ) -> Result<String, String> {
        let mut s = self.state.lock().await;
        let ctx = s.ctx(p.store.as_deref())?;
        Ok(ctx.kernel.scene_info().to_string())
    }
}

/// 预览/渲染落盘（review P1：不回传大 base64，返回路径）。
fn write_preview(path: &str, bytes: &[u8]) -> Result<String, String> {
    let p = PathBuf::from(path);
    if let Some(dir) = p.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
    }
    std::fs::write(&p, bytes).map_err(|e| e.to_string())?;
    Ok(p.display().to_string())
}

/// 面向 agent 的文档资源（编译期嵌入单一事实源，随二进制分发，不依赖网络/仓库访问）。
const COOKBOOK_URI: &str = "strocasso://docs/cookbook.md";
const MCP_TOOLS_URI: &str = "strocasso://docs/mcp_tools.yaml";
const COOKBOOK_DOC: &str = include_str!("../../../api/cookbook.md");
const MCP_TOOLS_DOC: &str = include_str!("../../../api/mcp_tools.yaml");

fn doc_resources() -> Vec<Resource> {
    vec![
        Resource::new(COOKBOOK_URI, "cookbook")
            .with_title("Strocasso 作画 Cookbook")
            .with_description("面向 agent 的作画指南：隐藏规则、样式字段、小步回路、约束与回放。")
            .with_mime_type("text/markdown")
            .with_size(COOKBOOK_DOC.len() as u64),
        Resource::new(MCP_TOOLS_URI, "mcp_tools")
            .with_title("Strocasso MCP 工具面参考")
            .with_description("6 端点参数形状、Op 联合语义、branch_op 与错误契约。")
            .with_mime_type("application/yaml")
            .with_size(MCP_TOOLS_DOC.len() as u64),
    ]
}

#[tool_handler(router = self.tool_router)]
impl rmcp::ServerHandler for StrocassoServer {
    /// 工具 + 文档资源双能力（覆盖 tool_handler 自动生成的 get_info）。
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(Implementation::new(
            "strocasso_mcp",
            env!("CARGO_PKG_VERSION"),
        ))
        .with_instructions(
            "Strocasso: auditable vector-scene kernel for agents. Read resources \
             strocasso://docs/cookbook.md (hidden rules, workflow) and \
             strocasso://docs/mcp_tools.yaml (tool reference) before drawing. \
             Ops reject unknown fields; draw order is (z, id); use remove_stroke/set_z to edit. \
             apply_ops supports dry_run:true (validate without committing), \
             preview_max_px (thumbnail) and preview_path (write PNG to disk). \
             Every tool takes optional store (target store dir; new dir auto-inits a scene). \
             branch_op has flat args; undo_last/redo shortcuts are available.",
        )
    }

    async fn list_resources(
        &self,
        request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        rmcp::handler::server::common::reject_cursor(request.as_ref())?;
        Ok(ListResourcesResult {
            result_type: Some(ResultType::COMPLETE),
            meta: None,
            next_cursor: None,
            ttl_ms: None,
            cache_scope: None,
            resources: doc_resources(),
        })
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let (text, mime) = match request.uri.as_str() {
            COOKBOOK_URI => (COOKBOOK_DOC, "text/markdown"),
            MCP_TOOLS_URI => (MCP_TOOLS_DOC, "application/yaml"),
            other => {
                return Err(McpError::resource_not_found(
                    format!("unknown resource: {other}"),
                    None,
                ))
            }
        };
        Ok(ReadResourceResult::new(vec![
            ResourceContents::text(text, request.uri).with_mime_type(mime)
        ])
        .into())
    }
}

/// 官方降级路径（review）：`strocasso call <tool> --json '<args>'` 复用 MCP 处理器，
/// 宿主未加载 MCP 时不必自写 JSON-RPC 客户端。
pub async fn call_tool_once(
    store: PathBuf,
    render: Option<Arc<dyn RenderBackend>>,
    critic: Option<Arc<dyn CriticBackend>>,
    tool: &str,
    args: Value,
) -> Result<String, String> {
    let server = StrocassoServer::with_backends(store, render, critic)?;
    let params_err = |e: serde_json::Error| json!({"error": format!("params: {e}")}).to_string();
    match tool {
        "apply_ops" => {
            let p: ApplyParams = serde_json::from_value(args).map_err(params_err)?;
            server.apply_ops(Parameters(p)).await
        }
        "query" => {
            let p: QueryParams = serde_json::from_value(args).map_err(params_err)?;
            server.query(Parameters(p)).await
        }
        "branch_op" => {
            let p: BranchParams = serde_json::from_value(args).map_err(params_err)?;
            server.branch_op(Parameters(p)).await
        }
        "freeze" => {
            let p: FreezeParams = serde_json::from_value(args).map_err(params_err)?;
            server.freeze(Parameters(p)).await
        }
        "export" => {
            let p: ExportParams = serde_json::from_value(args).map_err(params_err)?;
            server.export(Parameters(p)).await
        }
        "scene_info" => {
            let p: SceneInfoParams = serde_json::from_value(args).map_err(params_err)?;
            server.scene_info(Parameters(p)).await
        }
        other => Err(json!({
            "error": format!("unknown tool: {other}"),
            "tools": ["apply_ops", "query", "branch_op", "freeze", "export", "scene_info"]
        })
        .to_string()),
    }
}

/// `strocasso selfcheck` 核心：一次跑完 store 可读/可写 → MCP 装配 → 工具面 → scene_info，
/// 并给出可区分的失败原因（review P2：不再静默失败）。
pub fn selfcheck(
    store: PathBuf,
    render: Option<Arc<dyn RenderBackend>>,
    critic: Option<Arc<dyn CriticBackend>>,
) -> Value {
    let store_str = store.display().to_string();
    let initialized = store.join("meta.redb").exists() || store.join("state.json").exists();
    if !initialized {
        return json!({
            "ok": false, "reason": "store_uninitialized", "store": store_str,
            "hint": "运行 `strocasso --store <dir> init`；或让 MCP serve 首次访问该目录时自动 init"
        });
    }
    let probe = store.join(".selfcheck.tmp");
    if let Err(e) = std::fs::write(&probe, b"ok") {
        return json!({
            "ok": false, "reason": "store_not_writable", "store": store_str,
            "detail": e.to_string(),
            "hint": "检查目录权限/只读挂载/磁盘空间"
        });
    }
    let _ = std::fs::remove_file(&probe);

    let server = match StrocassoServer::with_backends(store.clone(), render, critic) {
        Ok(s) => s,
        Err(e) => {
            return json!({
                "ok": false, "reason": "mcp_init_failed", "store": store_str, "detail": e,
                "hint": "store 可能损坏（meta.redb/快照不可读）或证据目录不可打开"
            })
        }
    };
    use rmcp::ServerHandler as _;
    let info = server.get_info();
    let tools = server.tool_router.list_all();
    let n_tools = tools.len();
    let n_resources = doc_resources().len();
    let capabilities = json!({
        "tools": info.capabilities.tools.is_some(),
        "resources": info.capabilities.resources.is_some(),
    });
    let tool_names: Vec<String> = tools.iter().map(|t| t.name.to_string()).collect();
    if n_tools != 6
        || n_resources != 2
        || info.capabilities.tools.is_none()
        || info.capabilities.resources.is_none()
    {
        return json!({
            "ok": false, "reason": "tools_mismatch", "store": store_str,
            "tools": n_tools, "resources": n_resources,
            "capabilities": capabilities, "tool_names": tool_names,
        });
    }
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            return json!({
                "ok": false, "reason": "runtime_failed", "detail": e.to_string()
            })
        }
    };
    let si = rt.block_on(async {
        server
            .scene_info(Parameters(SceneInfoParams { store: None }))
            .await
    });
    match si {
        Ok(txt) => {
            let v: Value = serde_json::from_str(&txt).unwrap_or(Value::Null);
            json!({
                "ok": true, "store": store_str,
                "scene_id": v.get("scene_id"), "head": v.get("head"), "canvas": v.get("canvas"),
                "tools": n_tools, "resources": n_resources, "tool_names": tool_names,
                "capabilities": capabilities,
            })
        }
        Err(e) => json!({
            "ok": false, "reason": "scene_info_failed", "store": store_str, "detail": e,
        }),
    }
}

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
