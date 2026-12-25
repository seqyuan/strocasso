"""A0.5 跨条件汇总与判定（协议 §4）。"""
import glob, json, os, sys

HERE = os.path.dirname(os.path.abspath(__file__))
RES = os.path.join(HERE, "..", "results")

def load_latest(cond):
    files = sorted(glob.glob(os.path.join(RES, f"runs_{cond}_*.jsonl")))
    if not files:
        return []
    return [json.loads(l) for l in open(files[-1])]

def rate(runs):
    return sum(r["success"] for r in runs) / len(runs) if runs else None

def main():
    conds = ["scripted", "T1", "T2", "T3", "B-SVG"]
    data = {c: load_latest(c) for c in conds}
    lines = ["# A0.5 盲回路证伪 — 跨条件汇总", ""]
    lines.append("| 条件 | n | 修复成功率 | 误判率 | 平均轮数 | 总tokens | 探针先验 | 探针后验 | 增益 |")
    lines.append("|---|---|---|---|---|---|---|---|---|")
    for c in conds:
        rs = data[c]
        if not rs:
            lines.append(f"| {c} | 0 | — | — | — | — | — | — | — |")
            continue
        pri = [r["probe_prior"] for r in rs if r["probe_prior"] is not None]
        post = [r["probe_post"] for r in rs if r["probe_post"] is not None]
        pr = sum(pri) / len(pri) if pri else None
        po = sum(post) / len(post) if post else None
        gain = f"{po - pr:+.1%}" if pr is not None and po is not None else "—"
        lines.append(
            f"| {c} | {len(rs)} | {rate(rs):.1%} | {sum(r['misjudge'] for r in rs)/len(rs):.1%} | "
            f"{sum(r['rounds'] for r in rs)/len(rs):.1f} | {sum(r['tokens'] for r in rs)} | "
            f"{pr:.1%} | {po:.1%} | {gain} |" if pr is not None and po is not None else
            f"| {c} | {len(rs)} | {rate(rs):.1%} | {sum(r['misjudge'] for r in rs)/len(rs):.1%} | "
            f"{sum(r['rounds'] for r in rs)/len(rs):.1f} | {sum(r['tokens'] for r in rs)} | — | — | — |")
    # 按类
    lines += ["", "## T1 按错误类", "", "| 类 | 成功率 |", "|---|---|"]
    by = {}
    for r in data["T1"]:
        by.setdefault(r["class"], []).append(r["success"])
    for c, v in sorted(by.items()):
        lines.append(f"| {c} | {sum(v)}/{len(v)} |")
    # 判定
    t1, t2 = data["T1"], data["T2"]
    lines += ["", "## 判定（协议 §4）", ""]
    if t1:
        r1 = rate(t1)
        pri = [r["probe_prior"] for r in t1 if r["probe_prior"] is not None]
        post = [r["probe_post"] for r in t1 if r["probe_post"] is not None]
        gain_ok = bool(pri and post and sum(post) / len(post) > sum(pri) / len(pri) + 0.1)
        if r1 >= 0.70 and gain_ok:
            lines.append(f"**通过**：T1={r1:.1%} ≥70% 且描述信息增益显著（>+10pp）。A0 闭环成立，进 A1a。")
        elif r1 >= 0.50:
            lines.append(f"**部分通过**：T1={r1:.1%}。分析失败模式，迭代描述信息架构后重跑。")
        else:
            lines.append(f"**不通过**：T1={r1:.1%} <50%。回炉描述信息架构（见协议 §4 三问）。")
        if t2:
            lines.append(f"- T1 vs T2（描述 vs 原始状态）：{r1:.1%} vs {rate(t2):.1%}。")
        if data["T3"]:
            lines.append(f"- T1 vs T3（视觉增益）：{r1:.1%} vs {rate(data['T3']):.1%}。")
        if data["B-SVG"]:
            lines.append(f"- T1 vs B-SVG（直写 SVG 基线）：{r1:.1%} vs {rate(data['B-SVG']):.1%}。")
    else:
        lines.append("T1 尚未运行。")
    out = os.path.join(RES, "a0_5_summary.md")
    open(out, "w").write("\n".join(lines))
    print("\n".join(lines))
    print(f"\n→ {out}")

if __name__ == "__main__":
    main()
