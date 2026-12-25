"""A0.5 驱动器：条件 T1/T2/T3/B-SVG/scripted，指标与报告。零第三方依赖。"""
import argparse, json, os, re, shutil, subprocess, sys, tempfile, time
import fixtures as F
import agent as A

HERE = os.path.dirname(os.path.abspath(__file__))
POLICY = open(os.path.join(HERE, "..", "policies", "agent_policy_v1.md")).read()

def cli(bin, store, args):
    out = subprocess.run([bin, "--store", store] + args, capture_output=True, text=True, timeout=120)
    try:
        return json.loads(out.stdout)
    except Exception:
        return {"error": "non-json", "stdout": out.stdout[:500], "stderr": out.stderr[:500], "code": out.returncode}

def read_scene(store):
    return json.load(open(os.path.join(store, "state.json")))["scene"]

def setup(bin, f, tag):
    store = tempfile.mkdtemp(prefix=f"a05_{tag}_")
    cli(bin, store, ["init"])
    p = os.path.join(store, "init.json")
    json.dump(f["init_ops"], open(p, "w"))
    r = cli(bin, store, ["apply", "--ops", p, "--actor", "fixture"])
    assert r.get("status") == "committed", f"fixture init failed: {r}"
    return store

def task_text(f):
    lines = [f"画布 {f['canvas']['w']}×{f['canvas']['h']}px。修复场景使以下断言全部成立："]
    for a in f["assertions"]:
        k = a["kind"]
        if k == "no_violations": lines.append("- 无被违反的约束")
        elif k == "constraint_satisfied": lines.append(f"- 约束 {a['id']} 满足")
        elif k == "positioned": lines.append(f"- {a['id']} 位置已确定（非欠约束）且在画布内")
        elif k == "within_canvas": lines.append(f"- {a['id']} 完全在画布内")
        elif k == "ratio_max": lines.append(f"- {a['id']} 宽度 ≤ 画布的 {int(a['max']*100)}%")
        elif k == "relation": lines.append(f"- {a['subject']} 在 {a['object']} 的 {a['type']} 方向")
    return "\n".join(lines)

def initial_input(bin, store, f, cond):
    if cond == "T2":
        s = read_scene(store)
        return json.dumps({"canvas": s["canvas"], "elements": s["elements"], "constraints": s["constraints"]}, ensure_ascii=False)
    d = cli(bin, store, ["describe", "--lod", "relations"])
    return json.dumps(d, ensure_ascii=False)

def run_llm(bin, f, cond, k_index):
    store = setup(bin, f, f"{cond}_{f['id']}_{k_index}")
    desc_full = cli(bin, store, ["describe", "--lod", "full"])
    scene = read_scene(store)
    probes = F.probes(f, desc_full, scene)
    tokens = 0
    # 探针：先验（无描述）vs 后验（有初始输入）
    prior = A.ask_probes(probes, task_text(f))
    init = initial_input(bin, store, f, cond)
    png = None
    if cond == "T3":
        png_path = os.path.join(store, "v.png")
        cli(bin, store, ["render", "--mode", "formal", "--out", png_path])
        png = open(png_path, "rb").read()
    post = A.ask_probes(probes, task_text(f) + "\n\n当前状态：\n" + init, image_png=png)
    messages = [{"role": "system", "content": POLICY},
                {"role": "user", "content": task_text(f) + "\n\n当前状态：\n" + init}]
    rounds = 0; done = False; final = None
    init_violated = len(desc_full["solver_facts"]["violated"])
    while rounds < f["max_rounds"] and not done:
        rounds += 1
        try:
            text, tok = A.chat(messages, image_png=png if cond == "T3" and rounds == 1 else None)
        except Exception as e:
            final = {"error": str(e)}; break
        tokens += tok
        act = A.extract_action(text)
        if act is None:
            messages += [{"role": "assistant", "content": text},
                         {"role": "user", "content": "未解析到 JSON 动作。请按协议输出。"}]
            continue
        messages.append({"role": "assistant", "content": text})
        if act.get("done"):
            done = True
            break
        if act.get("query"):
            if cond == "T2":
                fb = {"error": "describe not available in T2 (raw-state condition)"}
            else:
                lod = act["query"].get("lod", "relations")
                fb = cli(bin, store, ["describe", "--lod", lod])
        elif act.get("ops") is not None:
            p = os.path.join(store, f"ops_{rounds}.json")
            json.dump(act["ops"], open(p, "w"))
            args = ["apply", "--ops", p, "--actor", "llm_actor", "--intent", act.get("intent", "")]
            fb = cli(bin, store, args)
        else:
            fb = {"error": "unknown action"}
        messages.append({"role": "user", "content": "结果：\n" + json.dumps(fb, ensure_ascii=False)[:6000]})
    desc_full = cli(bin, store, ["describe", "--lod", "full"])
    scene = read_scene(store)
    results = F.evaluate(f, desc_full, scene)
    success = all(ok for _, ok in results)
    new_v = max(0, len(desc_full["solver_facts"]["violated"]) - init_violated)
    def acc(ans):
        if not ans: return None
        return sum(a == p["answer"] for a, p in zip(ans, probes)) / len(probes)
    run = {"fixture": f["id"], "class": f["class"], "condition": cond, "k": k_index,
           "success": success, "rounds": rounds, "tokens": tokens, "done_declared": done,
           "misjudge": done and not success, "new_violations": new_v,
           "probe_prior": acc(prior), "probe_post": acc(post),
           "assertions": [{"a": a, "ok": ok} for a, ok in results]}
    shutil.rmtree(store, ignore_errors=True)
    return run

def run_scripted(bin, f):
    """确定性规则基线（无 LLM）：验证 harness + 给下界参考。"""
    store = setup(bin, f, f"scripted_{f['id']}")
    rounds = 0
    for _ in range(f["max_rounds"]):
        d = cli(bin, store, ["describe", "--lod", "full"])
        s = read_scene(store)
        els = {e["id"]: e for e in d["elements"]}
        cons = s["constraints"]
        ops = []
        for cid in d["solver_facts"]["violated"]:
            c = cons.get(cid)
            if not c: continue
            if c["type"] in ("left_of", "right_of", "above", "below", "align_top") and c["priority"] != "required":
                for aid, ac in cons.items():
                    if ac["subject"] == c["subject"] and ac["type"] == "absolute" and ac["priority"] == "required":
                        ops.append({"op": "remove_constraint", "id": aid})
            elif c["type"] == "no_overlap":
                subj = els.get(c["subject"], {}).get("bbox_px", [0, 0, 100, 100])
                ops.append({"op": "move", "id": c["object"], "dx": subj[2] + 30, "dy": 0})
        under_by_el = {}
        for u in d["solver_facts"]["underdetermined"]:
            eid, attr = u.split(".")
            under_by_el.setdefault(eid, set()).add(attr)
        for eid, attrs in under_by_el.items():
            if eid not in els:
                continue
            if attrs & {"w", "h"}:
                ops.append({"op": "resize", "id": eid, "w": 160, "h": 60})
            # weak 定位：让位于已有 required 关系约束，只补自由自由度。
            ops.append({"op": "set_constraint", "subject": eid, "type": "absolute",
                        "params": {"x": (f["canvas"]["w"] - 160) / 2, "y": 40}, "priority": "weak"})
        for a in f["assertions"]:
            if a["kind"] == "within_canvas" and a["id"] in els:
                if any(o.get("subject") == a["id"] and o.get("type") == "absolute" for o in ops):
                    continue  # 本批已有定位 op（欠约束元素），避免同批 required 冲突
                b = els[a["id"]]["bbox_px"]; cw, ch = f["canvas"]["w"], f["canvas"]["h"]
                nx = min(max(b[0], 10), cw - b[2] - 10); ny = min(max(b[1], 10), ch - b[3] - 10)
                if nx != b[0] or ny != b[1]:
                    aid = next((cid for cid, c in cons.items()
                                if c["subject"] == a["id"] and c["type"] == "absolute"), None)
                    op = {"op": "set_constraint", "subject": a["id"], "type": "absolute",
                          "params": {"x": nx, "y": ny}, "priority": "required"}
                    if aid: op["id"] = aid
                    ops.append(op)
            if a["kind"] == "relation" and a["type"] == "left_of":
                for cid, c in cons.items():
                    if c["subject"] == a["subject"] and c["type"] == "right_of":
                        ops.append({"op": "remove_constraint", "id": cid})
                        ops.append({"op": "set_constraint", "subject": a["subject"], "type": "left_of",
                                    "object": a["object"], "params": {"gap": 12, "align": "top"}, "priority": "required"})
            if a["kind"] == "ratio_max" and a["id"] in els:
                if els[a["id"]]["bbox_px"][2] / f["canvas"]["w"] > a["max"]:
                    ops.append({"op": "resize", "id": a["id"], "w": "70%canvas.w"})
                    cw = f["canvas"]["w"]
                    aid = next((cid for cid, c in cons.items()
                                if c["subject"] == a["id"] and c["type"] == "absolute"), None)
                    op = {"op": "set_constraint", "subject": a["id"], "type": "absolute",
                          "params": {"x": (cw - 0.7 * cw) / 2, "y": els[a["id"]]["bbox_px"][1]}, "priority": "required"}
                    if aid: op["id"] = aid
                    ops.append(op)
        if not ops:
            break
        rounds += 1
        p = os.path.join(store, f"s_{rounds}.json")
        json.dump(ops, open(p, "w"))
        cli(bin, store, ["apply", "--ops", p, "--actor", "scripted"])
    d = cli(bin, store, ["describe", "--lod", "full"])
    results = F.evaluate(f, d, read_scene(store))
    success = all(ok for _, ok in results)
    run = {"fixture": f["id"], "class": f["class"], "condition": "scripted", "k": 0,
           "success": success, "rounds": rounds, "tokens": 0, "done_declared": True,
           "misjudge": False, "new_violations": 0, "probe_prior": None, "probe_post": None,
           "assertions": [{"a": a, "ok": ok} for a, ok in results]}
    shutil.rmtree(store, ignore_errors=True)
    return run

def run_bsvg(bin, f, k_index):
    """B-SVG 基线：同 LLM 直写 SVG，几何断言评估，解析失败重试一次。"""
    import xml.etree.ElementTree as ET
    store = setup(bin, f, f"BSVG_{f['id']}_{k_index}")
    d = cli(bin, store, ["describe", "--lod", "full"])
    s = read_scene(store)
    tokens = 0
    prompt = (task_text(f) + "\n\n当前场景元素（id, x, y, w, h）：\n" +
              json.dumps([{ "id": e["id"], "bbox": e["bbox_px"]} for e in d["elements"]], ensure_ascii=False) +
              "\n\n直接输出修复后的完整 SVG（画布 1200×800，每个元素用 <rect id=\"元素id\" x= y= width= height=/>），仅输出 SVG 代码。")
    rects = None
    for attempt in range(2):
        text, tok = A.chat([{"role": "system", "content": "你是 SVG 布局专家。仅输出 SVG 代码。"},
                            {"role": "user", "content": prompt}], max_tokens=2000)
        tokens += tok
        m = re.search(r"<svg.*</svg>", text, re.S)
        try:
            root = ET.fromstring(m.group(0) if m else text)
            rects = {}
            for r in root.iter():
                if r.tag.endswith("rect") and r.get("id"):
                    rects[r.get("id")] = [float(r.get("x", 0)), float(r.get("y", 0)),
                                          float(r.get("width", 0)), float(r.get("height", 0))]
            break
        except Exception:
            prompt += "\n上次输出无法解析为 SVG，请仅输出合法 SVG。"
    cw, ch = f["canvas"]["w"], f["canvas"]["h"]
    results = []
    for a in f["assertions"]:
        k = a["kind"]; ok = False
        if rects is not None:
            if k == "within_canvas":
                b = rects.get(a["id"])
                ok = bool(b) and b[0] >= -1 and b[1] >= -1 and b[0]+b[2] <= cw+1 and b[1]+b[3] <= ch+1
            elif k == "ratio_max":
                b = rects.get(a["id"])
                ok = bool(b) and b[2]/cw <= a["max"]+0.01
            elif k == "relation":
                sb, ob = rects.get(a["subject"]), rects.get(a["object"])
                if sb and ob:
                    t = a["type"]
                    ok = (sb[0]+sb[2] <= ob[0]+1 if t == "left_of" else
                          ob[0]+ob[2] <= sb[0]+1 if t == "right_of" else
                          sb[1]+sb[3] <= ob[1]+1 if t == "above" else
                          ob[1]+ob[3] <= sb[1]+1)
            elif k == "positioned":
                ok = a["id"] in rects
            elif k in ("no_violations", "constraint_satisfied"):
                ok = True
                for cid, c in s["constraints"].items():
                    if k == "constraint_satisfied" and cid != a["id"]:
                        continue
                    sb, ob = rects.get(c["subject"]), rects.get(c.get("object", ""))
                    if c["type"] in ("left_of", "right_of") and sb and ob:
                        gap = c.get("params", {}).get("gap", 0)
                        good = sb[0]+sb[2]+gap <= ob[0]+1 if c["type"] == "left_of" else ob[0]+ob[2]+gap <= sb[0]+1
                        ok = ok and good
                    elif c["type"] == "no_overlap" and sb and ob:
                        ok = ok and not (sb[0] < ob[0]+ob[2] and ob[0] < sb[0]+sb[2] and sb[1] < ob[1]+ob[3] and ob[1] < sb[1]+sb[3])
        results.append((a, ok))
    success = all(ok for _, ok in results)
    run = {"fixture": f["id"], "class": f["class"], "condition": "B-SVG", "k": k_index,
           "success": success, "rounds": 1, "tokens": tokens, "done_declared": True,
           "misjudge": False, "new_violations": 0, "probe_prior": None, "probe_post": None,
           "assertions": [{"a": a, "ok": ok} for a, ok in results]}
    shutil.rmtree(store, ignore_errors=True)
    return run

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", default=os.path.join(HERE, "..", "..", "target", "debug", "strocasso"))
    ap.add_argument("--condition", default="scripted")
    ap.add_argument("--k", type=int, default=1)
    ap.add_argument("--limit", type=int, default=0)
    ap.add_argument("--classes", default="")
    ap.add_argument("--out", default=os.path.join(HERE, "..", "results"))
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)
    fs = F.all_fixtures()
    if args.classes:
        fs = [f for f in fs if f["class"] in args.classes.split(",")]
    if args.limit:
        fs = fs[:args.limit]
    runs = []
    t0 = time.time()
    for f in fs:
        for ki in range(args.k):
            if args.condition == "scripted":
                r = run_scripted(args.bin, f)
            elif args.condition == "B-SVG":
                r = run_bsvg(args.bin, f, ki)
            else:
                r = run_llm(args.bin, f, args.condition, ki)
            runs.append(r)
            print(f"[{r['condition']}] {r['fixture']} k{ki}: {'PASS' if r['success'] else 'FAIL'} rounds={r['rounds']} tokens={r['tokens']}", flush=True)
    stamp = time.strftime("%Y%m%d_%H%M%S")
    jl = os.path.join(args.out, f"runs_{args.condition}_{stamp}.jsonl")
    with open(jl, "w") as fh:
        for r in runs:
            fh.write(json.dumps(r, ensure_ascii=False) + "\n")
    # 聚合
    n = len(runs); succ = sum(r["success"] for r in runs)
    by_class = {}
    for r in runs:
        by_class.setdefault(r["class"], []).append(r["success"])
    pri = [r["probe_prior"] for r in runs if r["probe_prior"] is not None]
    post = [r["probe_post"] for r in runs if r["probe_post"] is not None]
    report = [f"# A0.5 运行报告 {args.condition} ({stamp})",
              f"- 运行数: {n}；修复成功率: {succ}/{n} = {succ/n:.1%}",
              f"- 误判率: {sum(r['misjudge'] for r in runs)}/{n}",
              f"- 平均轮数: {sum(r['rounds'] for r in runs)/n:.1f}；总 tokens: {sum(r['tokens'] for r in runs)}",
              f"- 新错误引入: {sum(r['new_violations'] for r in runs)}",
              f"- 探针先验正确率: {sum(pri)/len(pri):.1%}" if pri else "- 探针: N/A",
              f"- 探针后验正确率: {sum(post)/len(post):.1%}" if post else "",
              f"- 耗时: {time.time()-t0:.0f}s", "", "| 类 | 成功率 |", "|---|---|"]
    for c, v in sorted(by_class.items()):
        report.append(f"| {c} | {sum(v)}/{len(v)} |")
    rp = os.path.join(args.out, f"report_{args.condition}_{stamp}.md")
    open(rp, "w").write("\n".join(report))
    print("\n".join(report))
    print(f"\nruns: {jl}\nreport: {rp}")

if __name__ == "__main__":
    main()
