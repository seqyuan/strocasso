# B0 校准报告：艺术线条 vs QuickDraw 域差

**仪器**：`clip_vit_b32_zeroshot_v1@openai/clip-vit-base-patch32@3d74acf9a28c67741b2f4f2ea7635f0aaf6f0268`（固定权重 + 固定预处理 + CPU float32；提示模板 "a line drawing of a {role}"）
**词表**：cat, chair, house, tree, cup, fish, bird, flower（8 共享角色）
**样本**：艺术域 8（手工极简 stroke，本系统 line_only 渲染）；QuickDraw 域 240（GCS full/simplified 向量（256 归一）→ stroke 化 → 同一渲染管线，每类 ≤30，recognized=true）
**确定性复核**：前 12 项独立进程重跑，分布逐位一致 = **通过**

## 域差总表（艺术 − QuickDraw）

| 指标 | 艺术线条 | QuickDraw | 域差 |
|---|---|---|---|
| top1 准确率 | 75.0% | 76.2% | -1.2% |
| mean p(真角色) | 0.540 | 0.706 | -0.166 |
| mean 识别度 (max p) | 0.711 | 0.757 | -0.046 |
| mean 归一化熵 | 0.403 | 0.333 | 0.069 |
| median 识别度 | 0.652 | 0.936 | — |
| median 熵 | 0.512 | 0.151 | — |

## 逐角色（top1 准确率 / mean 识别度）

| 角色 | 艺术 | QuickDraw |
|---|---|---|
| cat | 100.0% / 0.420 | 6.7% / 0.304 |
| chair | 100.0% / 0.555 | 73.3% / 0.688 |
| house | 100.0% / 0.999 | 96.7% / 0.833 |
| tree | 100.0% / 0.526 | 66.7% / 0.743 |
| cup | 100.0% / 0.749 | 96.7% / 0.904 |
| fish | 100.0% / 0.998 | 96.7% / 0.909 |
| bird | 0.0% / 0.910 | 86.7% / 0.809 |
| flower | 0.0% / 0.530 | 86.7% / 0.866 |

## Caveats（报告强制携带）

1. CLIP 零样本存在域差：照片/文本训练分布 vs 线条艺术；上表即域差量化，**非消除**。
2. 艺术域样本仅 8（每角色 1，手工极简）；统计效力有限，B3 扩充语料后重校准。
3. QuickDraw 经本系统渲染管线（stroke 化 + 抽稀 ≤80 点 + 居中拟合），与原始 28×28 位位图域不完全等同。
4. 概率仅相对调用方词表；词表变更 → 分布变更（证据键含 render_ctx/instrument/seed，C-04）。
5. CPU float32 跨平台位级一致不承诺；measured 重放 = 重算或按内容哈希取回（C-10）。
6. 识别度/熵是测量不是真理；重要决策多评审交叉 + 人工抽检（§8.4）。
7. 逐类偏差显著：QuickDraw cat top1 仅 6.7%（CLIP 零样本类级弱点）；艺术 bird/flower 误判。recognizability_floor 须按角色校准，不可用全局阈值；B3 扩充语料 + 混淆分析。

## B0 验收映射

| 验收条件 | 证据 |
|---|---|
| 多义熵/识别度可测可重放 | types §8.3 公式单测 + kernel b0_critique_replay 测试 + 本报告确定性复核 |
| 域差已知 | 本报告域差总表（艺术 vs QuickDraw，同管线同词表） |
| 报告有 caveats | sidecar 强制 3 条 + kernel 空 caveats 兜底；本报告 6 条 |
| 测量不移动 head | kernel c07_critique_does_not_move_head + CLI e2e（state.json 位级不变） |
| judged 只取回 | EvidenceEntry 构造即强制 Fetch（C-10）+ kernel b0 测试 |
| VLM 外环可用 | eval/results/b0_vlm_judged_example.json（qwen4-max 视觉实调，confidence 0.85，head 不动） |
| 人工闸门 | C-08 既有：freeze 需证据或显式 override；高风险 op 默认人工审批 |

## 复现

```bash
source ../bin/env.sh && cargo build -p strocasso-cli
python3 eval/b0_calibration/run.py --n 30
```

原始数据：`eval/results/b0_calibration.jsonl`（248 行）；汇总：`b0_calibration_summary.json`。

**判定**：域差已量化、仪器可重放（确定性复核通过）、caveats 齐备、head 不动 → **B0 测量层验收通过**（B1+ 可引用感知指标，须带本报告 caveats）。
