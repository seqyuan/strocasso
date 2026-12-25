//! strocasso CLI —— 形态 A 组合根（进程可合，边界不可合，ADR-0003）。
//! token 走 env/stdin，不走 argv（C-08）；gate approve 是人工通道。

use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use strocasso_evidence::InMemoryEvidence;
use strocasso_fonts::StubMetrics;
use strocasso_gate::{Gate, LocalGateStub};
use strocasso_kernel::{Kernel, Op};
use strocasso_render::HeadlessRenderer;
use strocasso_types::{ElementId, IdempotencyKey, Lod, Rect, RenderMode};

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
    /// 场景信息
    Info,
    /// MCP stdio 服务（agent 接入）
    Serve,
    /// REST/WS + 画布服务（UI 接入）
    ServeHttp {
        #[arg(long, default_value = "8080")]
        port: u16,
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
    Kernel::load(
        store,
        Arc::new(StubMetrics),
        Arc::new(InMemoryEvidence::new()),
        gate,
    )
    .expect("kernel load (run `strocasso init` first)")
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
        Cmd::Init { id } => {
            let scene = strocasso_kernel::dag::empty_scene(&id, Default::default());
            let k = Kernel::new(
                scene,
                Arc::new(StubMetrics),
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
            let renderer = HeadlessRenderer::new();
            let bytes = renderer
                .render_png(k.scene(), &values, mode_parse(&mode))
                .unwrap_or_else(|e| fail(json!({"error": e.to_string()})));
            std::fs::write(&out, bytes).unwrap_or_else(|e| fail(json!({"error": e.to_string()})));
            println!("{}", json!({"rendered": out, "mode": mode}));
        }
        Cmd::Info => {
            let k = load_kernel(&cli.store, gate);
            println!("{}", serde_json::to_string_pretty(&k.scene_info()).unwrap());
        }
        Cmd::Serve => {
            let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
            rt.block_on(async {
                if let Err(e) = strocasso_mcp::serve_stdio(cli.store).await {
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
                    renderer: std::sync::Arc::new(strocasso_render::HeadlessRenderer::new()),
                };
                let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
                eprintln!("canvas: http://{addr}/");
                if let Err(e) = strocasso_rest::serve(state, addr).await {
                    eprintln!("serve-http error: {e}");
                    std::process::exit(1);
                }
            });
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
