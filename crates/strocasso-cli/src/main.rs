//! strocasso CLI —— 形态 A 组合根（进程可合，边界不可合，ADR-0003）。
//! token 走 env/stdin，不走 argv（C-08）；gate approve 是人工通道。

use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use strocasso_evidence::InMemoryEvidence;
use strocasso_fonts::InterMetrics;
use strocasso_gate::{Gate, LocalGateStub};
mod forward;

use forward::Forward;
use strocasso_kernel::{Kernel, KernelError, Op};
use strocasso_render::HeadlessRenderer;
use strocasso_types::{CriticLoop, CritiqueOpts, ElementId, IdempotencyKey, Lod, Rect, RenderMode};

#[derive(Parser)]
#[command(
    name = "strocasso",
    version,
    about = "LLM-operable composition kernel (Form A)"
)]
struct Cli {
    /// 状态目录（meta.db + gate.json + snapshots/）
    #[arg(long, default_value = ".strocasso", global = true)]
    store: PathBuf,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// 初始化空场景
    Init {
        #[arg(long, default_value = "s_001")]
        id: String,
        /// 画布尺寸 WxH（如 1600x900）；缺省 1200x800
        #[arg(long)]
        canvas: Option<String>,
    },
    /// 批量事务（ops JSON 数组文件）
    Apply {
        #[arg(long)]
        ops: PathBuf,
        #[arg(long)]
        base: Option<String>,
        #[arg(long, default_value = "cli_user")]
        actor: String,
        #[arg(long, default_value = "")]
        intent: String,
        /// 构造幂等键 (actor, scene, ops_hash)
        #[arg(long)]
        idempotent: bool,
        /// 提交后回显画面（审稿 P5.3）
        #[arg(long)]
        preview: bool,
        /// 干跑校验：只执行+求解并打印 diff/solver_facts，不提交、不移动 head
        #[arg(long)]
        dry_run: bool,
    },
    /// 结构化描述（Kernel 单源，C-03）
    Describe {
        #[arg(long, default_value = "relations")]
        lod: String,
        #[arg(long)]
        include_computed: bool,
    },
    /// headless 渲染 PNG
    Render {
        #[arg(long, default_value = "formal")]
        mode: String,
        #[arg(long)]
        out: PathBuf,
    },
    /// B0：Critic 测量（不提交、不移动 head，C-07；证据落盘）
    Critique {
        target: String,
        /// inner | outer
        #[arg(long, default_value = "inner")]
        r#loop: String,
        /// 外环问卷（逗号分隔）
        #[arg(long)]
        questions: Option<String>,
        #[arg(long)]
        seed: Option<u64>,
        /// role 词表（逗号分隔；缺省 = 候选 ∪ 场景角色）
        #[arg(long)]
        roles: Option<String>,
    },
    /// 场景信息
    Info,
    /// MCP stdio 服务（agent 接入）
    Serve,
    /// REST/WS + 画布服务（UI 接入）
    ServeHttp {
        #[arg(long, default_value = "8080")]
        port: u16,
    },
    /// 导出（闸门 op；token 走 GATE_TOKEN env，不落 argv，C-08）
    Export {
        #[arg(long, default_value = "scene_json")]
        format: String,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value = "cli_user")]
        actor: String,
    },
    /// 闸门（人工通道）
    Gate {
        #[command(subcommand)]
        action: GateCmd,
    },
    /// 官方降级客户端：直接调用 MCP 工具（宿主未加载 MCP 时用）
    Call {
        /// 工具名：apply_ops / query / branch_op / freeze / export / scene_info
        tool: String,
        /// JSON 参数：字符串、@file，或 - / 缺省 = stdin
        #[arg(long)]
        json: Option<String>,
    },
    /// 自检：store 可读/可写 → MCP 装配 → 6 工具 + 2 资源 → scene_info
    Selfcheck,
}

#[derive(Subcommand)]
enum GateCmd {
    Requests,
    Approve {
        #[arg(long)]
        request: String,
    },
}

/// 解析 --canvas WxH（审稿 P1.4）；上限 8192 = 渲染器边界。
fn parse_canvas(s: &str) -> Result<strocasso_types::Canvas, String> {
    let (ws, hs) = s
        .split_once(['x', 'X'])
        .ok_or_else(|| "expected WxH, e.g. 1600x900".to_string())?;
    let w: f64 = ws.trim().parse().map_err(|_| "bad width".to_string())?;
    let h: f64 = hs.trim().parse().map_err(|_| "bad height".to_string())?;
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 || w > 8192.0 || h > 8192.0 {
        return Err("canvas must be finite, positive, <= 8192".into());
    }
    Ok(strocasso_types::Canvas {
        w,
        h,
        unit: "px".into(),
    })
}

fn load_gate(store: &std::path::Path) -> Arc<LocalGateStub> {
    match std::fs::read(store.join("gate.json")) {
        Ok(bytes) => {
            let v: Value = serde_json::from_slice(&bytes).expect("gate.json");
            Arc::new(LocalGateStub::restore(v).expect("gate state"))
        }
        Err(_) => Arc::new(LocalGateStub::new()),
    }
}

fn save_gate(store: &std::path::Path, gate: &LocalGateStub) {
    std::fs::create_dir_all(store).ok();
    std::fs::write(
        store.join("gate.json"),
        serde_json::to_vec_pretty(&gate.snapshot()).unwrap(),
    )
    .ok();
}

fn load_kernel(store: &std::path::Path, gate: Arc<LocalGateStub>) -> Result<Kernel, KernelError> {
    // B0：证据持久化（judged 重放只取回，C-10）+ Render/Critic 装配（组合根）。
    let evidence = Arc::new(
        strocasso_evidence::FsEvidenceStore::open(store.join("evidence"))
            .expect("evidence store open"),
    );
    Ok(
        Kernel::load(store, Arc::new(InterMetrics::new()), evidence, gate)?
            .with_render(Arc::new(
                HeadlessRenderer::new().with_glyphs(Arc::new(InterMetrics::new())),
            ))
            .with_critic(critic_backend(store)),
    )
}

/// 审稿 P5.5：StoreLocked → 转发运行中的 serve-http；无服务 → 落回结构化错误。
fn forward_or_fail(store: &std::path::Path, req: Forward, e: KernelError) -> ! {
    if matches!(e, KernelError::StoreLocked(_)) {
        if let Some(v) = forward::try_forward(store, req) {
            println!("{}", serde_json::to_string_pretty(&v).unwrap());
            std::process::exit(if v.get("error").is_some() { 1 } else { 0 });
        }
    }
    fail(e.to_json())
}

/// B0 仪器选择（审稿 P6.3 自动探测）。STROCASSO_CRITIC=sidecar/stub 显式指定；
/// 缺省自动：显式配置的 sidecar python（STROCASSO_SIDECAR_PYTHON）+ 脚本均在 → sidecar，
/// 否则 stub（诚实占位，仪器串含 stub，并 eprintln 显式标注）。
///
/// HF 缓存落 store 下（大盘，home 零写入）。
fn critic_backend(store: &std::path::Path) -> Arc<dyn strocasso_types::CriticBackend> {
    let mode = std::env::var("STROCASSO_CRITIC").ok();
    let script =
        std::env::var("STROCASSO_SIDECAR_SCRIPT").unwrap_or_else(|_| "sidecar/critic.py".into());
    let python_env = std::env::var("STROCASSO_SIDECAR_PYTHON").ok();
    let use_sidecar = match mode.as_deref() {
        Some("sidecar") => true,
        Some("stub") => false,
        _ => {
            let script_ok = std::path::Path::new(&script).exists();
            let python_ok = python_env
                .as_ref()
                .map(|p| std::path::Path::new(p).exists())
                .unwrap_or(false);
            script_ok && python_ok
        }
    };
    if use_sidecar {
        let python = python_env.unwrap_or_else(|| "python3".into());
        let mut sc = strocasso_jobs::sidecar::SidecarCritic::new(python, script);
        if std::env::var("HF_HOME").is_err() {
            sc = sc.with_env("HF_HOME", store.join("cache/hf").display().to_string());
        }
        if std::env::var("HF_ENDPOINT").is_err() {
            sc = sc.with_env("HF_ENDPOINT", "https://hf-mirror.com");
        }
        Arc::new(sc)
    } else {
        // 缺省 stub：仪器串含 stub（C-02 诚实占位，报告内显式标注）。
        Arc::new(strocasso_types::StubCritic)
    }
}

fn lod_parse(s: &str) -> Lod {
    match s {
        "regions" => Lod::Regions,
        "full" => Lod::Full,
        _ => Lod::Relations,
    }
}

fn mode_parse(s: &str) -> RenderMode {
    match s {
        "draft" => RenderMode::Draft,
        "line_only" => RenderMode::LineOnly,
        "underdrawing" => RenderMode::Underdrawing,
        "debug" => RenderMode::Debug,
        _ => RenderMode::Formal,
    }
}

fn fail(v: Value) -> ! {
    println!("{}", serde_json::to_string_pretty(&v).unwrap());
    std::process::exit(1);
}

fn main() {
    let cli = Cli::parse();
    let gate = load_gate(&cli.store);
    match cli.cmd {
        Cmd::Init { id, canvas } => {
            let cv = match canvas {
                Some(s) => parse_canvas(&s).unwrap_or_else(|e| fail(json!({"error": e}))),
                None => Default::default(),
            };
            let scene = strocasso_kernel::dag::empty_scene(&id, cv);
            let k = Kernel::new(
                scene,
                Arc::new(InterMetrics::new()),
                Arc::new(InMemoryEvidence::new()),
                gate.clone(),
            );
            k.save(&cli.store).unwrap_or_else(|e| fail(e.to_json()));
            save_gate(&cli.store, &gate);
            println!("{}", json!({"initialized": id, "head": k.head()}));
        }
        Cmd::Apply {
            ops,
            base,
            actor,
            intent,
            idempotent,
            preview,
            dry_run,
        } => {
            let bytes =
                std::fs::read(&ops).unwrap_or_else(|e| fail(json!({"error": e.to_string()})));
            let ops_value: Value = serde_json::from_slice(&bytes)
                .unwrap_or_else(|e| fail(json!({"error": format!("ops parse: {e}")})));
            let arr = ops_value
                .as_array()
                .cloned()
                .unwrap_or_else(|| fail(json!({"error": "ops must be a JSON array"})));
            let mut k = match load_kernel(&cli.store, gate.clone()) {
                Ok(k) => k,
                Err(e) => forward_or_fail(
                    &cli.store,
                    Forward::Apply {
                        actor,
                        intent,
                        ops: Value::Array(arr),
                        base,
                        idempotent,
                        preview,
                    },
                    e,
                ),
            };
            let parsed: Vec<Op> = serde_json::from_value(Value::Array(arr.clone()))
                .unwrap_or_else(|e| fail(json!({"error": format!("op schema: {e}")})));
            if dry_run {
                // 干跑：不提交、不移动 head、不写去重表；失败与提交路径同一套结构化拒绝。
                match load_kernel(&cli.store, gate.clone()) {
                    Ok(k) => {
                        let base = base.map(strocasso_types::CommitId::from);
                        match k.validate_ops(&actor, &parsed, base) {
                            Ok(rep) => println!(
                                "{}",
                                serde_json::to_string_pretty(&json!({
                                    "status": "dry_run",
                                    "valid": rep.valid,
                                    "head": k.head(),
                                    "diff": rep.diff,
                                    "solver_facts": rep.solver_facts,
                                    "affected_regions": rep.affected_regions,
                                    "warnings": rep.warnings,
                                    "hints": rep.hints,
                                }))
                                .unwrap()
                            ),
                            Err(e) => fail(e.to_json()),
                        }
                    }
                    Err(e) => fail(e.to_json()),
                }
                return;
            }
            let idem = if idempotent {
                // 键必须与 apply_ops 内部一致：对解析后的 ops 规范化序列化再哈希。
                let canonical = serde_json::to_value(&parsed)
                    .unwrap_or_else(|e| fail(json!({"error": e.to_string()})));
                Some(
                    IdempotencyKey::new(
                        &actor,
                        k.scene().scene_id.clone(),
                        canonical.as_array().unwrap(),
                    )
                    .unwrap_or_else(|e| fail(json!({"error": e.to_string()}))),
                )
            } else {
                None
            };
            let base = base.map(strocasso_types::CommitId::from);
            match k.apply_ops(&actor, &intent, parsed, base, idem) {
                Ok(r) => {
                    k.save(&cli.store).unwrap_or_else(|e| fail(e.to_json()));
                    save_gate(&cli.store, &gate);
                    let mut v = serde_json::to_value(&r).unwrap();
                    if preview {
                        if let Ok(bytes) = k.render_png(RenderMode::Formal) {
                            use base64::Engine;
                            v["preview_png_base64"] =
                                json!(base64::engine::general_purpose::STANDARD.encode(bytes));
                            v["preview_mime"] = json!("image/png");
                        }
                    }
                    println!("{}", serde_json::to_string_pretty(&v).unwrap());
                }
                Err(e) => {
                    save_gate(&cli.store, &gate); // 审批请求也要持久化
                    fail(e.to_json());
                }
            }
        }
        Cmd::Describe {
            lod,
            include_computed,
        } => match load_kernel(&cli.store, gate) {
            Ok(mut k) => {
                let d = k.describe(lod_parse(&lod), include_computed);
                println!("{}", serde_json::to_string_pretty(&d).unwrap());
            }
            Err(e) => forward_or_fail(
                &cli.store,
                Forward::Describe {
                    lod,
                    include_computed,
                },
                e,
            ),
        },
        Cmd::Render { mode, out } => match load_kernel(&cli.store, gate) {
            Ok(mut k) => {
                let d = k.describe(Lod::Full, false);
                let values: BTreeMap<ElementId, Rect> = d
                    .elements
                    .iter()
                    .map(|e| {
                        let [x, y, w, h] = e.bbox_px;
                        (e.id.clone(), Rect { x, y, w, h })
                    })
                    .collect();
                let renderer = HeadlessRenderer::new().with_glyphs(Arc::new(InterMetrics::new()));
                let bytes = renderer
                    .render_png(k.scene(), &values, mode_parse(&mode))
                    .unwrap_or_else(|e| fail(json!({"error": e.to_string()})));
                std::fs::write(&out, bytes)
                    .unwrap_or_else(|e| fail(json!({"error": e.to_string()})));
                println!("{}", json!({"rendered": out, "mode": mode}));
            }
            Err(e) => forward_or_fail(&cli.store, Forward::Render { mode, out }, e),
        },
        Cmd::Critique {
            target,
            r#loop,
            questions,
            seed,
            roles,
        } => match load_kernel(&cli.store, gate) {
            Ok(mut k) => {
                let loop_kind = if r#loop == "outer" {
                    CriticLoop::Outer
                } else {
                    CriticLoop::Inner
                };
                let split = |s: Option<String>| -> Option<Vec<String>> {
                    s.map(|x| {
                        x.split(',')
                            .map(|p| p.trim().to_owned())
                            .filter(|p| !p.is_empty())
                            .collect()
                    })
                };
                let opts = CritiqueOpts {
                    questions: split(questions).unwrap_or_default(),
                    seed,
                    roles: split(roles),
                };
                match k.request_critique("cli_user", &target, loop_kind, opts) {
                    // C-07：测量不重写 state.json；证据已经 FsEvidenceStore 落盘。
                    Ok(report) => println!("{}", serde_json::to_string_pretty(&report).unwrap()),
                    Err(e) => fail(e.to_json()),
                }
            }
            Err(e) => forward_or_fail(
                &cli.store,
                Forward::Critique {
                    target,
                    loop_kind: r#loop,
                    questions,
                    seed,
                    roles,
                },
                e,
            ),
        },
        Cmd::Info => match load_kernel(&cli.store, gate) {
            Ok(k) => println!("{}", serde_json::to_string_pretty(&k.scene_info()).unwrap()),
            Err(e) => forward_or_fail(&cli.store, Forward::Info, e),
        },
        Cmd::Serve => {
            let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
            rt.block_on(async {
                let render = Some(Arc::new(
                    HeadlessRenderer::new().with_glyphs(Arc::new(InterMetrics::new())),
                ) as Arc<dyn strocasso_types::RenderBackend>);
                let critic = Some(critic_backend(&cli.store));
                if let Err(e) =
                    strocasso_mcp::serve_stdio_with_backends(cli.store, render, critic).await
                {
                    eprintln!("serve error: {e}");
                    std::process::exit(1);
                }
            });
        }
        Cmd::ServeHttp { port } => {
            let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
            rt.block_on(async {
                let gate = load_gate(&cli.store);
                let jobs = strocasso_jobs::JobManager::new();
                let kernel =
                    load_kernel(&cli.store, gate.clone()).unwrap_or_else(|e| fail(e.to_json()));
                let kernel = strocasso_rest::wire_events(kernel, &jobs);
                let state = strocasso_rest::RestState {
                    kernel: std::sync::Arc::new(tokio::sync::Mutex::new(kernel)),
                    gate,
                    jobs,
                    store: cli.store.clone(),
                    renderer: std::sync::Arc::new(
                        strocasso_render::HeadlessRenderer::new()
                            .with_glyphs(std::sync::Arc::new(InterMetrics::new())),
                    ),
                };
                let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
                // 审稿 P5.5：advertise endpoint，供 CLI 遇锁转发（进程退出时清除）。
                let ep =
                    json!({"url": format!("http://127.0.0.1:{port}"), "pid": std::process::id()});
                std::fs::create_dir_all(&cli.store).ok();
                std::fs::write(
                    cli.store.join("endpoint.json"),
                    serde_json::to_vec_pretty(&ep).unwrap(),
                )
                .ok();
                eprintln!("canvas: http://{addr}/");
                let res = strocasso_rest::serve(state, addr).await;
                std::fs::remove_file(cli.store.join("endpoint.json")).ok();
                if let Err(e) = res {
                    eprintln!("serve-http error: {e}");
                    std::process::exit(1);
                }
            });
        }
        Cmd::Export { format, out, actor } => {
            let mut k = load_kernel(&cli.store, gate.clone()).unwrap_or_else(|e| fail(e.to_json()));
            let token = std::env::var("GATE_TOKEN").ok();
            let target = json!({"format": format});
            match gate.authorize(&actor, "export", &target, token.as_deref()) {
                strocasso_gate::GateOutcome::Allowed => {}
                strocasso_gate::GateOutcome::Required { request_id } => {
                    save_gate(&cli.store, &gate);
                    fail(
                        json!({"error": "gate_required", "request_id": request_id, "op": "export"}),
                    );
                }
                strocasso_gate::GateOutcome::Denied { reason } => {
                    fail(json!({"error": "gate_denied", "reason": reason}));
                }
            }
            let content = match format.as_str() {
                "svg" => k.export_svg().unwrap_or_else(|e| fail(e.to_json())),
                "scene_json" => serde_json::to_string_pretty(k.scene()).unwrap(),
                other => fail(json!({"error": "unsupported_format", "format": other})),
            };
            std::fs::write(&out, content).unwrap_or_else(|e| fail(json!({"error": e.to_string()})));
            println!("{}", json!({"exported": out, "format": format}));
        }
        Cmd::Call { tool, json } => {
            let args_text = match json.as_deref() {
                None | Some("-") => {
                    use std::io::Read;
                    let mut buf = String::new();
                    std::io::stdin()
                        .read_to_string(&mut buf)
                        .unwrap_or_else(|e| fail(json!({"error": e.to_string()})));
                    buf
                }
                Some(s) if s.starts_with('@') => std::fs::read_to_string(&s[1..])
                    .unwrap_or_else(|e| fail(json!({"error": e.to_string()}))),
                Some(s) => s.to_owned(),
            };
            let args: Value = if args_text.trim().is_empty() {
                json!({})
            } else {
                serde_json::from_str(&args_text)
                    .unwrap_or_else(|e| fail(json!({"error": format!("json args: {e}")})))
            };
            let render = Some(Arc::new(
                HeadlessRenderer::new().with_glyphs(Arc::new(InterMetrics::new())),
            ) as Arc<dyn strocasso_types::RenderBackend>);
            let critic = Some(critic_backend(&cli.store));
            let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
            match rt.block_on(strocasso_mcp::call_tool_once(
                cli.store.clone(),
                render,
                critic,
                &tool,
                args,
            )) {
                Ok(text) => match serde_json::from_str::<Value>(&text) {
                    Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap()),
                    Err(_) => println!("{text}"),
                },
                Err(e) => fail(serde_json::from_str::<Value>(&e).unwrap_or(json!({"error": e}))),
            }
        }
        Cmd::Selfcheck => {
            let render = Some(Arc::new(
                HeadlessRenderer::new().with_glyphs(Arc::new(InterMetrics::new())),
            ) as Arc<dyn strocasso_types::RenderBackend>);
            let critic = Some(critic_backend(&cli.store));
            let report = strocasso_mcp::selfcheck(cli.store.clone(), render, critic);
            let ok = report.get("ok").and_then(Value::as_bool).unwrap_or(false);
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
            if !ok {
                std::process::exit(1);
            }
        }
        Cmd::Gate { action } => match action {
            GateCmd::Requests => {
                if let Some(v) = forward::try_forward(&cli.store, Forward::GateRequests) {
                    println!("{}", serde_json::to_string_pretty(&v).unwrap());
                    std::process::exit(if v.get("error").is_some() { 1 } else { 0 });
                }
                println!(
                    "{}",
                    serde_json::to_string_pretty(&gate.requests()).unwrap()
                );
            }
            GateCmd::Approve { request } => {
                if let Some(v) = forward::try_forward(
                    &cli.store,
                    Forward::GateApprove {
                        request: request.clone(),
                    },
                ) {
                    println!("{}", serde_json::to_string_pretty(&v).unwrap());
                    std::process::exit(if v.get("error").is_some() { 1 } else { 0 });
                }
                let rid = strocasso_types::RequestId::from(request);
                match gate.approve(&rid, "cli_user") {
                    Ok(token) => {
                        save_gate(&cli.store, &gate);
                        // token 走 stdout 供 env/stdin 传递，不落 argv（C-08）。
                        println!("{}", json!({"token": token}));
                    }
                    Err(e) => fail(json!({"error": e.to_string()})),
                }
            }
        },
    }
}
