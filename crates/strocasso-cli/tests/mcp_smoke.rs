//! MCP stdio 端到端冒烟：initialize → tools/list（6 端点）→ tools/call apply_ops/scene_info。

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

fn tmp_store(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("strocasso_mcp_{tag}_{}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn rpc(
    child: &mut Child,
    reader: &mut BufReader<std::process::ChildStdout>,
    id: u64,
    method: &str,
    params: Value,
) -> Value {
    let stdin = child.stdin.as_mut().unwrap();
    let req = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    writeln!(stdin, "{req}").unwrap();
    stdin.flush().unwrap();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).unwrap();
        assert!(n > 0, "server closed stdout");
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if v.get("id").and_then(Value::as_u64) == Some(id) {
            return v;
        }
    }
}

#[test]
fn mcp_stdio_six_tools_and_apply() {
    let store = tmp_store("mcp");
    // init via one-shot CLI.
    let out = Command::new(env!("CARGO_BIN_EXE_strocasso"))
        .arg("--store")
        .arg(&store)
        .arg("init")
        .output()
        .unwrap();
    assert!(out.status.success());

    let mut child = Command::new(env!("CARGO_BIN_EXE_strocasso"))
        .arg("--store")
        .arg(&store)
        .arg("serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());

    // initialize
    let init = rpc(
        &mut child,
        &mut reader,
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "smoke", "version": "0"}
        }),
    );
    assert!(init["result"]["serverInfo"].is_object(), "init: {init}");
    // initialized notification
    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .unwrap();
        stdin.flush().unwrap();
    }
    // tools/list → 6
    let list = rpc(&mut child, &mut reader, 2, "tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    for n in [
        "apply_ops",
        "query",
        "branch_op",
        "freeze",
        "export",
        "scene_info",
    ] {
        assert!(names.contains(&n), "missing tool {n}");
    }
    assert_eq!(tools.len(), 6);

    // apply_ops
    let apply = rpc(
        &mut child,
        &mut reader,
        3,
        "tools/call",
        json!({
            "name": "apply_ops",
            "arguments": {
                "actor": "llm_actor", "intent": "主图",
                "ops": [{"op":"add_element","id":"el_main","role":"main_plot","type":"shape",
                         "size":{"w":"70%canvas.w","h":"70%canvas.h"},"at":{"x":180,"y":120}}]
            }
        }),
    );
    let text = apply["result"]["content"][0]["text"].as_str().unwrap();
    let tx: Value = serde_json::from_str(text).unwrap();
    assert_eq!(tx["status"], "committed", "apply: {apply}");
    // 审稿 P5.3：apply 缺省回显画面。
    assert!(
        tx["preview_png_base64"].as_str().is_some(),
        "apply preview: {tx}"
    );

    // query describe
    let q = rpc(
        &mut child,
        &mut reader,
        4,
        "tools/call",
        json!({
            "name": "query",
            "arguments": {"kind": "describe", "params": {"lod": "full"}}
        }),
    );
    let d: Value =
        serde_json::from_str(q["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(d["layout_summary"].as_str().unwrap().contains("画布"));

    // scene_info
    let si = rpc(
        &mut child,
        &mut reader,
        5,
        "tools/call",
        json!({
            "name": "scene_info", "arguments": {}
        }),
    );
    let info: Value =
        serde_json::from_str(si["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(info["head"], "cm_0002");

    // 审稿 P5.3：query render —— 渲染是查询函数，在 agent 接口上成立。
    let rq = rpc(
        &mut child,
        &mut reader,
        6,
        "tools/call",
        json!({
            "name": "query",
            "arguments": {"kind": "render", "params": {"mode": "formal"}}
        }),
    );
    let rv: Value =
        serde_json::from_str(rq["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(rv["png_base64"].as_str().is_some(), "render: {rv}");
    assert_eq!(rv["mime"], "image/png");

    child.kill().ok();
    child.wait().ok();
    std::fs::remove_dir_all(&store).ok();
}

/// B0 MCP 端到端：critique 同步内环 + request_critique 异步 job + job 轮询；head 不动。
#[test]
fn b0_mcp_critique_sync_and_request_critique_job() {
    let store = tmp_store("b0mcp");
    let out = Command::new(env!("CARGO_BIN_EXE_strocasso"))
        .arg("--store")
        .arg(&store)
        .arg("init")
        .output()
        .unwrap();
    assert!(out.status.success());
    let mut child = Command::new(env!("CARGO_BIN_EXE_strocasso"))
        .arg("--store")
        .arg(&store)
        .arg("serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let _ = rpc(
        &mut child,
        &mut reader,
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "b0smoke", "version": "0"}}),
    );
    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .unwrap();
        stdin.flush().unwrap();
    }

    // add_stroke（B0 中性录入）。
    let apply = rpc(
        &mut child,
        &mut reader,
        2,
        "tools/call",
        json!({"name": "apply_ops", "arguments": {
            "actor": "llm_actor", "intent": "线条",
            "ops": [{"op": "add_stroke", "stroke": {
                "id": "st_012",
                "geometry": {"type": "bezier", "control_points": [[0.31, 0.22], [0.4, 0.5], [0.6, 0.7]], "closure": "open"},
                "dynamics": {"speed_profile": "fast", "pressure_profile": "taper",
                              "jitter": 0.3, "breaks": [], "retrace": false, "overshoot": 0.1},
                "brush": {"prior": "hand_v3.1", "seed": 1234},
                "semantic_candidates": [{"role": "back_contour", "plausibility": 0.62},
                                         {"role": "arm_contour", "plausibility": 0.38}],
                "intent": {"tension": "taut", "economy": "high", "ambiguity": "high"},
                "economy_cost": {"total": 1.8, "n_ctrl": 6, "arc_norm": 0.31, "curv_energy": 0.44},
                "state": "hypothesis", "layer": "content", "z": 2, "parent": null, "provenance": {}
            }}]
        }}),
    );
    let tx: Value =
        serde_json::from_str(apply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(tx["status"], "committed", "apply: {apply}");
    let head = tx["result_commit"].as_str().unwrap().to_owned();

    // critique 同步内环。
    let q = rpc(
        &mut child,
        &mut reader,
        3,
        "tools/call",
        json!({"name": "query", "arguments": {"kind": "critique",
            "params": {"target": "st_012", "seed": 7}}}),
    );
    let rep: Value =
        serde_json::from_str(q["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(
        rep["derived"]["ambiguity_entropy"].as_f64().is_some(),
        "critique: {q}"
    );
    assert_eq!(rep["commit"].as_str().unwrap(), head);

    // request_critique 异步外环 → job。
    let rq = rpc(
        &mut child,
        &mut reader,
        4,
        "tools/call",
        json!({"name": "query", "arguments": {"kind": "request_critique",
            "params": {"target": "st_012", "questions": ["闭合是否完整?"], "seed": 7}}}),
    );
    let rj: Value =
        serde_json::from_str(rq["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let jid = rj["job_id"].as_str().unwrap().to_owned();
    assert!(!jid.is_empty());

    // 轮询 job 至 succeeded（stub judge 即时）。
    let mut result = Value::Null;
    for i in 0..50 {
        let pj = rpc(
            &mut child,
            &mut reader,
            10 + i,
            "tools/call",
            json!({"name": "query", "arguments": {"kind": "job", "params": {"id": jid}}}),
        );
        let pv: Value =
            serde_json::from_str(pj["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        if pv["job"]["status"] == "succeeded" {
            result = pv["result"].clone();
            break;
        }
        assert_ne!(pv["job"]["status"], "failed", "job failed: {pv}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        result["answers"].as_array().unwrap().len() == 1,
        "judged answers: {result}"
    );
    assert_eq!(result["method"], "judge");

    // head 不动（C-07）。
    let si = rpc(
        &mut child,
        &mut reader,
        99,
        "tools/call",
        json!({"name": "scene_info", "arguments": {}}),
    );
    let siv: Value =
        serde_json::from_str(si["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(siv["head"].as_str().unwrap(), head);

    child.kill().ok();
    child.wait().ok();
    std::fs::remove_dir_all(&store).ok();
}
