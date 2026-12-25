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

    child.kill().ok();
    child.wait().ok();
    std::fs::remove_dir_all(&store).ok();
}
