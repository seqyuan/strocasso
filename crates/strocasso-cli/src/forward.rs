//! 审稿 P5.5：CLI 遇 store_locked 自动转发运行中的 serve-http。
//!
//! 单写者不变量保留（C-09）：写者是常驻 daemon，CLI 退化为薄客户端。
//! serve-http 启动时写 `store/endpoint.json`（url + pid）；CLI 转发前
//! GET /scene_info 验活，stale endpoint（服务已死）→ 落回 store_locked 结构化错误。
//! 仅转发 loopback 地址（endpoint.json 是本地信任域内的提示，仍做白名单校验）。

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 可转发的命令载荷。
pub enum Forward {
    Apply {
        actor: String,
        intent: String,
        ops: Value,
        base: Option<String>,
        idempotent: bool,
        preview: bool,
    },
    Describe {
        lod: String,
        include_computed: bool,
    },
    Info,
    Render {
        mode: String,
        out: PathBuf,
    },
    Critique {
        target: String,
        loop_kind: String,
        questions: Option<String>,
        seed: Option<u64>,
        roles: Option<String>,
    },
    GateRequests,
    GateApprove {
        request: String,
    },
}

/// 尝试转发。Some(结果 JSON) = 已转发（调用方打印并按 error 键决定退出码）；
/// None = 无可用服务（调用方落回 store_locked）。
pub fn try_forward(store: &Path, req: Forward) -> Option<Value> {
    let ep = read_endpoint(store)?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(60))
        .connect_timeout(Duration::from_secs(2))
        .build()
        .ok()?;
    // 验活：stale endpoint 不转发。
    let probe = client.get(format!("{ep}/scene_info")).send().ok()?;
    if !probe.status().is_success() {
        return None;
    }
    Some(dispatch(&client, &ep, req))
}

/// 读 endpoint.json 并做 loopback 白名单校验。
fn read_endpoint(store: &Path) -> Option<String> {
    let bytes = std::fs::read(store.join("endpoint.json")).ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    let url = v
        .get("url")
        .and_then(Value::as_str)?
        .trim_end_matches('/')
        .to_string();
    if url.starts_with("http://127.0.0.1") || url.starts_with("http://localhost") {
        Some(url)
    } else {
        None
    }
}

fn dispatch(client: &reqwest::blocking::Client, ep: &str, req: Forward) -> Value {
    match req {
        Forward::Apply {
            actor,
            intent,
            ops,
            base,
            idempotent,
            preview,
        } => post_json(
            client,
            &format!("{ep}/apply_ops"),
            json!({
                "actor": actor, "intent": intent, "ops": ops,
                "base_commit": base, "idempotent": idempotent, "preview": preview,
            }),
        ),
        Forward::Describe {
            lod,
            include_computed,
        } => get_json(
            client,
            &format!("{ep}/describe?lod={lod}&include_computed={include_computed}"),
        ),
        Forward::Info => get_json(client, &format!("{ep}/scene_info")),
        Forward::Render { mode, out } => render_forward(client, ep, &mode, &out),
        Forward::Critique {
            target,
            loop_kind,
            questions,
            seed,
            roles,
        } => {
            let split = |s: Option<String>| -> Vec<String> {
                s.map(|x| {
                    x.split(',')
                        .map(|p| p.trim().to_owned())
                        .filter(|p| !p.is_empty())
                        .collect()
                })
                .unwrap_or_default()
            };
            let roles_v = roles.map(|x| {
                x.split(',')
                    .map(|p| p.trim().to_owned())
                    .filter(|p| !p.is_empty())
                    .collect::<Vec<_>>()
            });
            post_json(
                client,
                &format!("{ep}/critique"),
                json!({
                    "actor": "cli_user", "target": target, "loop": loop_kind,
                    "questions": split(questions), "seed": seed, "roles": roles_v,
                }),
            )
        }
        Forward::GateRequests => get_json(client, &format!("{ep}/gate/requests")),
        Forward::GateApprove { request } => post_json(
            client,
            &format!("{ep}/gate/approve"),
            json!({"request": request, "by": "cli_user"}),
        ),
    }
}

fn post_json(client: &reqwest::blocking::Client, url: &str, body: Value) -> Value {
    match client.post(url).json(&body).send() {
        Ok(resp) => resp
            .json::<Value>()
            .unwrap_or_else(|e| json!({"error": format!("response parse: {e}")})),
        Err(e) => json!({"error": format!("forward failed: {e}")}),
    }
}

fn get_json(client: &reqwest::blocking::Client, url: &str) -> Value {
    match client.get(url).send() {
        Ok(resp) => resp
            .json::<Value>()
            .unwrap_or_else(|e| json!({"error": format!("response parse: {e}")})),
        Err(e) => json!({"error": format!("forward failed: {e}")}),
    }
}

/// render 经 REST job：POST /render → 轮询 /jobs/{id} → 解码 png_base64 落盘。
fn render_forward(client: &reqwest::blocking::Client, ep: &str, mode: &str, out: &Path) -> Value {
    let start = post_json(client, &format!("{ep}/render"), json!({"mode": mode}));
    let jid = match start.get("job_id").and_then(Value::as_str) {
        Some(j) => j.to_string(),
        None => return start,
    };
    for _ in 0..600 {
        let st = get_json(client, &format!("{ep}/jobs/{jid}"));
        let status = st
            .get("job")
            .and_then(|j| j.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("");
        match status {
            "succeeded" => {
                let b64 = st
                    .get("result")
                    .and_then(|r| r.get("png_base64"))
                    .and_then(Value::as_str);
                let Some(s) = b64 else {
                    return json!({"error": "render job result missing png_base64"});
                };
                use base64::Engine;
                return match base64::engine::general_purpose::STANDARD.decode(s) {
                    Ok(bytes) => match std::fs::write(out, bytes) {
                        Ok(_) => json!({"rendered": out, "mode": mode, "via": "forward"}),
                        Err(e) => json!({"error": e.to_string()}),
                    },
                    Err(e) => json!({"error": format!("png decode: {e}")}),
                };
            }
            "failed" => {
                return json!({
                    "error": "render job failed",
                    "detail": st.get("job").and_then(|j| j.get("error")).cloned().unwrap_or(Value::Null),
                });
            }
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    json!({"error": "render job timeout"})
}
