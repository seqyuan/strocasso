//! MCP stdio 端到端冒烟：initialize → tools/list（6 工具）→ tools/call apply_ops/scene_info → 文档资源。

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

/// 反馈修复端到端：tools/list 内嵌 Op schema 与 branch_op 扁平 schema；文档资源可读；
/// remove_stroke/set_z 可用；未知字段与嵌套 branch_op 被拒。
#[test]
fn mcp_docs_resource_schema_and_edit_ops() {
    let store = tmp_store("edit");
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
    let init = rpc(
        &mut child,
        &mut reader,
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "edit", "version": "0"}}),
    );
    assert!(
        init["result"]["capabilities"]["resources"].is_object(),
        "resources capability: {init}"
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

    // tools/list：apply_ops.ops 内嵌 Op 联合（含 remove_stroke/set_z）；
    // branch_op 为扁平 schema（顶层 branch_op + 字段说明）。
    let list = rpc(&mut child, &mut reader, 2, "tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    let apply = tools.iter().find(|t| t["name"] == "apply_ops").unwrap();
    let items = &apply["inputSchema"]["properties"]["ops"]["items"];
    let variants = items["oneOf"].as_array().expect("Op oneOf schema");
    let op_names: Vec<&str> = variants
        .iter()
        .filter_map(|v| v["properties"]["op"]["enum"][0].as_str())
        .collect();
    assert!(
        op_names.contains(&"remove_stroke"),
        "ops schema: {op_names:?}"
    );
    assert!(op_names.contains(&"set_z"));
    let branch = tools.iter().find(|t| t["name"] == "branch_op").unwrap();
    let bprops = &branch["inputSchema"]["properties"];
    assert_eq!(branch["inputSchema"]["required"][0], "branch_op");
    assert!(
        bprops["commit"]["description"]
            .as_str()
            .unwrap()
            .contains("parent"),
        "rollback semantics documented: {bprops}"
    );

    // resources/list + resources/read（文档不再需要去 GitHub 抓）
    let rl = rpc(&mut child, &mut reader, 3, "resources/list", json!({}));
    let res = rl["result"]["resources"].as_array().unwrap();
    let uris: Vec<&str> = res.iter().map(|r| r["uri"].as_str().unwrap()).collect();
    assert!(uris.contains(&"strocasso://docs/cookbook.md"), "{uris:?}");
    assert!(
        uris.contains(&"strocasso://docs/mcp_tools.yaml"),
        "{uris:?}"
    );
    let rr = rpc(
        &mut child,
        &mut reader,
        4,
        "resources/read",
        json!({"uri": "strocasso://docs/cookbook.md"}),
    );
    let cookbook = rr["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(cookbook.contains("remove_stroke") && cookbook.contains("set_z"));

    // add_stroke → set_z → 未知字段拒绝 → remove_stroke
    let apply_call = |ops: Value| json!({"name": "apply_ops", "arguments": {"actor": "llm_actor", "preview": false, "ops": ops}});
    let a = rpc(
        &mut child,
        &mut reader,
        5,
        "tools/call",
        apply_call(json!([{"op":"add_stroke","stroke":{"id":"s_edit","z":10,
                "geometry":{"type":"polyline","control_points":[[0.1,0.1],[0.2,0.2]],"closure":"open"}}}])),
    );
    let tx: Value =
        serde_json::from_str(a["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(tx["status"], "committed", "{a}");
    let a = rpc(
        &mut child,
        &mut reader,
        6,
        "tools/call",
        apply_call(json!([{"op":"set_z","id":"s_edit","z":30}])),
    );
    let tx: Value =
        serde_json::from_str(a["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(tx["status"], "committed", "{a}");
    let a = rpc(
        &mut child,
        &mut reader,
        7,
        "tools/call",
        apply_call(json!([{"op":"set_stroke_style","id":"s_edit","z":40}])),
    );
    assert_eq!(
        a["result"]["isError"], true,
        "unknown field must be rejected: {a}"
    );
    let a = rpc(
        &mut child,
        &mut reader,
        8,
        "tools/call",
        apply_call(json!([{"op":"remove_stroke","id":"s_edit"}])),
    );
    let tx: Value =
        serde_json::from_str(a["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(tx["status"], "committed", "{a}");
    assert!(tx["diff"]["removed"]
        .as_array()
        .unwrap()
        .contains(&json!("s_edit")));
    let q = rpc(
        &mut child,
        &mut reader,
        9,
        "tools/call",
        json!({"name": "query", "arguments": {"kind": "describe", "params": {"lod": "full"}}}),
    );
    let d: Value =
        serde_json::from_str(q["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        d["strokes"].as_array().unwrap().len(),
        0,
        "stroke removed: {d}"
    );

    // branch_op：嵌套 {"op":{...}} 明确报错；扁平可用
    let b = rpc(
        &mut child,
        &mut reader,
        10,
        "tools/call",
        json!({"name": "branch_op", "arguments": {"op": {"branch_op": "diff", "a": "cm_0001", "b": "cm_0001"}}}),
    );
    assert_eq!(b["result"]["isError"], true, "nested op must fail: {b}");
    let b = rpc(
        &mut child,
        &mut reader,
        11,
        "tools/call",
        json!({"name": "branch_op", "arguments": {"branch_op": "diff", "a": "cm_0001", "b": "cm_0002"}}),
    );
    assert!(
        b["result"]["isError"] == false && b["result"]["content"][0]["text"].is_string(),
        "flat branch_op works: {b}"
    );

    child.kill().ok();
    child.wait().ok();
    std::fs::remove_dir_all(&store).ok();
}

/// review：多 store 参数、dry_run、preview_path/preview_max_px、render path、undo_last/redo、
/// schema examples。
#[test]
fn mcp_review_store_param_dry_run_preview_undo() {
    let store = tmp_store("review2");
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
    let init = rpc(
        &mut child,
        &mut reader,
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "review", "version": "0"}}),
    );
    assert!(init["result"]["serverInfo"].is_object());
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

    // op schema 每变体带 examples
    let list = rpc(&mut child, &mut reader, 2, "tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    let apply = tools.iter().find(|t| t["name"] == "apply_ops").unwrap();
    let variants = apply["inputSchema"]["properties"]["ops"]["items"]["oneOf"]
        .as_array()
        .unwrap();
    for v in variants {
        let name = v["properties"]["op"]["enum"][0].as_str().unwrap();
        assert_eq!(v["examples"][0]["op"], json!(name), "{name} example");
    }

    let call = |child: &mut Child, reader: &mut BufReader<_>, id: u64, name: &str, args: Value| {
        let r = rpc(
            child,
            reader,
            id,
            "tools/call",
            json!({"name": name, "arguments": args}),
        );
        let txt = r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned();
        let err = r["result"]["isError"].as_bool().unwrap_or(false);
        (serde_json::from_str::<Value>(&txt).unwrap(), err)
    };

    let ops = json!([
        {"op": "add_primitive", "id": "circ", "kind": "circle", "center": [0.5, 0.5], "r": 0.3}
    ]);

    // dry_run：不提交、不移动 head
    let (v, err) = call(
        &mut child,
        &mut reader,
        3,
        "apply_ops",
        json!({"actor": "a", "preview": false, "dry_run": true, "ops": ops}),
    );
    assert!(!err, "{v}");
    assert_eq!(v["status"], "dry_run");
    assert_eq!(v["head"], "cm_0001");
    let (si, _) = call(&mut child, &mut reader, 4, "scene_info", json!({}));
    assert_eq!(si["head"], "cm_0001");

    // preview_path + preview_max_px：写文件，不回 base64
    let preview_file = store.join("preview_thumb.png");
    let (v, err) = call(
        &mut child,
        &mut reader,
        5,
        "apply_ops",
        json!({"actor": "a", "preview": true, "preview_max_px": 200,
               "preview_path": preview_file.display().to_string(), "ops": ops}),
    );
    assert!(!err, "{v}");
    assert_eq!(v["status"], "committed");
    assert!(
        v.get("preview_png_base64").is_none(),
        "no base64 when path given"
    );
    assert_eq!(v["preview_path"], json!(preview_file.display().to_string()));
    let png = std::fs::read(&preview_file).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    assert!(w.max(h) <= 200, "thumbnail {w}x{h}");

    // render path + max_px
    let out_png = store.join("render_thumb.png");
    let (v, err) = call(
        &mut child,
        &mut reader,
        6,
        "query",
        json!({"kind": "render", "params": {"max_px": 100,
               "path": out_png.display().to_string()}}),
    );
    assert!(!err, "{v}");
    assert!(v.get("png_base64").is_none());
    assert!(v["path"].as_str().unwrap().ends_with("render_thumb.png"));
    let png = std::fs::read(&out_png).unwrap();
    let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    assert!(w.max(h) <= 100, "render thumbnail {w}x{h}");

    // 多 store：store 参数指向新目录 → 自动 init 新场景
    let store2 = store.join("scene2");
    let (v, err) = call(
        &mut child,
        &mut reader,
        7,
        "apply_ops",
        json!({"store": store2.display().to_string(), "actor": "a", "preview": false,
               "ops": ops}),
    );
    assert!(!err, "{v}");
    assert_eq!(v["status"], "committed");
    let (si2, _) = call(
        &mut child,
        &mut reader,
        8,
        "scene_info",
        json!({"store": store2.display().to_string()}),
    );
    assert_eq!(si2["scene_id"], "scene2");
    assert_eq!(si2["head"], "cm_0002");
    let (si, _) = call(&mut child, &mut reader, 9, "scene_info", json!({}));
    assert_eq!(si["head"], "cm_0002", "默认 store 独立推进");

    // undo_last + redo
    let (v, err) = call(
        &mut child,
        &mut reader,
        10,
        "branch_op",
        json!({"branch_op": "undo_last"}),
    );
    assert!(!err, "{v}");
    assert_eq!(v["head"], "cm_0001");
    let (v, err) = call(
        &mut child,
        &mut reader,
        11,
        "branch_op",
        json!({"branch_op": "redo"}),
    );
    assert!(!err, "{v}");
    assert_eq!(v["head"], "cm_0002");

    child.kill().ok();
    child.wait().ok();
    std::fs::remove_dir_all(&store).ok();
}
