//! B0 sidecar 适配器冒烟：假 python 脚本（stdlib），验证 JSONL 协议/契约校验/超时/错误路径。
//! 真实仪器（CLIP/VLM）在 sidecar/critic.py；此处只测边界，不依赖 ML 栈。

use std::time::Duration;
use strocasso_jobs::sidecar::SidecarCritic;
use strocasso_types::{CriticBackend, CriticRequest};

fn req() -> CriticRequest {
    CriticRequest {
        target: "st_012".into(),
        png_base64: "aGVsbG8=".into(),
        render_context: serde_json::json!({"mode": "line_only"}),
        roles: vec!["back_contour".into(), "arm_contour".into()],
        seed: Some(7),
        questions: vec!["闭合完整?".into()],
    }
}

fn script(body: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("strocasso_sc_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(format!("fake_{}.py", body.len()));
    std::fs::write(&p, body).unwrap();
    p
}

const FAKE_OK: &str = r#"
import json, sys
r = json.load(sys.stdin)
if sys.argv[1] == "recognize":
    n = len(r["roles"])
    print(json.dumps({"role_probs": {x: 1.0 / n for x in r["roles"]},
                      "instrument": "fake_v1", "caveats": ["fake instrument"], "raw": {}}))
else:
    print(json.dumps({"answers": [{"q": q, "answer": True} for q in r["questions"]],
                      "instrument": "fake_judge_v1", "confidence": 0.9,
                      "caveats": ["fake judgement"]}))
"#;

#[test]
fn sidecar_jsonl_roundtrip_and_contract_checks() {
    let sc = SidecarCritic::new("python3", script(FAKE_OK));
    let rec = sc.recognize(&req()).unwrap();
    assert_eq!(rec.role_probs.len(), 2);
    assert_eq!(rec.instrument, "fake_v1");
    let j = sc.judge(&req()).unwrap();
    assert_eq!(j.answers.as_array().unwrap().len(), 1);
    assert_eq!(j.confidence, Some(0.9));
}

#[test]
fn sidecar_rejects_unnormalized_or_incomplete_distribution() {
    // Σp ≠ 1 → 拒绝。
    let bad_sum = r#"
import json, sys
json.load(sys.stdin)
print(json.dumps({"role_probs": {"back_contour": 0.5, "arm_contour": 0.2},
                  "instrument": "bad_v1", "caveats": ["x"]}))
"#;
    let sc = SidecarCritic::new("python3", script(bad_sum));
    assert!(sc.recognize(&req()).unwrap_err().contains("not normalized"));
    // 缺角色 → 拒绝。
    let missing = r#"
import json, sys
json.load(sys.stdin)
print(json.dumps({"role_probs": {"back_contour": 1.0},
                  "instrument": "bad_v1", "caveats": ["x"]}))
"#;
    let sc2 = SidecarCritic::new("python3", script(missing));
    assert!(sc2.recognize(&req()).unwrap_err().contains("role missing"));
}

#[test]
fn sidecar_error_and_timeout_paths() {
    // 非零退出 + stderr → 结构化错误。
    let fail = "import sys; sys.stdin.read(); sys.stderr.write('boom\\n'); sys.exit(3)\n";
    let sc = SidecarCritic::new("python3", script(fail));
    let e = sc.recognize(&req()).unwrap_err();
    assert!(e.contains("failed") && e.contains("boom"), "got: {e}");
    // 超时 → 杀进程 + 超时错误。
    let slow = "import sys, time; sys.stdin.read(); time.sleep(30)\n";
    let sc2 = SidecarCritic::new("python3", script(slow)).with_timeout(Duration::from_millis(300));
    let e2 = sc2.recognize(&req()).unwrap_err();
    assert!(e2.contains("timeout"), "got: {e2}");
    // env 传递。
    let env_echo = r#"
import json, os, sys
json.load(sys.stdin)
print(json.dumps({"role_probs": {"back_contour": 0.5, "arm_contour": 0.5},
                  "instrument": os.environ.get("FAKE_ENV", "unset"), "caveats": ["x"]}))
"#;
    let sc3 = SidecarCritic::new("python3", script(env_echo)).with_env("FAKE_ENV", "passed_v1");
    assert_eq!(sc3.recognize(&req()).unwrap().instrument, "passed_v1");
}

/// 审稿 P9：流式 diffusion sidecar（真实 diffusion.py stub，纯 stdlib）——逐帧进度 + artifact。
#[test]
fn p9_sidecar_diffusion_streams_progress_and_artifact() {
    use strocasso_jobs::sidecar::SidecarDiffusion;
    use strocasso_types::{DiffusionRequest, DiffusionWorker, Rect};
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../sidecar/diffusion.py");
    let sc = SidecarDiffusion::new("python3", script);
    let mut frames = Vec::new();
    let art = sc
        .inpaint_stream(
            DiffusionRequest {
                region: Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 64.0,
                    h: 64.0,
                },
                prompt: "test".into(),
                base_image_ref: None,
                seed: 7,
                structure_hint: None,
            },
            &mut |p| frames.push(p),
        )
        .unwrap();
    assert_eq!(frames.len(), 4, "4 进度帧");
    assert!(
        frames.iter().all(|p| p.png_base64.is_some()),
        "stub 帧携带 png"
    );
    assert_eq!(frames.last().unwrap().step, 4);
    assert!(art.png_base64.is_some());
    assert_eq!(art.metadata["worker"], "stub_stream_v1");
}
