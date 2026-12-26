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
use strocasso_kernel::{Kernel, Op};
use strocasso_render::HeadlessRenderer;
use strocasso_types::{CriticLoop, CritiqueOpts, ElementId, IdempotencyKey, Lod, Rect, RenderMode};

#[derive(Parser)]
#[command(
    name = "strocasso",
    version,
    about = "LLM-operable composition kernel (Form A)"
)]
struct Cli {
    /// 状态目录（state.json + gate.json）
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

fn load_kernel(store: &std::path::Path, gate: Arc<LocalGateStub>) -> Kernel {
    // B0：证据持久化（judged 重放只取回，C-10）+ Render/Critic 装配（组合根）。
    let evidence = Arc::new(
        strocasso_evidence::FsEvidenceStore::open(store.join("evidence"))
            .expect("evidence store open"),
    );
    Kernel::load(store, Arc::new(InterMetrics::new()), evidence, gate)
        .expect("kernel load (run `strocasso init` first)")
        .with_render(Arc::new(
            HeadlessRenderer::new().with_glyphs(Arc::new(InterMetrics::new())),
        ))
        .with_critic(critic_backend(store))
}

/// B0 仪器选择：STROCASSO_CRITIC=sidecar → Python sidecar（CLIP 内环/VLM 外环）；
/// 缺省 stub（诚实占位，仪器串含 stub）。HF 缓存落 store 下（大盘，home 零写入）。
fn critic_backend(store: &std::path::Path) -> Arc<dyn strocasso_types::CriticBackend> {
    if std::env::var("STROCASSO_CRITIC").as_deref() == Ok("sidecar") {
        let python = std::env::var("STROCASSO_SIDECAR_PYTHON").unwrap_or_else(|_| "python3".into());
        let script = std::env::var("STROCASSO_SIDECAR_SCRIPT")
            .unwrap_or_else(|_| "sidecar/critic.py".into());
        let mut sc = strocasso_jobs::sidecar::SidecarCritic::new(python, script);
        if std::env::var("HF_HOME").is_err() {
            sc = sc.with_env("HF_HOME", store.join("cache/hf").display().to_string());
        }
        if std::env::var("HF_ENDPOINT").is_err() {
            sc = sc.with_env("HF_ENDPOINT", "https://hf-mirror.com");
        }
        Arc::new(sc)
    } else {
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
        } => {
            let mut k = load_kernel(&cli.store, gate.clone());
            let bytes =
                std::fs::read(&ops).unwrap_or_else(|e| fail(json!({"error": e.to_string()})));
            let ops_value: Value = serde_json::from_slice(&bytes)
                .unwrap_or_else(|e| fail(json!({"error": format!("ops parse: {e}")})));
            let arr = ops_value
                .as_array()
                .cloned()
                .unwrap_or_else(|| fail(json!({"error": "ops must be a JSON array"})));
            let parsed: Vec<Op> = serde_json::from_value(Value::Array(arr.clone()))
                .unwrap_or_else(|e| fail(json!({"error": format!("op schema: {e}")})));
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
                    println!("{}", serde_json::to_string_pretty(&r).unwrap());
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
        } => {
            let mut k = load_kernel(&cli.store, gate);
            let d = k.describe(lod_parse(&lod), include_computed);
            println!("{}", serde_json::to_string_pretty(&d).unwrap());
        }
        Cmd::Render { mode, out } => {
            let mut k = load_kernel(&cli.store, gate);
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
            std::fs::write(&out, bytes).unwrap_or_else(|e| fail(json!({"error": e.to_string()})));
            println!("{}", json!({"rendered": out, "mode": mode}));
        }
        Cmd::Critique {
            target,
            r#loop,
            questions,
            seed,
            roles,
        } => {
            let mut k = load_kernel(&cli.store, gate);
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
        Cmd::Info => {
            let k = load_kernel(&cli.store, gate);
            println!("{}", serde_json::to_string_pretty(&k.scene_info()).unwrap());
        }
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
                let kernel = load_kernel(&cli.store, gate.clone());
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
                eprintln!("canvas: http://{addr}/");
                if let Err(e) = strocasso_rest::serve(state, addr).await {
                    eprintln!("serve-http error: {e}");
                    std::process::exit(1);
                }
            });
        }
        Cmd::Export { format, out, actor } => {
            let mut k = load_kernel(&cli.store, gate.clone());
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
        Cmd::Gate { action } => match action {
            GateCmd::Requests => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&gate.requests()).unwrap()
                );
            }
            GateCmd::Approve { request } => {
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
