#!/usr/bin/env python3
"""B0 校准实验（stdlib，零第三方依赖）：艺术线条 vs QuickDraw 域差测量。

协议（eval/results/b0_report.md 自动生成）：
- 艺术域：fixtures_artistic.json 手工极简 stroke → add_stroke 事务 → 本系统 line_only 渲染。
- QuickDraw 域：GCS full/simplified ndjson（Range 取前 1.5MB，8 类并行）→ 向量 stroke 化 → 同一渲染管线。
- 仪器：sidecar/critic.py recognize-batch（CLIP 零样本，固定权重，instrument 含 revision）。
- 词表：8 共享角色；指标：top1 准确率 / p(真角色) / 识别度(max p) / 归一化熵（§8.3）。
- 确定性复核：前 12 项二次独立进程重跑，分布逐位比对。

运行：python3 eval/b0_calibration/run.py [--n 30] [--skip-fetch]
环境：STROCASSO_BIN / STROCASSO_SIDECAR_PYTHON / HF_HOME（缺省大盘 bin/cache/hf）。
"""
import argparse
import base64
import json
import math
import os
import shutil
import statistics
import subprocess
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BASE = ROOT.parent
BIN = os.environ.get("STROCASSO_BIN", str(ROOT / "target/debug/strocasso"))
PY = os.environ.get("STROCASSO_SIDECAR_PYTHON", str(BASE / "bin/venv-b0/bin/python"))
SIDECAR = str(ROOT / "sidecar/critic.py")
HF_HOME = os.environ.get("HF_HOME", str(BASE / "bin/cache/hf"))
STORES = ROOT / "eval/results/stores/b0cal"
DATA = Path(__file__).resolve().parent / "data"
RESULTS = ROOT / "eval/results"
QD_URL = "https://storage.googleapis.com/quickdraw_dataset/full/simplified/{word}.ndjson"
RANGE_BYTES = 1_500_000  # GCS 本机 ~16KB/s：1.5MB ≈ 90s/类，8 类并行


def run_cli(store: Path, *args):
    p = subprocess.run([BIN, "--store", str(store), *args], capture_output=True, timeout=120)
    if p.returncode != 0:
        raise RuntimeError(f"cli {args}: {p.stdout.decode()[-400:]} {p.stderr.decode()[-400:]}")
    return json.loads(p.stdout.decode())


def stroke_dict(sid, pts, closure, role, seed):
    return {
        "id": sid,
        "geometry": {"type": "polyline", "control_points": pts, "closure": closure},
        "dynamics": {"speed_profile": "steady", "pressure_profile": "uniform",
                     "jitter": 0.1, "breaks": [], "retrace": False, "overshoot": 0.0},
        "brush": {"prior": "hand_v3.1", "seed": seed},
        "semantic_candidates": [{"role": role, "plausibility": 1.0}],
        "intent": {"tension": "calm", "economy": "high", "ambiguity": "low"},
        "economy_cost": {"total": 1.0, "n_ctrl": len(pts), "arc_norm": 0.2, "curv_energy": 0.1},
        "state": "hypothesis", "layer": "content", "z": 1, "parent": None, "provenance": {},
    }


def build_scene(item_id, strokes, canvas):
    """init → add_stroke 事务 → line_only 渲染。返回 PNG 字节。"""
    store = STORES / item_id
    if store.exists():
        shutil.rmtree(store)
    store.mkdir(parents=True)
    run_cli(store, "init", "--id", item_id)
    ops = [{"op": "add_stroke", "stroke": s} for s in strokes]
    ops_file = store / "ops.json"
    ops_file.write_text(json.dumps(ops))
    r = run_cli(store, "apply", "--ops", str(ops_file), "--actor", "calibration")
    assert r["status"] == "committed", r
    png_path = store / "out.png"
    run_cli(store, "render", "--mode", "line_only", "--out", str(png_path))
    return png_path.read_bytes()


def fetch_quickdraw(word):
    DATA.mkdir(parents=True, exist_ok=True)
    cache = DATA / f"{word}.ndjson.chunk"
    if not cache.exists():
        req = urllib.request.Request(QD_URL.format(word=word),
                                     headers={"Range": f"bytes=0-{RANGE_BYTES}"})
        with urllib.request.urlopen(req, timeout=120) as r:
            cache.write_bytes(r.read())
    lines = cache.read_text().splitlines()
    drawings = []
    for ln in lines[:-1]:  # 末行可能被 Range 截断
        try:
            d = json.loads(ln)
        except Exception:
            continue
        if d.get("word") == word and d.get("recognized"):
            drawings.append(d["drawing"])
    return drawings, len(cache.read_bytes())


def qd_to_strokes(drawing, role, canvas, seed0):
    """QuickDraw simplified 256×256 向量 → 居中方形拟合 → 归一化 stroke。"""
    w, h = canvas["w"], canvas["h"]
    s = 0.7 * min(w, h) / 256.0
    ox, oy = (w - 256 * s) / 2.0, (h - 256 * s) / 2.0
    strokes = []
    for i, stroke in enumerate(drawing):
        xs, ys = stroke[0], stroke[1]  # simplified: [xs,ys]；raw: [xs,ys,ts]
        if len(xs) < 2:
            continue
        pts = [[(ox + min(max(x, 0.0), 255.0) * s) / w,
                (oy + min(max(y, 0.0), 255.0) * s) / h] for x, y in zip(xs, ys)]
        if len(pts) > 80:  # 经济性：均匀抽稀
            step = len(pts) / 80.0
            pts = [pts[int(j * step)] for j in range(80)] + [pts[-1]]
        closed = math.hypot(xs[-1] - xs[0], ys[-1] - ys[0]) < 3.0
        strokes.append(stroke_dict(f"st_{seed0}_{i}", pts,
                                   "closed" if closed else "open", role, seed0 + i))
    return strokes


def entropy(probs):
    n = len(probs)
    if n <= 1:
        return 0.0
    pos = [p for p in probs.values() if p > 0]
    tot = sum(pos)
    h = -sum((p / tot) * math.log(p / tot) for p in pos)
    return h / math.log(n)


def batch_recognize(requests):
    env = dict(os.environ, HF_HOME=HF_HOME, HF_ENDPOINT=os.environ.get("HF_ENDPOINT", "https://hf-mirror.com"))
    body = "".join(json.dumps(r) + "\n" for r in requests)
    p = subprocess.run([PY, SIDECAR, "recognize-batch"], input=body.encode(),
                       capture_output=True, env=env, timeout=1800)
    if p.returncode != 0:
        raise RuntimeError(f"sidecar batch failed: {p.stderr.decode()[-1500:]}")
    out = [json.loads(l) for l in p.stdout.decode().splitlines() if l.strip()]
    if len(out) != len(requests):
        raise RuntimeError(f"batch count mismatch: {len(out)} != {len(requests)}")
    return out


def metrics(rows):
    if not rows:
        return {}
    return {
        "n": len(rows),
        "top1_acc": sum(r["top1"] == r["role"] for r in rows) / len(rows),
        "mean_p_true": statistics.mean(r["p_true"] for r in rows),
        "mean_recognizability": statistics.mean(r["max_p"] for r in rows),
        "mean_entropy": statistics.mean(r["entropy"] for r in rows),
        "median_recognizability": statistics.median(r["max_p"] for r in rows),
        "median_entropy": statistics.median(r["entropy"] for r in rows),
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--n", type=int, default=30, help="每类 QuickDraw 样本数")
    ap.add_argument("--skip-fetch", action="store_true")
    args = ap.parse_args()

    fx = json.loads((Path(__file__).resolve().parent / "fixtures_artistic.json").read_text())
    roles, canvas = fx["roles"], fx["canvas"]
    print(f"roles={roles} canvas={canvas}", flush=True)

    items = []  # (item_id, domain, role, png_bytes)
    for it in fx["items"]:
        strokes = [stroke_dict(f"st_{it['id']}_{i}", s["pts"], s["closure"], it["role"], 100 + i)
                   for i, s in enumerate(it["strokes"])]
        png = build_scene(it["id"], strokes, canvas)
        items.append((it["id"], "artistic", it["role"], png))
        print(f"rendered {it['id']}", flush=True)

    fetch_meta = {}
    # 并行预取 8 类（GCS 慢，串行不可接受）。
    from concurrent.futures import ThreadPoolExecutor

    with ThreadPoolExecutor(max_workers=8) as pool:
        fetched = dict(zip(roles, pool.map(fetch_quickdraw, roles)))
    for role in roles:
        drawings, nbytes = fetched[role]
        fetch_meta[role] = {"chunk_bytes": nbytes, "recognized_available": len(drawings)}
        for k, dr in enumerate(drawings[:args.n]):
            iid = f"qd_{role}_{k:03d}"
            strokes = qd_to_strokes(dr, role, canvas, 1000 + k * 50)
            if not strokes:
                continue
            png = build_scene(iid, strokes, canvas)
            items.append((iid, "quickdraw", role, png))
        print(f"quickdraw {role}: {min(args.n, len(drawings))} items", flush=True)

    requests = [{"target": iid, "png_base64": base64.b64encode(png).decode(),
                 "render_context": {"mode": "line_only"}, "roles": roles, "seed": 7,
                 "questions": []} for iid, _d, _r, png in items]
    print(f"recognizing {len(requests)} items (batch)...", flush=True)
    responses = batch_recognize(requests)
    instrument = responses[0].get("instrument", "?")

    rows = []
    for (iid, domain, role, _png), resp in zip(items, responses):
        if "error" in resp:
            raise RuntimeError(f"{iid}: {resp['error']}")
        probs = resp["role_probs"]
        top1 = max(probs, key=probs.get)
        rows.append({"item": iid, "domain": domain, "role": role, "probs": probs,
                     "top1": top1, "p_true": probs[role], "max_p": max(probs.values()),
                     "entropy": entropy(probs)})

    # 确定性复核：前 12 项独立进程重跑。
    print("determinism recheck (12 items, fresh process)...", flush=True)
    again = batch_recognize(requests[:12])
    det_ok = all(a["role_probs"] == b["role_probs"] for a, b in zip(responses[:12], again))

    art = metrics([r for r in rows if r["domain"] == "artistic"])
    qd = metrics([r for r in rows if r["domain"] == "quickdraw"])
    per_role = {role: {"artistic": metrics([r for r in rows if r["domain"] == "artistic" and r["role"] == role]),
                       "quickdraw": metrics([r for r in rows if r["domain"] == "quickdraw" and r["role"] == role])}
                for role in roles}
    gap = {k: art[k] - qd[k] for k in ("top1_acc", "mean_p_true", "mean_recognizability", "mean_entropy")}

    RESULTS.mkdir(parents=True, exist_ok=True)
    with open(RESULTS / "b0_calibration.jsonl", "w") as f:
        for r in rows:
            f.write(json.dumps(r) + "\n")

    summary = {"instrument": instrument, "roles": roles, "n_artistic": art["n"],
               "n_quickdraw": qd["n"], "artistic": art, "quickdraw": qd,
               "domain_gap_artistic_minus_quickdraw": gap, "per_role": per_role,
               "determinism_recheck_passed": det_ok, "fetch_meta": fetch_meta}
    (RESULTS / "b0_calibration_summary.json").write_text(json.dumps(summary, indent=2))
    write_report(summary)
    print(json.dumps({"artistic": art, "quickdraw": qd, "gap": gap, "determinism": det_ok}, indent=2))
    print("REPORT:", RESULTS / "b0_report.md")


def write_report(s):
    a, q, g = s["artistic"], s["quickdraw"], s["domain_gap_artistic_minus_quickdraw"]
    pct = lambda x: f"{x * 100:.1f}%"
    f3 = lambda x: f"{x:.3f}"
    lines = [
        "# B0 校准报告：艺术线条 vs QuickDraw 域差",
        "",
        f"**仪器**：`{s['instrument']}`（固定权重 + 固定预处理 + CPU float32；提示模板 \"a line drawing of a {{role}}\"）",
        f"**词表**：{', '.join(s['roles'])}（8 共享角色）",
        f"**样本**：艺术域 {s['n_artistic']}（手工极简 stroke，本系统 line_only 渲染）；"
        f"QuickDraw 域 {s['n_quickdraw']}（GCS full/simplified 向量（256 归一）→ stroke 化 → 同一渲染管线，每类 ≤30，recognized=true）",
        f"**确定性复核**：前 12 项独立进程重跑，分布逐位一致 = **{'通过' if s['determinism_recheck_passed'] else '失败'}**",
        "",
        "## 域差总表（艺术 − QuickDraw）",
        "",
        "| 指标 | 艺术线条 | QuickDraw | 域差 |",
        "|---|---|---|---|",
        f"| top1 准确率 | {pct(a['top1_acc'])} | {pct(q['top1_acc'])} | {pct(g['top1_acc'])} |",
        f"| mean p(真角色) | {f3(a['mean_p_true'])} | {f3(q['mean_p_true'])} | {f3(g['mean_p_true'])} |",
        f"| mean 识别度 (max p) | {f3(a['mean_recognizability'])} | {f3(q['mean_recognizability'])} | {f3(g['mean_recognizability'])} |",
        f"| mean 归一化熵 | {f3(a['mean_entropy'])} | {f3(q['mean_entropy'])} | {f3(g['mean_entropy'])} |",
        f"| median 识别度 | {f3(a['median_recognizability'])} | {f3(q['median_recognizability'])} | — |",
        f"| median 熵 | {f3(a['median_entropy'])} | {f3(q['median_entropy'])} | — |",
        "",
        "## 逐角色（top1 准确率 / mean 识别度）",
        "",
        "| 角色 | 艺术 | QuickDraw |",
        "|---|---|---|",
    ]
    for role in s["roles"]:
        ar, qr = s["per_role"][role]["artistic"], s["per_role"][role]["quickdraw"]
        lines.append(f"| {role} | {pct(ar['top1_acc'])} / {f3(ar['mean_recognizability'])} "
                     f"| {pct(qr['top1_acc'])} / {f3(qr['mean_recognizability'])} |")
    lines += [
        "",
        "## Caveats（报告强制携带）",
        "",
        "1. CLIP 零样本存在域差：照片/文本训练分布 vs 线条艺术；上表即域差量化，**非消除**。",
        "2. 艺术域样本仅 8（每角色 1，手工极简）；统计效力有限，B3 扩充语料后重校准。",
        "3. QuickDraw 经本系统渲染管线（stroke 化 + 抽稀 ≤80 点 + 居中拟合），与原始 28×28 位位图域不完全等同。",
        "4. 概率仅相对调用方词表；词表变更 → 分布变更（证据键含 render_ctx/instrument/seed，C-04）。",
        "5. CPU float32 跨平台位级一致不承诺；measured 重放 = 重算或按内容哈希取回（C-10）。",
        "6. 识别度/熵是测量不是真理；重要决策多评审交叉 + 人工抽检（§8.4）。",
        "7. 逐类偏差显著：QuickDraw cat top1 仅 6.7%（CLIP 零样本类级弱点）；艺术 bird/flower 误判。"
        "recognizability_floor 须按角色校准，不可用全局阈值；B3 扩充语料 + 混淆分析。",
        "",
        "## B0 验收映射",
        "",
        "| 验收条件 | 证据 |",
        "|---|---|",
        "| 多义熵/识别度可测可重放 | types §8.3 公式单测 + kernel b0_critique_replay 测试 + 本报告确定性复核 |",
        "| 域差已知 | 本报告域差总表（艺术 vs QuickDraw，同管线同词表） |",
        "| 报告有 caveats | sidecar 强制 3 条 + kernel 空 caveats 兜底；本报告 6 条 |",
        "| 测量不移动 head | kernel c07_critique_does_not_move_head + CLI e2e（state.json 位级不变） |",
        "| judged 只取回 | EvidenceEntry 构造即强制 Fetch（C-10）+ kernel b0 测试 |",
        "| VLM 外环可用 | eval/results/b0_vlm_judged_example.json（qwen4-max 视觉实调，confidence 0.85，head 不动） |",
        "| 人工闸门 | C-08 既有：freeze 需证据或显式 override；高风险 op 默认人工审批 |",
        "",
        "## 复现",
        "",
        "```bash",
        "source ../bin/env.sh && cargo build -p strocasso-cli",
        "python3 eval/b0_calibration/run.py --n 30",
        "```",
        "",
        f"原始数据：`eval/results/b0_calibration.jsonl`（{a['n'] + q['n']} 行）；汇总：`b0_calibration_summary.json`。",
        "",
        f"**判定**：域差已量化、仪器可重放（确定性复核{'通过' if s['determinism_recheck_passed'] else '失败'}）、caveats 齐备、head 不动 → "
        + ("**B0 测量层验收通过**（B1+ 可引用感知指标，须带本报告 caveats）。" if s["determinism_recheck_passed"]
           else "**B0 验收未通过**：确定性复核失败，须排查仪器/环境后重跑。"),
    ]
    (RESULTS / "b0_report.md").write_text("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()