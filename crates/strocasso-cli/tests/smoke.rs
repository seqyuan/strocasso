//! A0 冒烟（端到端驱动二进制）：普通布局可完成；编辑不重排；重试安全；渲染可产出。

use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_strocasso"))
}

fn tmp_store(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("strocasso_smoke_{tag}_{}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn run(store: &PathBuf, args: &[&str]) -> Value {
    let out = bin()
        .arg("--store")
        .arg(store)
        .args(args)
        .output()
        .expect("spawn strocasso");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    serde_json::from_str(&stdout)
        .unwrap_or_else(|_| panic!("non-JSON output (status {}): {stdout}", out.status))
}

#[test]
fn a0_smoke_layout_stability_retry_render() {
    let store = tmp_store("a0");
    let ops_main = store.join("ops_main.json");
    let ops_legend = store.join("ops_legend.json");
    std::fs::write(
        &ops_main,
        serde_json::to_vec(&json!([
            {"op": "add_element", "id": "el_main", "role": "main_plot", "type": "shape",
             "size": {"w": "70%canvas.w", "h": "70%canvas.h"}, "at": {"x": 180, "y": 120}},
            {"op": "anchor", "id": "el_main"}
        ]))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        &ops_legend,
        serde_json::to_vec(&json!([
            {"op": "add_element", "id": "el_legend", "role": "legend", "size": {"w": 180, "h": 220}},
            {"op": "set_constraint", "subject": "el_legend", "type": "left_of", "object": "el_main",
             "params": {"gap": 12, "align": "top"}, "priority": "required"}
        ]))
        .unwrap(),
    )
    .unwrap();

    // init + 主图。
    let init = run(&store, &["init"]);
    assert!(init["initialized"].as_str().is_some());
    let r1 = run(
        &store,
        &[
            "apply",
            "--ops",
            ops_main.to_str().unwrap(),
            "--actor",
            "llm_actor",
        ],
    );
    assert_eq!(r1["status"], "committed");

    // 图例（幂等）。
    let r2 = run(
        &store,
        &[
            "apply",
            "--ops",
            ops_legend.to_str().unwrap(),
            "--actor",
            "llm_actor",
            "--idempotent",
        ],
    );
    assert_eq!(r2["status"], "committed");
    let moved = r2["solver_facts"]["moved_by_solver"].as_array().unwrap();
    assert!(
        !moved
            .iter()
            .any(|m| m.as_str().unwrap().starts_with("el_main")),
        "C-13：主图不得被动移动"
    );

    // 重试安全：同 ops 同 actor 幂等重试 → 原结果 + current_head。
    let r3 = run(
        &store,
        &[
            "apply",
            "--ops",
            ops_legend.to_str().unwrap(),
            "--actor",
            "llm_actor",
            "--idempotent",
        ],
    );
    assert_eq!(r3["result_commit"], r2["result_commit"]);
    assert!(r3["current_head"].as_str().is_some());

    // 描述：主图位置不变，图例在其左。
    let d = run(&store, &["describe", "--lod", "full"]);
    let els = d["elements"].as_array().unwrap();
    let main = els.iter().find(|e| e["id"] == "el_main").unwrap();
    assert_eq!(main["bbox_px"], json!([180.0, 120.0, 840.0, 560.0]));
    let legend = els.iter().find(|e| e["id"] == "el_legend").unwrap();
    let lx = legend["bbox_px"][0].as_f64().unwrap();
    assert!((lx + 180.0 + 12.0 - 180.0).abs() < 1e-6, "left_of gap=12");
    assert!(d["layout_summary"].as_str().unwrap().contains("左侧"));

    // 渲染。
    let png = store.join("out.png");
    let rr = run(
        &store,
        &["render", "--mode", "formal", "--out", png.to_str().unwrap()],
    );
    assert!(rr["rendered"].as_str().is_some());
    assert!(std::fs::metadata(&png).unwrap().len() > 100);

    std::fs::remove_dir_all(&store).ok();
}

/// B0 端到端：critique 测量不移动 head、内容态不变、证据落盘可跨进程 join。
#[test]
fn b0_critique_cli_does_not_move_head_and_persists_evidence() {
    let store = tmp_store("b0cli");
    run(&store, &["init"]);
    let ops = store.join("ops_stroke.json");
    std::fs::write(
        &ops,
        serde_json::to_vec(&json!([
            {"op": "add_stroke", "stroke": {
                "id": "st_012",
                "geometry": {"type": "bezier", "control_points": [[0.31, 0.22], [0.4, 0.5], [0.6, 0.7]], "closure": "open"},
                "dynamics": {"speed_profile": "fast_start_slow_end", "pressure_profile": "taper",
                              "jitter": 0.3, "breaks": [], "retrace": false, "overshoot": 0.1},
                "brush": {"prior": "hand_v3.1", "seed": 1234},
                "semantic_candidates": [{"role": "back_contour", "plausibility": 0.62},
                                         {"role": "arm_contour", "plausibility": 0.38}],
                "intent": {"tension": "taut", "economy": "high", "ambiguity": "high"},
                "economy_cost": {"total": 1.8, "n_ctrl": 6, "arc_norm": 0.31, "curv_energy": 0.44},
                "state": "hypothesis", "layer": "content", "z": 2, "parent": null, "provenance": {}
            }}
        ]))
        .unwrap(),
    )
    .unwrap();
    let r = run(
        &store,
        &[
            "apply",
            "--ops",
            ops.to_str().unwrap(),
            "--actor",
            "llm_actor",
        ],
    );
    assert_eq!(r["status"], "committed");
    let head = r["result_commit"].as_str().unwrap().to_owned();
    // 审稿 P10：rusqlite 持久化——内容态（scene+head）快照，排除证据 join。
    let content_snapshot = |store: &std::path::Path| {
        let l = strocasso_kernel::store_db::load(store).unwrap();
        (
            serde_json::to_value(&l.work.scene).unwrap(),
            l.store.head("main"),
        )
    };
    let state_before = content_snapshot(&store);

    // critique（stub 仪器，确定性）。
    let rep = run(&store, &["critique", "st_012", "--seed", "7"]);
    assert!(rep["report_id"].as_str().unwrap().starts_with("cr_"));
    assert!(rep["derived"]["ambiguity_entropy"].as_f64().is_some());
    assert!(rep["derived"]["recognizability"].as_f64().is_some());
    assert!(
        !rep["caveats"].as_array().unwrap().is_empty(),
        "B0：caveats"
    );
    assert_eq!(rep["commit"].as_str().unwrap(), head);

    // C-07：内容态不变；head 不动（证据外置，不入内容）。
    assert_eq!(
        content_snapshot(&store),
        state_before,
        "测量不得重写内容状态"
    );
    let info = run(&store, &["info"]);
    assert_eq!(info["head"].as_str().unwrap(), head);

    // 证据落盘 + 跨进程 describe join（新进程 load）。
    assert!(std::fs::read_dir(store.join("evidence")).unwrap().count() > 0);
    let d = run(&store, &["describe", "--lod", "full"]);
    let sv = d["strokes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "st_012")
        .unwrap();
    assert!(sv["measured_ambiguity"].as_f64().is_some());
    assert!(sv["measured_recognizability"].as_f64().is_some());
    assert_eq!(sv["evidence_status"], "measured");

    // 确定性重放：同内容同 seed → 同 report_id。
    let rep2 = run(&store, &["critique", "st_012", "--seed", "7"]);
    assert_eq!(rep2["report_id"], rep["report_id"]);

    // freeze 用 measured 证据（C-12 联测）。
    let ops_freeze = store.join("ops_freeze.json");
    std::fs::write(
        &ops_freeze,
        serde_json::to_vec(&json!([
            {"op": "freeze", "targets": ["st_012"], "reason": "测量达标",
             "evidence": rep["report_id"]}
        ]))
        .unwrap(),
    )
    .unwrap();
    let rf = run(
        &store,
        &[
            "apply",
            "--ops",
            ops_freeze.to_str().unwrap(),
            "--actor",
            "llm_actor",
        ],
    );
    assert_eq!(rf["status"], "committed", "measured 证据支撑 freeze: {rf}");

    std::fs::remove_dir_all(&store).ok();
}

/// C-15 端到端：export 闸门（无 token 拒绝 → 人工签发 → env 传递）+ SVG 消毒。
#[test]
fn c15_export_svg_gate_and_sanitize() {
    let store = tmp_store("c15");
    run(&store, &["init"]);
    let ops = store.join("ops_evil.json");
    std::fs::write(
        &ops,
        serde_json::to_vec(&json!([
            {"op": "add_element", "id": "el_evil", "role": "note", "type": "text",
             "text": "<script>alert(1)</script>"}
        ]))
        .unwrap(),
    )
    .unwrap();
    let r = run(
        &store,
        &[
            "apply",
            "--ops",
            ops.to_str().unwrap(),
            "--actor",
            "llm_actor",
        ],
    );
    assert_eq!(r["status"], "committed");

    // 无 token → gate_required（exit 1）。
    let svg_path = store.join("out.svg");
    let out = bin()
        .arg("--store")
        .arg(&store)
        .args([
            "export",
            "--format",
            "svg",
            "--actor",
            "llm_actor",
            "--out",
            svg_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["error"], "gate_required", "got: {v}");
    let rid = v["request_id"].as_str().unwrap().to_owned();

    // 人工签发 → token 走 env（C-08：不落 argv）。
    let ap = run(&store, &["gate", "approve", "--request", &rid]);
    let token = ap["token"].as_str().unwrap().to_owned();
    let out2 = bin()
        .arg("--store")
        .arg(&store)
        .args([
            "export",
            "--format",
            "svg",
            "--actor",
            "llm_actor",
            "--out",
            svg_path.to_str().unwrap(),
        ])
        .env("GATE_TOKEN", &token)
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "export failed: {}",
        String::from_utf8_lossy(&out2.stdout)
    );
    let svg = std::fs::read_to_string(&svg_path).unwrap();
    assert!(svg.starts_with("<svg"));
    assert!(!svg.contains("<script"), "C-15: script 必须被 escape");
    assert!(svg.contains("&lt;script&gt;"));
    assert!(!svg.contains("javascript:"));

    std::fs::remove_dir_all(&store).ok();
}

#[test]
fn init_canvas_flag_and_set_canvas_op() {
    let store = tmp_store("canvas");
    run(&store, &["init", "--canvas", "1600x900"]);
    let info = run(&store, &["info"]);
    assert_eq!(info["canvas"]["w"], 1600.0);
    assert_eq!(info["canvas"]["h"], 900.0);

    let ops = store.join("ops_canvas.json");
    std::fs::write(
        &ops,
        serde_json::to_vec(&json!([{"op": "set_canvas", "w": 800, "h": 600}])).unwrap(),
    )
    .unwrap();
    let r = run(
        &store,
        &["apply", "--ops", ops.to_str().unwrap(), "--actor", "a"],
    );
    assert_eq!(r["status"], "committed");
    let d = run(&store, &["describe"]);
    assert_eq!(d["canvas"]["w"], 800.0);
    assert_eq!(d["canvas"]["h"], 600.0);

    let bad = tmp_store("canvas_bad");
    let e = run(&bad, &["init", "--canvas", "0x900"]);
    assert!(e["error"].as_str().unwrap().contains("positive"));
}

#[test]
fn serve_http_holds_store_lock_against_cli() {
    use std::net::TcpStream;
    use std::process::Child;
    struct KillOnDrop(Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            self.0.kill().ok();
            self.0.wait().ok();
        }
    }
    let store = tmp_store("lock");
    run(&store, &["init"]);
    let port = 10000u16 + (std::process::id() % 20000) as u16;
    let _child = KillOnDrop(
        bin()
            .arg("--store")
            .arg(&store)
            .args(["serve-http", "--port", &port.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn serve-http"),
    );
    // 等服务就绪
    let mut up = false;
    for _ in 0..50 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            up = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(up, "serve-http 就绪");
    // 审稿 P5.5：服务持锁期间 CLI 遇锁自动转发（单写者不变量保留，CLI 退化为客户端）。
    assert!(
        store.join("endpoint.json").exists(),
        "serve-http 广播 endpoint"
    );
    let ops = store.join("ops_lock.json");
    std::fs::write(
        &ops,
        serde_json::to_vec(&json!([{"op": "add_element", "id": "x", "role": "box",
                                   "type": "shape", "size": {"w": 50, "h": 50}, "at": {"x": 10, "y": 10}}]))
            .unwrap(),
    )
    .unwrap();
    let r = run(
        &store,
        &["apply", "--ops", ops.to_str().unwrap(), "--actor", "a"],
    );
    assert_eq!(r["status"], "committed", "CLI 遇锁转发提交: {r}");
    let info = run(&store, &["info"]);
    assert!(info["head"].as_str().is_some(), "info 转发: {info}");
    // render 转发：经 REST job 轮询落盘 PNG。
    let out = store.join("fwd.png");
    let rr = run(
        &store,
        &["render", "--mode", "formal", "--out", out.to_str().unwrap()],
    );
    assert_eq!(rr["via"], "forward", "render forward: {rr}");
    assert!(std::fs::metadata(&out)
        .map(|m| m.len() > 0)
        .unwrap_or(false));
    // 无 endpoint（服务不可达）→ 落回 store_locked 结构化错误。
    std::fs::remove_file(store.join("endpoint.json")).unwrap();
    let ops_y = store.join("ops_y.json");
    std::fs::write(
        &ops_y,
        serde_json::to_vec(&json!([{"op": "add_element", "id": "y", "role": "box",
                                   "type": "shape", "size": {"w": 20, "h": 20}}]))
        .unwrap(),
    )
    .unwrap();
    let locked = run(
        &store,
        &["apply", "--ops", ops_y.to_str().unwrap(), "--actor", "a"],
    );
    assert_eq!(locked["error"], "store_locked");
    drop(_child);
    // 等端口释放（锁随进程释放）后 CLI 恢复
    let mut freed = false;
    for _ in 0..50 {
        if TcpStream::connect(("127.0.0.1", port)).is_err() {
            freed = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(freed, "服务停止");
    let r2 = run(
        &store,
        &["apply", "--ops", ops_y.to_str().unwrap(), "--actor", "a"],
    );
    assert_eq!(r2["status"], "committed");
}
