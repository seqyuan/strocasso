//! B0 Python sidecar 适配器（ADR-0001/0006）：CLI/JSONL 边界，仅 std::process。
//! CriticBackend trait 在 types；本 crate 实装适配器，组合根（cli/mcp）装配。
//! 协议：stdin 一个 CriticRequest JSON → stdout 一个 Recognition/Judgement JSON。
//! 超时杀进程；错误结构化返回（C-14 精神：失败可诊断）。

use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use strocasso_types::{CriticBackend, CriticRequest, Judgement, Recognition};
use strocasso_types::{DiffusionArtifact, DiffusionProgress, DiffusionRequest, DiffusionWorker};

pub struct SidecarCritic {
    pub python: PathBuf,
    pub script: PathBuf,
    pub timeout: Duration,
    /// 附加 env（HF_HOME/HF_ENDPOINT 等）；进程既有 env 默认继承。
    pub env: BTreeMap<String, String>,
}

impl SidecarCritic {
    pub fn new(python: impl Into<PathBuf>, script: impl Into<PathBuf>) -> Self {
        Self {
            python: python.into(),
            script: script.into(),
            timeout: Duration::from_secs(180),
            env: BTreeMap::new(),
        }
    }

    pub fn with_timeout(mut self, t: Duration) -> Self {
        self.timeout = t;
        self
    }

    pub fn with_env(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.env.insert(k.into(), v.into());
        self
    }

    /// 请求/响应均小 JSON（PNG 走 base64 入 stdin）；子进程先读尽 stdin 再写 stdout，
    /// 响应 < 管道缓冲，无死锁。stderr 大输出（异常 traceback）亦远小于缓冲。
    fn call(&self, subcmd: &str, req: &CriticRequest) -> Result<Value, String> {
        let mut child = Command::new(&self.python)
            .arg(&self.script)
            .arg(subcmd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .envs(&self.env)
            .spawn()
            .map_err(|e| format!("sidecar spawn failed ({}): {e}", self.python.display()))?;
        {
            let mut stdin = child.stdin.take().ok_or("sidecar stdin unavailable")?;
            let body = serde_json::to_vec(req).map_err(|e| e.to_string())?;
            stdin
                .write_all(&body)
                .map_err(|e| format!("sidecar stdin write: {e}"))?;
        } // drop stdin → EOF
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {
                    if start.elapsed() > self.timeout {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(format!(
                            "sidecar timeout after {}s ({subcmd})",
                            self.timeout.as_secs()
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => return Err(format!("sidecar wait: {e}")),
            }
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(format!(
                "sidecar {subcmd} failed ({}): {}",
                out.status,
                stderr.trim()
            ));
        }
        serde_json::from_slice(&out.stdout).map_err(|e| format!("sidecar {subcmd} bad JSON: {e}"))
    }
}

impl CriticBackend for SidecarCritic {
    fn recognize(&self, req: &CriticRequest) -> Result<Recognition, String> {
        let v = self.call("recognize", req)?;
        if let Some(e) = v.get("error") {
            return Err(format!("sidecar recognize: {e}"));
        }
        let rec: Recognition =
            serde_json::from_value(v).map_err(|e| format!("recognition schema: {e}"))?;
        // 契约校验：分布归一 + 覆盖全词表（仪器不可静默缺项）。
        let sum: f64 = rec.role_probs.values().sum();
        if (sum - 1.0).abs() > 1e-6 {
            return Err(format!("role_probs not normalized: sum={sum}"));
        }
        for r in &req.roles {
            if !rec.role_probs.contains_key(r) {
                return Err(format!("role missing in distribution: {r}"));
            }
        }
        Ok(rec)
    }

    fn judge(&self, req: &CriticRequest) -> Result<Judgement, String> {
        let v = self.call("judge", req)?;
        if let Some(e) = v.get("error") {
            return Err(format!("sidecar judge: {e}"));
        }
        serde_json::from_value(v).map_err(|e| format!("judgement schema: {e}"))
    }

    fn version(&self) -> &str {
        "sidecar_v1"
    }
}

/// 审稿 P9：流式 diffusion Python sidecar 适配器（Track B）。
/// 协议：stdin 一个 DiffusionRequest JSON → stdout JSONL：
///   {"type":"progress","step":k,"total":n,"png_base64":...} … {"type":"artifact",...}。
/// 逐行读取即时回调进度（流式，非等终态）。真实 GPU 后端 env gated（STROCASSO_DIFFUSION=real）。
pub struct SidecarDiffusion {
    pub python: PathBuf,
    pub script: PathBuf,
    pub timeout: Duration,
    pub env: BTreeMap<String, String>,
}

impl SidecarDiffusion {
    pub fn new(python: impl Into<PathBuf>, script: impl Into<PathBuf>) -> Self {
        Self {
            python: python.into(),
            script: script.into(),
            timeout: Duration::from_secs(300),
            env: BTreeMap::new(),
        }
    }
    pub fn with_timeout(mut self, t: Duration) -> Self {
        self.timeout = t;
        self
    }
    pub fn with_env(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.env.insert(k.into(), v.into());
        self
    }
}

impl DiffusionWorker for SidecarDiffusion {
    fn inpaint(&self, req: DiffusionRequest) -> Result<DiffusionArtifact, String> {
        self.inpaint_stream(req, &mut |_| {})
    }

    fn inpaint_stream(
        &self,
        req: DiffusionRequest,
        on_progress: &mut dyn FnMut(DiffusionProgress),
    ) -> Result<DiffusionArtifact, String> {
        use std::io::{BufRead, BufReader};
        let mut child = Command::new(&self.python)
            .arg(&self.script)
            .arg("diffuse")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .envs(&self.env)
            .spawn()
            .map_err(|e| {
                format!(
                    "diffusion sidecar spawn failed ({}): {e}",
                    self.python.display()
                )
            })?;
        {
            let mut stdin = child
                .stdin
                .take()
                .ok_or("diffusion sidecar stdin unavailable")?;
            let body = serde_json::to_vec(&req).map_err(|e| e.to_string())?;
            stdin
                .write_all(&body)
                .map_err(|e| format!("diffusion sidecar stdin write: {e}"))?;
        } // drop stdin → EOF
        let stdout = child
            .stdout
            .take()
            .ok_or("diffusion sidecar stdout unavailable")?;
        let reader = BufReader::new(stdout);
        let mut artifact: Option<DiffusionArtifact> = None;
        for line in reader.lines() {
            let line = line.map_err(|e| format!("diffusion sidecar read: {e}"))?;
            if line.trim().is_empty() {
                continue;
            }
            let v: Value = serde_json::from_str(&line)
                .map_err(|e| format!("diffusion sidecar bad JSON: {e}"))?;
            match v.get("type").and_then(Value::as_str) {
                Some("progress") => {
                    let p: DiffusionProgress =
                        serde_json::from_value(v).map_err(|e| format!("progress schema: {e}"))?;
                    on_progress(p);
                }
                Some("artifact") => {
                    artifact = Some(
                        serde_json::from_value(v).map_err(|e| format!("artifact schema: {e}"))?,
                    );
                }
                Some("error") => {
                    return Err(format!(
                        "diffusion sidecar: {}",
                        v.get("error").cloned().unwrap_or(Value::Null)
                    ));
                }
                _ => {}
            }
        }
        let status = child
            .wait()
            .map_err(|e| format!("diffusion sidecar wait: {e}"))?;
        if !status.success() {
            return Err(format!("diffusion sidecar exited {status}"));
        }
        artifact.ok_or_else(|| "diffusion sidecar: no artifact emitted".to_string())
    }

    fn version(&self) -> &str {
        "sidecar_diffusion_v1"
    }
}
