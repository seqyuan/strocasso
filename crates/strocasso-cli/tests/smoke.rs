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
