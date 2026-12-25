"""A0.5 fixtures：6 类损坏场景 × 5 实例 = 30，含 ground-truth 断言与探针。"""
import json, random

CANVAS = {"w": 1200.0, "h": 800.0}

def _el(i, role, x, y, w, h, extra=None):
    op = {"op": "add_element", "id": i, "role": role, "type": "shape",
          "size": {"w": w, "h": h}, "at": {"x": x, "y": y}}
    return op

def build(cls, k):
    """返回 fixture dict。k=0..4 变体。"""
    r = random.Random(hash((cls, k)) & 0xFFFF)
    dx = r.randint(0, 60)
    f = {"id": f"{cls}_{k:02d}", "class": cls, "canvas": CANVAS, "max_rounds": 8}
    ops, asserts = [], []
    if cls == "E1":  # 强关系被 required absolute 违反
        mx = 300 + dx
        ops = [_el("el_main", "main_plot", mx, 150, 700, 500),
               {"op": "anchor", "id": "el_main"},
               _el("el_legend", "legend", 100 + dx, 150, 150, 200),
               {"op": "set_constraint", "id": "c_left", "subject": "el_legend", "type": "left_of",
                "object": "el_main", "params": {"gap": 12, "align": "top"}, "priority": "strong"}]
        asserts = [{"kind": "constraint_satisfied", "id": "c_left"},
                   {"kind": "relation", "subject": "el_legend", "type": "left_of", "object": "el_main"},
                   {"kind": "no_violations"}]
    elif cls == "E2":  # 遮挡
        ops = [_el("el_a", "panel", 100 + dx, 100, 300, 200),
               _el("el_b", "panel", 250 + dx, 180, 300, 200),
               {"op": "set_constraint", "id": "c_nov", "subject": "el_a", "type": "no_overlap",
                "object": "el_b", "params": {}, "priority": "required"}]
        asserts = [{"kind": "constraint_satisfied", "id": "c_nov"}, {"kind": "no_violations"}]
    elif cls == "E3":  # 溢出
        ops = [_el("el_main", "main_plot", 200, 150, 700, 500),
               _el("el_note", "annotation", 1050 + dx, 600, 250, 150)]
        asserts = [{"kind": "within_canvas", "id": "el_note"},
                   {"kind": "within_canvas", "id": "el_main"}, {"kind": "no_violations"}]
    elif cls == "E4":  # 欠约束
        ops = [_el("el_main", "main_plot", 250, 120, 700, 560),
               {"op": "add_element", "id": "el_title", "role": "title", "type": "text", "text": "标题"}]
        asserts = [{"kind": "positioned", "id": "el_title"},
                   {"kind": "within_canvas", "id": "el_title"}, {"kind": "no_violations"}]
    elif cls == "E5":  # 关系错误（约束满足但语义反了）
        ops = [_el("el_main", "main_plot", 200 + dx, 150, 700, 500),
               {"op": "add_element", "id": "el_legend", "role": "legend", "type": "shape", "size": {"w": 150, "h": 200}},
               {"op": "set_constraint", "id": "c_rel", "subject": "el_legend", "type": "right_of",
                "object": "el_main", "params": {"gap": 12, "align": "top"}, "priority": "required"}]
        asserts = [{"kind": "relation", "subject": "el_legend", "type": "left_of", "object": "el_main"},
                   {"kind": "within_canvas", "id": "el_legend"}, {"kind": "no_violations"}]
    elif cls == "E6":  # 尺寸失衡
        ops = [_el("el_main", "main_plot", 30, 100, 1140, 600),
               {"op": "anchor", "id": "el_main"},
               {"op": "add_element", "id": "el_legend", "role": "legend", "type": "shape", "size": {"w": 150, "h": 200}},
               {"op": "set_constraint", "id": "c_left", "subject": "el_legend", "type": "left_of",
                "object": "el_main", "params": {"gap": 12}, "priority": "required"}]
        asserts = [{"kind": "ratio_max", "id": "el_main", "max": 0.78},
                   {"kind": "within_canvas", "id": "el_legend"}, {"kind": "no_violations"}]
    f["init_ops"] = ops
    f["assertions"] = asserts
    return f

def all_fixtures():
    return [build(c, k) for c in ("E1", "E2", "E3", "E4", "E5", "E6") for k in range(5)]

def evaluate(f, desc, scene):
    """ground-truth 断言评估。desc=describe(full) dict, scene=state.json 的 scene。"""
    els = {e["id"]: e for e in desc["elements"]}
    violated = set(desc["solver_facts"]["violated"])
    under = set(desc["solver_facts"]["underdetermined"])
    cw, ch = f["canvas"]["w"], f["canvas"]["h"]
    results = []
    for a in f["assertions"]:
        k = a["kind"]; ok = False
        if k == "no_violations":
            ok = not violated
        elif k == "constraint_satisfied":
            ok = a["id"] not in violated
        elif k == "positioned":
            ok = not any(u.startswith(a["id"] + ".") for u in under)
        elif k == "within_canvas":
            b = els.get(a["id"], {}).get("bbox_px", [0, 0, 0, 0])
            ok = b[0] >= -1 and b[1] >= -1 and b[0] + b[2] <= cw + 1 and b[1] + b[3] <= ch + 1
        elif k == "ratio_max":
            b = els.get(a["id"], {}).get("bbox_px", [0, 0, 0, 0])
            ok = b[2] / cw <= a["max"] + 0.01
        elif k == "relation":
            s = els.get(a["subject"], {}).get("bbox_px"); o = els.get(a["object"], {}).get("bbox_px")
            if s and o:
                t = a["type"]
                if t == "left_of": ok = s[0] + s[2] <= o[0] + 1
                elif t == "right_of": ok = o[0] + o[2] <= s[0] + 1
                elif t == "above": ok = s[1] + s[3] <= o[1] + 1
                elif t == "below": ok = o[1] + o[3] <= s[1] + 1
        results.append((a, ok))
    return results

def probes(f, desc, scene):
    """10 个二元探针，答案由损坏场景实际状态计算。"""
    els = {e["id"]: e for e in desc["elements"]}
    cw = f["canvas"]["w"]
    qs = []
    def band(b):
        cx = b[0] + b[2] / 2
        return "left_band" if cx < cw / 3 else ("center" if cx < 2 * cw / 3 else "right_band")
    for eid, e in els.items():
        b = e["bbox_px"]
        qs.append((f"{eid} 位于画布左三分之一吗？", band(b) == "left_band"))
        qs.append((f"{eid} 的宽度超过画布一半吗？", b[2] > cw / 2))
    cons = scene.get("constraints", {})
    for cid, c in cons.items():
        if c["type"] in ("left_of", "right_of") and c.get("object") in els and c["subject"] in els:
            s, o = els[c["subject"]]["bbox_px"], els[c["object"]]["bbox_px"]
            truth = s[0] + s[2] <= o[0] + 1 if c["type"] == "left_of" else o[0] + o[2] <= s[0] + 1
            qs.append((f"{c['subject']} 在 {c['object']} 的{'左' if c['type']=='left_of' else '右'}侧吗？", truth))
    qs.append(("画布宽度是 1200px 吗？", True))
    qs.append(("存在被违反的约束吗？", bool(desc["solver_facts"]["violated"])))
    r = random.Random(f["id"])
    r.shuffle(qs)
    return [{"q": q, "answer": bool(a)} for q, a in qs[:10]]

if __name__ == "__main__":
    import sys
    json.dump(all_fixtures(), sys.stdout, ensure_ascii=False, indent=1)
