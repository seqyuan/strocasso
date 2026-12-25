#!/usr/bin/env python3
"""Strocasso B0 Critic sidecar（ADR-0001/0006）。

协议：stdin 一个 CriticRequest JSON → stdout 一个 JSON（Recognition / Judgement / version）。
子命令：recognize（内环 CLIP 零样本，measured）| judge（外环 VLM 问卷，judged）| version。

仪器：
- 内环 openai/clip-vit-base-patch32，提示模板 "a line drawing of a {role}"，
  softmax(image·text logits) → p(role)。CPU float32，model.eval() + no_grad。
- 外环 alibailian qwen4-max 视觉（pi models.json 运行时读取，enable_thinking:false）。

环境（home 零写入）：
- HF_HOME 必须由调用方设置（Rust 适配器默认 <store>/cache/hf）；未设时回退脚本旁 .hf_cache。
- HF_ENDPOINT 缺省 https://hf-mirror.com（huggingface.co 直连本机不可达）。
- 凭据：STROCASSO_LLM_BASE_URL/KEY 或 ~/.pi/agent/models.json（只读）。

确定性：固定权重 + 固定预处理 + CPU float32；instrument 串含模型 revision。
跨平台位级一致不承诺——measured 重放策略 = 重算或按内容哈希取回（C-10）。
"""
import base64
import io
import json
import os
import sys
import urllib.request

MODEL_ID = "openai/clip-vit-base-patch32"
PROMPT_TEMPLATE = "a line drawing of a {role}"
RECOGNIZER_VERSION = "clip_vit_b32_zeroshot_v1"
JUDGE_VERSION = "vlm_questionnaire_v1"

os.environ.setdefault("HF_ENDPOINT", "https://hf-mirror.com")
if not os.environ.get("HF_HOME"):
    os.environ["HF_HOME"] = os.path.join(os.path.dirname(os.path.abspath(__file__)), ".hf_cache")


def fail(msg):
    print(json.dumps({"error": str(msg)}))
    sys.exit(1)


def read_request():
    try:
        return json.load(sys.stdin)
    except Exception as e:
        fail(f"bad request JSON: {e}")


def model_revision():
    """从本地 HF 快照路径取 revision（离线、确定性）；transformers 5.x 无 _commit_hash。"""
    try:
        from huggingface_hub import snapshot_download

        p = snapshot_download(MODEL_ID, allow_patterns=["config.json"], local_files_only=True)
        return os.path.basename(p)
    except Exception:
        return "local"


def load_clip():
    import torch
    from transformers import CLIPModel, CLIPProcessor

    torch.set_grad_enabled(False)
    model = CLIPModel.from_pretrained(MODEL_ID)
    model.eval()
    proc = CLIPProcessor.from_pretrained(MODEL_ID)
    return model, proc, model_revision()


def recognize_one(model, proc, revision, req):
    import torch

    roles = req.get("roles") or []
    if not roles:
        return {"error": "empty role vocabulary"}
    try:
        png = base64.b64decode(req["png_base64"])
        from PIL import Image

        image = Image.open(io.BytesIO(png)).convert("RGB")
    except Exception as e:
        return {"error": f"bad png_base64: {e}"}
    texts = [PROMPT_TEMPLATE.format(role=r) for r in roles]
    inputs = proc(text=texts, images=image, return_tensors="pt", padding=True)
    out = model(**inputs)
    # logits_per_image: [1, n_roles]；softmax → 归一化 role 分布。
    probs = out.logits_per_image[0].softmax(dim=0).tolist()
    role_probs = {r: float(p) for r, p in zip(roles, probs)}
    instrument = f"{RECOGNIZER_VERSION}@{MODEL_ID}@{revision}"
    return {
        "role_probs": role_probs,
        "instrument": instrument,
        "caveats": [
            "zero-shot CLIP on line art: domain gap vs photo/text training distribution; "
            "calibrated against QuickDraw subset — see eval/results/b0_report.md",
            "CPU float32 inference; cross-platform bitwise identity not guaranteed "
            "(measured replay: recompute or fetch by content key)",
            "role vocabulary supplied by caller; probabilities are relative to that vocabulary only",
        ],
        "raw": {"prompt_template": PROMPT_TEMPLATE, "logits": out.logits_per_image[0].tolist()},
    }


def recognize(req):
    model, proc, revision = load_clip()
    resp = recognize_one(model, proc, revision, req)
    print(json.dumps(resp))
    if "error" in resp:
        sys.exit(1)


def recognize_batch():
    """校准吞吐模式：stdin JSONL（每行一个 CriticRequest）→ stdout JSONL。模型加载一次。
    与单条 recognize 同仪器同确定性；仅减少进程/加载开销。"""
    model, proc, revision = load_clip()
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
            resp = recognize_one(model, proc, revision, req)
        except Exception as e:
            resp = {"error": str(e)}
        print(json.dumps(resp), flush=True)


def _provider():
    if os.environ.get("STROCASSO_LLM_BASE_URL") and os.environ.get("STROCASSO_LLM_KEY"):
        return os.environ["STROCASSO_LLM_BASE_URL"], os.environ["STROCASSO_LLM_KEY"]
    provider = os.environ.get("STROCASSO_LLM_PROVIDER", "alibailian")
    p = os.path.expanduser("~/.pi/agent/models.json")
    d = json.load(open(p))["providers"][provider]
    return d["baseUrl"], d["apiKey"]


def judge(req):
    questions = req.get("questions") or []
    if not questions:
        fail("judge requires questions")
    model = os.environ.get("STROCASSO_LLM_MODEL", "qwen4-max")
    base, key = _provider()
    system = (
        "你是构图评审员（Critic 外环）。对给定线条画回答结构化问卷。"
        "仅输出纯 JSON 对象：{\"answers\": [{\"q\": <原问题>, \"answer\": <bool 或短字符串>, "
        "\"rationale\": <一句话>}], \"confidence\": <0..1>, \"notes\": <可选>}。"
        "答案顺序与问题一致。不要解释、不要代码块。"
    )
    user_text = (
        f"目标：{req.get('target', '?')}\n问卷：\n"
        + "\n".join(f"{i + 1}. {q}" for i, q in enumerate(questions))
    )
    content = [{"type": "text", "text": user_text}]
    if req.get("png_base64"):
        content.append({
            "type": "image_url",
            "image_url": {"url": f"data:image/png;base64,{req['png_base64']}"},
        })
    body = json.dumps({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": content},
        ],
        "temperature": 0.0,
        "max_tokens": 1500,
        "enable_thinking": False,
    }).encode()
    r = urllib.request.Request(
        base.rstrip("/") + "/chat/completions",
        data=body,
        headers={"Content-Type": "application/json", "Authorization": f"Bearer {key}"},
    )
    last_err = None
    for _ in range(3):
        try:
            with urllib.request.urlopen(r, timeout=180) as resp:
                d = json.loads(resp.read())
            text = d["choices"][0]["message"]["content"]
            i, j = text.find("{"), text.rfind("}")
            parsed = json.loads(text[i:j + 1])
            answers = parsed.get("answers", [])
            print(json.dumps({
                "answers": answers,
                "instrument": f"{JUDGE_VERSION}@{model}",
                "confidence": parsed.get("confidence"),
                "caveats": [
                    "VLM judgement is evidence, not truth; high-stakes freeze requires human gate",
                    "single model, no cross-review yet (B3); questionnaire wording affects answers",
                ],
            }))
            return
        except Exception as e:
            last_err = e
    fail(f"VLM call failed after 3 attempts: {last_err}")


def main():
    if len(sys.argv) < 2:
        fail("usage: critic.py <recognize|judge|version>")
    cmd = sys.argv[1]
    if cmd == "version":
        print(json.dumps({"recognizer": RECOGNIZER_VERSION, "judge": JUDGE_VERSION,
                          "model": MODEL_ID, "revision": model_revision()}))
        return
    if cmd == "recognize-batch":
        recognize_batch()
        return
    req = read_request()
    if cmd == "recognize":
        recognize(req)
    elif cmd == "judge":
        judge(req)
    else:
        fail(f"unknown subcommand: {cmd}")


if __name__ == "__main__":
    main()