# LLM 可操控构图系统设计文档

**版本**：v0.2  
**定位**：面向普通大语言模型的通用构图/绘图辅助系统  
**核心命题**：LLM 不擅长精确坐标与一次性全局规划，擅长意图表达、关系声明、逐步试探与文本读取。系统应把“构图”重新定义为：**带语义的约束事务状态机，渲染是它的查询函数**。v0.2 新增：**Stroke（手势线条）作为一等公民**，把“简单线条/毕加索式简化”实现为**动作先验 + 经济性预算 + 多义保留 + 未完成性**，而非风格滤镜或低分辨率。

---

## 0. 摘要

现有 SVG、matplotlib、MATLAB 图形系统均默认“人类是精确构造者”：坐标是主要接口，渲染是编辑之后的终态，隐式状态依赖调用顺序。LLM 是“逐步试探的意图表达者”：空间推理弱、需要即时反馈、会犯错、会回滚、依赖显式上下文。

本系统不把 LLM 当作“渲染器”，而把它当作**构图意图的规划者**。系统维护显式场景状态、约束集、语义四叉树、Stroke 库与事务日志；LLM 通过意图级原语操作状态，通过渲染查询读取结构化视觉描述；diffusion 仅作为局部渲染器，不接管全局结构。

设计关键词：**约束即接口、渲染即查询、语义四叉树、Stroke 先验、经济性预算、多义保留、事务回滚、未完成性、双向寻址、局部 diffusion**。

---

## 1. 背景与问题

### 1.1 现有系统底层假设

| 系统 | 权威表示 | 主要接口 | 隐含假设 | 对 LLM 的失配 |
|---|---|---|---|---|
| SVG | XML 文档树 | 坐标/属性 | 编写者已知最终画面 | 需全局规划、无查询接口、隐式继承 |
| matplotlib | 对象树 + 状态机 | 命令序列 | 用户给数据、库管美学 | 调用顺序依赖、布局事后调整、错误延迟 |
| MATLAB 图形 | 句柄对象 | 句柄属性 | 交互式探索 | 句柄状态隐含、无事务语义 |
| 全图 T2I | 像素/潜变量 | 提示词 | 一次生成可接受 | 结构不可控、元素不可编辑、过程不可审计 |

### 1.2 核心失配

1. **坐标是主要接口**：LLM 被迫做不擅长的精确空间计算。
2. **渲染是终态**：LLM 无法“边想边看”，错误累积到渲染才暴露。
3. **隐式状态**：CSS 继承、当前 axes、句柄栈不在 LLM 显式上下文中。
4. **无事务语义**：改坏只能重来，试错成本高。
5. **文本表示与视觉表示割裂**：LLM 说的词无法精确对应画面元素。
6. **线条被当作几何路径**：现有系统不表达“动作先验、经济性、多义、重描、留白”，无法支持“简单线条”作为高压缩决策。

---

## 2. 设计目标与非目标

### 2.1 目标

- 普通文本 LLM 可通过意图与关系完成构图，不依赖视觉能力。
- 每个视觉元素可语义寻址、视觉寻址、可 diff、可回滚。
- 渲染是推理循环内建查询，返回图像 + 结构化视觉描述。
- 支持“先固定画框 → 粗层轮廓 → 自适应细分 → 局部精修”的生成过程。
- 支持“擦除/添加/替换/冻结/分支”等编辑原语。
- diffusion 只在局部需要写实合成或背景修复时介入。
- 过程可复现、可审计、可人机接力。
- 默认保留“未完成性”，显式冻结才视为完成。
- **v0.2**：支持 Stroke 级手势线条，表达动作先验、经济性预算、多义候选、ghost/重描、留白与未决状态。
- **v0.2**：支持“简单线条”作为受控简化，不是低分辨率或风格滤镜。

### 2.2 非目标

- 不做像素级专业绘画软件替代品。
- 不追求一次提示生成最终成品。
- 不要求 LLM 直接写 SVG path 或 matplotlib 代码。
- 不把 diffusion 全图生成作为主路径。
- 不强制所有任务都使用四叉树；四叉树是默认空间骨架，可替换为其他分层表示。
- **v0.2**：不把“毕加索式简化”实现为“无思考模式”或“降低分辨率”；简化必须是高承诺压缩。

---

## 3. 设计原则

1. **约束即接口，不是坐标**：LLM 声明关系，求解器算坐标。
2. **渲染即查询，不是终态**：`render()` 返回图像与结构化视觉描述。
3. **状态即画布，不是文档**：显式场景状态 + 事务日志，无隐式全局状态。
4. **语义四叉树作骨架**：固定画框为根，粗层建立轮廓，按语义复杂度或意图自适应分裂。
5. **擦除与添加统一于事务与遮罩**：意图层区分，底层共享求解/inpainting 机制。
6. **未完成性是一等公民**：节点默认“假设”状态，`freeze` 才关闭其他可能性。
7. **双向寻址**：语义描述 ↔ 元素 ID ↔ 视觉区域，可互相解析。
8. **LLM 不写绝对坐标，除非显式逃生舱**：`absolute()` 仅用于明确要求。
9. **过程可审计**：每次操作有事务、diff、受影响区域、provenance。
10. **局部 diffusion，不做全局失控**：遮罩来自节点边界或用户指定区域。
11. **v0.2 手脑分离**：动作先验（手）由 Stroke Prior 库提供；删减、抑制、多义、冻结（脑）由 LLM 通过意图原语决定。
12. **v0.2 少不是空，是抑制**：简单线条通过 `suppress_detail`、预算、多义保留实现，不是关闭思考。
13. **v0.2 错误可见**：重描、断线、ghost、修订痕迹可保留为过程证据。
14. **v0.2 观看者完成**：留白、不闭合、图底歧义是合法输出，不自动补全。

---

## 4. 核心概念与术语

| 术语 | 定义 |
|---|---|
| Scene | 当前构图状态的权威表示：元素、约束、语义四叉树、Stroke、版本号 |
| QuadNode | 语义四叉树节点：空间区域 + 语义角色 + 子节点 + 状态 |
| Element | 可渲染元素：形状、文本、图像、光栅层、组 |
| Stroke | **v0.2** 手势线条：几何 + 动作动力学 + 语义候选 + 经济性 + 状态 |
| Stroke Prior | **v0.2** 手部先验库：速度-曲率、起收笔、抖动、断笔、重描、闭合偏好 |
| Constraint | 关系约束：left_of、align_top、gap、fill、center_in 等 |
| SemanticTag | 语义标签：role、description、confidence、provenance |
| Transaction | 原子操作单元：before/after 快照、diff、受影响区域 |
| RenderQuery | 渲染查询：模式、区域、分辨率、是否返回描述 |
| VisualDescription | 结构化视觉描述：节点、bbox、z-order、遮挡、约束状态、未决子节点、stroke 描述 |
| Placeholder | 占位符：语义角色 + 提示 + 待定内容 |
| Freeze | 显式冻结：将当前状态标记为决策，关闭其他分支 |
| Exploration Mode | 探索模式：保留多分支，不自动冻结，不自动合并 |
| Provenance | 操作来源：LLM/用户、时间、事务 ID、理由、先验版本 |
| Economy Budget | **v0.2** 经济性预算：给定区域/任务允许的 stroke 数量或复杂度上限 |
| Ambiguity Candidates | **v0.2** 一条线可同时承担的多个语义解释 |
| Ghost | **v0.2** 被擦除/重描/修订的线条痕迹，保留过程可见 |
| Underdrawing | **v0.2** 底稿/重描层，用于显示修订过程 |

---

## 5. 系统架构

```text
┌─────────────────────────────────────────────────────────┐
│ LLM 推理循环                                             │
│ 意图 → 事务 → 渲染查询 → 读结构化描述 → 下一步            │
└─────────────────────────────────────────────────────────┘
        │ 操作原语（意图级）              │ 查询原语
        ▼                                ▼
┌──────────────┐   ┌──────────────┐   ┌──────────────┐
│ Transaction  │──▶│ Scene State  │──▶│ Constraint   │
│ Manager      │   │ 元素+约束+四叉树│   │ Solver       │
│ 事务/分支/回滚│   │ +Stroke      │   │ 坐标求解/冲突解释│
└──────────────┘   └──────────────┘   └──────────────┘
                          │
                          ▼
                  ┌──────────────┐
                  │ Stroke Prior │──▶ 手势候选/动力学参数
                  │ Library      │
                  └──────────────┘
                          │
                          ▼
                  ┌──────────────┐
                  │ Renderer     │──▶ 图像 + VisualDescription
                  │ 多模式渲染    │
                  └──────────────┘
                          │
                  ┌──────────────┐
                  │ Semantic     │──▶ 语义索引 / 双向绑定
                  │ Index        │
                  └──────────────┘
                          │
                  ┌──────────────┐
                  │ Diffusion    │──▶ 局部 inpainting / 墨迹/纸面
                  │ Local Renderer│
                  └──────────────┘
```

工具层通过 MCP 或等价协议暴露操作与查询；LLM 只选择工具、填参数、读结果、决定下一步。

---

## 6. 数据模型

### 6.1 Scene

```json
{
  "scene_id": "s_001",
  "version": 42,
  "canvas": {"x": 0, "y": 0, "w": 1200, "h": 800, "unit": "px"},
  "root_quad": "q_root",
  "elements": {},
  "strokes": {},
  "constraints": {},
  "semantic_index": {},
  "transaction_log": [],
  "mode": "exploration",
  "economy": {"global_stroke_budget": null, "region_budgets": {}}
}
```

### 6.2 QuadNode

```json
{
  "id": "q_root.left_top",
  "parent": "q_root",
  "bounds": {"x": 0, "y": 0, "w": 600, "h": 400},
  "depth": 1,
  "semantic_role": "background_sky",
  "state": "hypothesis",
  "children": [],
  "element_ids": [],
  "stroke_ids": [],
  "confidence": 0.7,
  "unresolved": true,
  "provenance": {"tx": "tx_018", "actor": "llm"}
}
```

节点状态：`placeholder` / `hypothesis` / `resolved` / `frozen` / `deprecated`。

### 6.3 Element

```json
{
  "id": "el_legend_01",
  "type": "group",
  "semantic_role": "legend",
  "quad_node": "q_root.right_bottom",
  "style": {"inherit": "theme"},
  "constraints": ["c_001", "c_002"],
  "render_layers": ["vector", "optional_raster"],
  "state": "resolved"
}
```

### 6.4 Stroke（v0.2 新增）

```json
{
  "id": "st_012",
  "type": "stroke",
  "geometry": {
    "type": "polyline|bezier",
    "points": [[x, y], "..."],
    "closure": "open|closed"
  },
  "dynamics": {
    "speed_profile": "fast_start_slow_end",
    "pressure_profile": "taper",
    "jitter": 0.3,
    "breaks": [0.42, 0.71],
    "retrace": true,
    "overshoot": 0.1
  },
  "semantic_candidates": [
    {"role": "back_contour", "confidence": 0.62},
    {"role": "arm_axis", "confidence": 0.55}
  ],
  "economy_cost": 1,
  "state": "hypothesis|ghost|frozen|deprecated",
  "quad_node": "q_root.center",
  "provenance": {"prior": "artist_hand_v3", "tx": "tx_021", "actor": "llm"},
  "negative_space_around": 0.41,
  "tension": 0.78,
  "unresolved": true
}
```

要点：**一条线可多义**；`ghost` 保留重描/擦除痕迹；`economy_cost` 进入预算；`state=hypothesis` 表示可被后续推翻。

### 6.5 Constraint

```json
{
  "id": "c_001",
  "type": "left_of",
  "subject": "el_legend_01",
  "object": "el_plot_area",
  "params": {"gap": 12, "align": "top"},
  "priority": "required",
  "status": "satisfied"
}
```

### 6.6 Transaction

```json
{
  "tx_id": "tx_019",
  "actor": "llm",
  "intent": "在左侧添加图例",
  "ops": ["add_element", "set_constraint"],
  "before_version": 42,
  "after_version": 43,
  "diff": {"added": ["el_legend_01"], "affected_regions": ["q_root.left"]},
  "status": "committed"
}
```

### 6.7 VisualDescription（v0.2 扩展）

```json
{
  "render_id": "r_101",
  "mode": "draft|formal|debug|summary|line_only|ambiguity_overlay|underdrawing",
  "nodes": [
    {
      "id": "q_root.left",
      "semantic_role": "legend_region",
      "bbox": [40, 60, 180, 220],
      "z_order": 3,
      "visibility": "visible",
      "occlusion": "none",
      "constraint_status": "satisfied",
      "unresolved_children": 2,
      "confidence": 0.8
    }
  ],
  "strokes": [
    {
      "id": "st_012",
      "role_candidates": ["back", "arm"],
      "closure": "open",
      "tension": 0.78,
      "negative_space_around": 0.41,
      "breaks": 2,
      "retrace": true,
      "state": "hypothesis",
      "unresolved": true
    }
  ],
  "unresolved_ambiguities": 2,
  "economy_remaining": 3,
  "warnings": [
    "q_root.left has unresolved placeholder",
    "st_012 has 2 role candidates"
  ],
  "affected_regions": ["q_root.left", "q_root.center"]
}
```

---

## 7. 操作原语与 API 草案

### 7.1 事务原语

```text
begin_tx(intent) -> tx_id
commit(tx_id) -> diff + affected_regions
rollback(tx_id)
branch(tx_id) -> branch_id
diff(tx_a, tx_b) -> structured_diff
```

### 7.2 构图原语

```text
add_element(type, role, anchor?, size?, style?, parent?) -> element_id
remove_element(element_id, mode="semantic|visual") -> tx_id
replace_element(element_id, new_spec) -> tx_id
set_semantic_role(element_id, role, confidence?) -> tx_id
set_constraint(subject, type, object?, params) -> constraint_id
align(elements, mode) -> tx_id
distribute(elements, axis, gap?) -> tx_id
group(elements, role?) -> group_id
annotate(target, text, anchor?) -> annotation_id
split_node(quad_node_id, reason="semantic_complexity|llm_intent") -> child_ids
merge_nodes(quad_node_ids) -> node_id
placeholder(role, hint, region?) -> placeholder_id
freeze(node_id_or_element_id, reason) -> tx_id
unfreeze(node_id) -> tx_id
```

### 7.3 Stroke 原语（v0.2 新增）

```text
propose_strokes(intent, region, budget?, ambiguity?, prior="hand_v3")
  -> candidate_strokes + 每条线的结构化描述

gesture(role, target, economy=high, ambiguity=high,
        closure=open, break=allowed, retrace=allowed, ghost=true)
  -> stroke_id

suppress_detail(region, target_stroke_count=6, keep_roles=["axis", "contour"])
  -> tx_id

allow_ambiguity(stroke_id, candidates=["back", "arm", "nose"]) -> tx_id
freeze_ambiguity(stroke_id, chosen_role) -> tx_id
redraw(stroke_id, variant="looser|tighter|broken") -> new_stroke_id
erase_to_ghost(stroke_id) -> tx_id
promote_ghost_to_visible(stroke_id) -> tx_id
set_stroke_budget(region, max_strokes|max_complexity) -> tx_id
set_hand_prior(prior_id) -> tx_id
```

### 7.4 查询原语

```text
render(mode, region?, resolution?, include_description=true) -> image + VisualDescription
describe(region?) -> VisualDescription
resolve(description_text) -> element_ids + bboxes
what_is_at(x, y) -> element_id + semantic_role + bbox
explain_constraint(constraint_id) -> satisfied|conflict + explanation
list_unresolved(region?) -> placeholder_nodes
list_stroke_ambiguities(region?) -> stroke_ids + candidates
```

### 7.5 约束语言示例

```text
left_of(subject, object, gap=12, align="top")
right_of / above / below
align_top / align_left / center_in
fill(parent) / fit_content / inherit_from(theme)
relative_to(target, dx, dy)  // 仅显式使用
absolute(x, y, w, h)         // 逃生舱，需显式标记
```

**原则**：默认关系约束；绝对坐标仅作为显式逃生舱，并在 VisualDescription 中标记 `absolute_override=true`。

---

## 8. 渲染即查询

### 8.1 渲染模式

| 模式 | 用途 | 输出 |
|---|---|---|
| `draft` | 早期结构检查 | 线框 + 语义标签 + 占位符 |
| `formal` | 正式视觉 | 完整渲染图像 |
| `debug` | 约束/遮挡/边界框 | 叠加约束可视化、bbox、z-order |
| `summary` | 不产生图像 | 纯文本结构化描述 |
| `diff` | 比较两个版本 | 受影响区域 + 元素级 diff |
| **`line_only`** | **v0.2** 线条级检查 | 只渲染线条 + 每条线角色候选、闭合度、张力、断点、重描、负空间 |
| **`ambiguity_overlay`** | **v0.2** 多义检查 | 叠加多义候选与未决区域 |
| **`underdrawing`** | **v0.2** 过程检查 | 显示 ghost/重描/修订痕迹 |

### 8.2 渲染返回

- 图像（可选）
- `VisualDescription`：节点、bbox、z-order、遮挡、可见性、约束状态、未决子节点、stroke 描述、置信度、warnings
- `affected_regions`：本次渲染或上次事务影响的四叉树区域
- `render_id` 与 `version`，保证可复现

### 8.3 关键约束

- 普通 LLM 不依赖视觉能力，只读 `VisualDescription` 即可决策。
- `render(summary)` 可在无图像情况下完成结构推理。
- 每次事务后自动返回轻量 `affected_regions`，避免全量重读。
- **v0.2**：`line_only` 返回 `economy_remaining` 与 `unresolved_ambiguities`，LLM 据此决定继续、抑制或冻结。

---

## 9. 语义四叉树骨架

### 9.1 固定画框

根节点 `q_root` 绑定 `canvas` 边界，画框大小由用户或任务显式固定。根节点语义角色为 `canvas`，状态 `hypothesis`。

### 9.2 粗层轮廓

粗层节点不要求精确坐标，只要求语义角色与大致关系：

```text
add_element(role="main_plot", anchor=center(canvas), size=0.7*canvas)
```

系统在粗层四叉树节点上建立“区域假设”，`render(draft)` 返回线框与语义标签。粗层轮廓是**可被后续推翻的假设**，不是最终画面的低清版。

### 9.3 自适应分裂

分裂触发条件：

1. **语义复杂度**：节点内存在多个语义角色或高信息密度。
2. **LLM 显式意图**：`split_node(node, reason="llm_intent")`。
3. **局部精修请求**：需要 diffusion 或细节合成。

默认不做均匀层级递进；平滑区域停留在粗粒度，复杂区域获得更深细分。

### 9.4 全局精炼与局部精炼

- **全局精炼**：`split_node(root, recursive=true)` 生成粗层网格，用于全局布局规划。
- **局部精炼**：`split_node(target_node)` 只细化指定区域。
- **合并**：`merge_nodes` 用于回退过度细分，保持表示容量与复杂度匹配。

### 9.5 未完成性

节点默认 `hypothesis`。`render()` 返回 `unresolved_children` 与 `warnings`。只有 `freeze(node, reason)` 才将节点标记为 `frozen`，表示“当前决策被接受，其他可能性关闭”。`unfreeze` 或 `branch` 可重新打开。

---

## 10. 擦除与添加

### 10.1 意图层区分

- **添加**：在目标区域插入新元素或占位符，遮罩 = 新元素边界或指定区域。
- **擦除**：将目标元素/节点标记为 `deprecated` 或 `placeholder`，遮罩 = 被移除区域，需要背景修复或重新求解。
- **替换**：先擦除语义，再添加新语义，共享同一事务。
- **v0.2 擦除线条**：`erase_to_ghost` 不是删像素，而是把 stroke 状态改为 `ghost`，保留重描/修订痕迹，并重新打开该区域假设。

### 10.2 底层统一

两者共享：

- 事务管理
- 约束求解与受影响区域计算
- 遮罩生成
- 局部 diffusion inpainting 接口
- VisualDescription 更新

**擦除不是把像素填回背景色，而是把已成立的假设重新打开**：节点状态回到 `placeholder` 或 `hypothesis`，等待后续求解。

---

## 11. Diffusion 局部渲染器集成

### 11.1 调用条件

- 叶节点需要写实纹理合成。
- 擦除后需要背景修复。
- 用户明确要求风格化局部内容。
- 矢量表示不足以表达目标语义。
- **v0.2**：墨迹扩散、纸面纹理、局部晕染；不决定全局线条结构。

### 11.2 输入

- 当前渲染图或区域底图
- 遮罩：来自 QuadNode 边界、Element 边界或用户指定区域
- 语义提示：`semantic_role + description + style`
- 约束：不得越界、不得遮挡指定元素
- **v0.2**：可传入 stroke 候选作为结构引导，但 diffusion 不拥有全局布局决策权

### 11.3 输出与回写

- 输出光栅层，绑定到目标 QuadNode/Element。
- 可选重新矢量化；若不可靠，保留为 `raster_layer`，并在 VisualDescription 中标记 `source="diffusion"`。
- 更新 `confidence`、`provenance`、`affected_regions`。
- 不自动替换全局结构；diffusion 不拥有全局布局决策权。
- **v0.2**：diffusion 生成的墨迹/纹理可作为 `raster_layer` 叠加，但不替代 Stroke 的语义与多义状态。

---

## 12. LLM 交互循环与示例

### 12.1 循环

```text
1. 读任务与当前 VisualDescription
2. 选择意图级操作
3. 执行事务，读 diff + affected_regions
4. 选择渲染模式查询
5. 读结构化描述，决定下一步
6. 需要时 freeze / branch / rollback
```

### 12.2 示例一：图表构图

```text
LLM: add_element(type="axes", role="main_plot",
                 anchor=center(canvas), size=0.7*canvas)
     -> tx_001, affected_regions=["q_root.center"]

LLM: add_element(type="bar_chart", role="data",
                 parent="main_plot", data=placeholder("待定"))
     -> tx_002, placeholder_id="ph_data"

LLM: render(mode="draft")
     -> VisualDescription:
        main_plot 在画布中心，占 70%；
        bar_chart 为未填充占位符；
        unresolved_children=1；
        约束状态 satisfied。

用户: 左边加个图例
LLM: add_element(type="legend", role="legend",
                 anchor=left_of("main_plot"), gap=12, size=fit_content)
     -> tx_003, 求解器将 main_plot 右移，
        affected_regions=["q_root.left", "q_root.center"]

LLM: render(mode="formal")
     -> 图像 + 描述：图例在左，main_plot 在右，间距 12，无重叠。
```

### 12.3 示例二：简单线条（v0.2）

用户：“画一个坐着的人，极简线条，不要画完。”

```text
固定画框 -> 根四叉树 -> 人体区域 placeholder
set_stroke_budget(region=人体, max_strokes=6)
gesture(role="axis", target=人体区域, economy=high, ambiguity=high)
  -> 候选 4 条轴线，LLM 选 2 条
render(line_only)
  -> 描述：一条线可读为背/手臂，未决多义=1，负空间足够，economy_remaining=4
suppress_detail(region=人体, target_stroke_count=6, keep=["axis", "contour"])
gesture(role="contour", closure=open, break=allowed, retrace=true)
render(ambiguity_overlay)
  -> 仍有 1 条线多义；LLM 选择保留，不 freeze
erase_to_ghost(某条细节线)
  -> 保留修订痕迹，重新打开假设
branch -> 比较“更松/更紧”两个方案
render(summary) -> 比较张力、多义、负空间
freeze(选定节点, reason="张力足够，保留多义")
```

### 12.4 探索模式（毕加索模式）

```text
set_mode("exploration")
branch(tx_003) -> branch_a
# 在 branch_a 中尝试另一布局，不自动合并
render(mode="summary")
# 比较分支，显式 freeze 选定方案
freeze("q_root.center", reason="accepted after comparison")
```

探索模式保留“是什么”与“还能是什么”的并存，不自动完成。

---

## 13. 事务、分支、回滚与 Provenance

- 每次操作原子提交，返回 `before/after version`。
- `rollback(tx_id)` 回到事务前状态。
- `branch` 支持并行方案比较。
- `diff` 返回元素级与区域级差异。
- `provenance` 记录 actor、时间、事务、理由、模型版本、工具调用、**v0.2 先验版本**。
- 导出时保留 `scene.json + transaction_log`，保证可复现与可审计。

---

## 14. 人机协作与工具层

- 用户与 LLM 操作同一 Scene；用户可直接编辑元素、约束或 Stroke。
- 工具层通过 MCP 或等价协议暴露原语。
- 只读约束、不可逆动作闸门：`freeze`、`delete`、`export` 需显式确认或策略授权。
- 多模型 failover：工具层可路由到不同 LLM，但 Scene 状态不变。
- 导出格式：`SVG`（结构导出）、`PNG`（渲染）、`scene.json`（完整状态）、`transaction_log.jsonl`（审计）。
- **v0.2**：Stroke Prior 可替换、可版本化；用户笔迹可作为先验来源。

---

## 15. 与现有系统差异

| 维度 | SVG | matplotlib | MATLAB 图形 | 本系统 |
|---|---|---|---|---|
| 权威表示 | 文档树 | 对象树+状态机 | 句柄对象 | 事务状态+约束集+语义四叉树+Stroke |
| 主要接口 | 坐标/属性 | 命令序列 | 句柄属性 | 意图+关系 |
| 空间计算 | 用户 | 库后处理 | 用户 | 约束求解器 |
| 线条表示 | 几何路径 | 几何路径 | 几何路径 | **v0.2** 几何+动作先验+多义+经济性+ghost |
| 渲染角色 | 终态 | 终态 | 终态 | 查询函数 |
| 视觉反馈 | 外部 | 外部 | 交互式 | 内建结构化描述 |
| 事务语义 | 无 | 无 | 无 | 有 |
| 不确定性 | 无 | 无 | 无 | 占位符/假设/多义候选 |
| 寻址 | ID/选择器 | 对象引用 | 句柄 | 语义+视觉双向 |
| 完成观 | 文件保存 | 图保存 | 图保存 | 显式 freeze，默认未完成 |
| 简化实现 | 无 | 无 | 无 | **v0.2** 预算+抑制+多义保留，不是低分辨率 |

---

## 16. 评估指标与测试

### 16.1 指标

- **结构正确性**：元素关系、层级、约束满足率。
- **LLM 错误率**：无效操作、约束冲突、坐标逃生舱滥用率。
- **迭代效率**：达到可接受构图所需事务数/渲染查询数。
- **可编辑性**：元素级修改成功率、diff 可读性。
- **可复现性**：同事务日志重放一致率。
- **渲染描述保真**：VisualDescription 与图像一致性抽检。
- **人机接力效率**：用户接管后修改成本。
- **未完成性可控**：未决节点数量与最终冻结率。
- **v0.2 线条经济性**：stroke 数/复杂度是否在预算内，抑制是否有效。
- **v0.2 多义保留率**：未决多义是否被合理保留或显式冻结，而非无意混淆。
- **v0.2 过程可见性**：ghost/重描/修订是否可按需显示与审计。
- **v0.2 观看者完成度**：留白/不闭合是否产生可读张力，而非信息不足。

### 16.2 测试集

- 图表类：柱状图、折线图、带图例/标注的复合图。
- 示意图类：流程图、架构图、教学图解。
- 绘画类：固定画框轮廓 → 局部细化 → 局部 diffusion。
- 编辑类：添加/擦除/替换/分支比较。
- **v0.2 线条类**：极简人物、开放轮廓、多义线条、ghost 重描、预算抑制。
- 回归集：固定提示与事务序列，比较版本差异。

---

## 17. 里程碑

| 阶段 | 内容 | 验收 |
|---|---|---|
| M0 | Scene + 事务 + 关系约束 + summary/draft 渲染 | 普通 LLM 可完成简单布局 |
| M1 | 语义四叉树 + 自适应分裂 + 双向寻址 | 支持粗层轮廓与局部细化 |
| M2 | 擦除/添加统一 + 局部 diffusion 回写 | 局部修复不破坏全局结构 |
| M3 | 分支/探索模式 + MCP 工具层 + 人机协作 | 可审计、可复现、可接管 |
| M4 | 评估集 + 回归测试 + 性能优化 | 连续无人值守链路稳定运行 |
| **M5（v0.2）** | Stroke 数据模型 + Prior 库 + 经济性预算 + 多义/ghost + line_only 渲染 | 极简线条任务可受控完成，过程可审计 |

---

## 18. 风险与开放问题

1. **约束求解复杂度**：需增量求解与冲突解释，避免全局重算。
2. **语义标签漂移**：LLM 可能滥用 role；需本体约束与置信度。
3. **VisualDescription 标准**：需定义稳定 schema，避免描述与图像不一致。
4. **diffusion 回写矢量化**：光栅层与矢量层混合时的编辑边界。
5. **四叉树过度分裂**：需合并策略与容量预算。
6. **LLM 上下文长度**：只返回 affected_regions 与未决节点，避免全量描述。
7. **“完成”策略**：探索模式可能长期不冻结；需任务级超时与人工闸门。
8. **安全与不可逆动作**：freeze/delete/export 需策略控制。
9. **v0.2 多义滥用**：LLM 可能用“多义”掩盖不确定；需置信度、预算与显式冻结机制。
10. **v0.2 先验依赖**：Stroke Prior 可能带入风格偏见；需可替换、可审计、可关闭。
11. **v0.2 经济性度量**：stroke 数量不等于视觉简洁；需结合张力、负空间、可读性评估。
12. **v0.2 ghost 膨胀**：重描/修订痕迹过多会污染场景；需图层可见性策略与清理/归档。

---

## 19. 结语

本系统把构图从“构造精确几何”转变为“声明意图与关系，由系统求解并查询渲染”。SVG 假设编写者已知最终画面，matplotlib 假设用户给数据、库管美学，MATLAB 假设交互探索者；本系统假设 LLM 是**逐步表达意图、需要即时视觉反馈、会犯错会回滚的推理者**。

渲染不再是思考的终点，而是思考的每一次呼吸。系统默认保留未完成性，显式冻结才关闭可能性；语义四叉树提供空间骨架，语义部分提供组织单位，Stroke 提供手势线条的可编辑、多义、经济性表达，diffusion 只做局部精修。由此，普通 LLM 也能在一个可审计、可回滚、可人机接力的构图系统中工作。

**v0.2 的核心补充**：简单线条不是“无思考”或“低分辨率”，而是**动作先验 + 经济性预算 + 抑制 + 多义保留 + 错误可见 + 观看者完成**。系统不替 LLM“随便画几笔”，而是让它在线条预算、多义候选、动作先验和未完成性的约束下，决定哪几笔值得存在。

---

**附：建议落盘文件**

```text
docs/design.md
schemas/scene.schema.json
schemas/stroke.schema.json
schemas/visual_description.schema.json
schemas/transaction.schema.json
examples/tx_sequence.jsonl
examples/stroke_sequence.jsonl
```
