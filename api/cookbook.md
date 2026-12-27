# Strocasso 作画 Cookbook

面向 agent 的笔触作画指南。A0 的 `add_stroke` 是中性逃生舱（B1 换 `propose_strokes`），
但足以画完整幅画。本文把此前只能从源码凑出的隐藏规则写明，并给出小步回路示例。

## 隐藏规则（务必先读）

1. **bezier 控制点 = 1 + 3k**：`geometry.type:"bezier"` 时，首点为起点，其后每 3 点一段
   cubic（c1,c2,end）。**多余的非 3 倍数尾点被静默画成直线**——要么凑齐 1+3k，要么用
   `polyline`。圆/椭圆/矩形别手写 cubic，用 `add_primitive`（`kind: circle|ellipse|rect`；
   圆/椭圆四段 kappa 近似，矩形四段直线 cubic；`rx`/`ry`：椭圆半径 / 矩形半宽半高）；
   `rot`（度，屏幕坐标**顺时针为正**）可旋转椭圆与矩形——倾斜椭圆不必再手算控制点；
   `add_primitive` 支持 `z`/`parent`/`layer`（审稿 P6.5），与 `add_stroke` 同权分层，不再沉底。
   事后改形状用 `set_primitive {id, center?, r?|rx?+ry?, rot?}`（detached 后仅 z 可改）。
2. **闭合即填充**：`geometry.closure:"closed"` 的路径先填后描。填充色由 `style.fill` 决定
   （见下）；开放路径只描边。
3. **fill 与描边色分离**（审稿 P5.1）：`style.color` 恒为描边色；`style.fill`：
   - 缺省（不写）= 闭合时沿用 `color` 填充（旧行为）；
   - `"none"` = 只描边不填充（轮廓线）；
   - `"#RRGGBB"` = 独立填充色。
   **轮廓技法不再需要画两层**：一条闭合 stroke 设 `fill` + 粗 `width` 即得「填充+描边」。
   纯管道（脖子/腿）用开放 polyline + `cap:"round"`。
4. **绘制顺序 = (z, id)**（审稿 P5.1）：`z` 大者后画（覆盖）；同 z 按 id 字典序。
   控制前后遮挡用 `z`，**不要靠 id 命名排序**。元素与笔触各自按 (z,id)；笔触整体画在元素之上。
5. **px 坐标要声明**：`control_points` 默认归一化 [0,1]。像素坐标须带
   `coordinate_space:"px"`（op 层换算为归一化存储，C-10）。域校验出血容忍 ±0.5；
   把 px 当归一化提交会被拒绝并提示改用 px。
6. **线帽/连接**：`style.cap: butt|round|square`（缺省 butt）、`style.join: miter|round|bevel`
   （缺省 miter）。圆头管道用 `cap:"round"`。
7. **颜色白名单**：仅 `#RRGGBB`（C-15）；非法值渲染兜底灰、op 层拒绝。
8. **未知字段一律拒绝**（`deny_unknown_fields`）：op、`stroke`、`style`、`geometry` 里拼错/
   多写的字段直接结构化拒绝（`op schema: unknown field ...`），不会静默成功。

## 样式与语义字段

```jsonc
{"op":"add_stroke","coordinate_space":"px","stroke":{
  "id":"body",
  "geometry":{"type":"bezier","control_points":[/* 1+3k 个 [x,y] */],"closure":"closed"},
  "style":{"color":"#141414","width":3,"fill":"#ffffff","cap":"round","join":"round"},
  "z":10,
  "parent":"el_pelican",                       // 可选：挂到元素
  "semantic_candidates":[{"role":"body","plausibility":0.9}]  // 可选：声明语义候选
}}
```

`describe`（lod=regions/full）现返回每条笔触的 `bbox_norm/color/width/fill/closed/n_ctrl/z/parent/layer`
（审稿 P5.2）——不看图也能推理结构。`set_stroke_style` 部分更新：缺省字段不动，
`fill/cap/join` 传 `null` 重置为旧行为。

## 编辑与修整：删笔触 / 改层级 / 回滚

画错一层不必整组重画：

```jsonc
// 删笔触（引用它的约束一并清理，记入 diff.removed）
{"op":"remove_stroke","id":"p010_neck_white"}
// 改绘制层级（stroke 或 element 皆可；不改几何、不触发 detached）
{"op":"set_z","id":"p010_neck_white","z":25}
```

- 绘制顺序 = `(z, id)`：`z` 大者后画。z 相同时按 id 字典序——`..._10` 会排到 `..._2`
  前面，**别靠 id 命名排序，用 `set_z`**。
- `set_stroke_style` 不含 `z`（只改 color/width/fill/cap/join）；写进去会被未知字段校验拒绝。
- 回滚：`branch_op {"branch_op":"rollback","commit":"cm_0004"}` 的语义是**撤销 cm_0004**
  （head := cm_0004.parent）。想回到 cm_0004 的画面，传**它之后**的那个 commit。
- 撤销/重做简写：`{"branch_op":"undo_last"}`（可带 `steps:N`）撤销最近 N 个 commit；
  `{"branch_op":"redo"}` 重放最近一次 rollback/undo_last（redo 栈随 store 持久化，新提交清空）。
- 失败原子拒绝（C-14）：任何 op 出错整个事务丢弃，不会留下半改状态。

## 小步回路（推荐做法）

不要写完整个文件一次提交。每次 8–20 op 一小步，提交后看画面再继续：

```bash
S=.strocasso
strocasso --store $S init --canvas 1000x1000
strocasso --store $S serve-http --port 8080 &        # 画布实时成像，人看着长出来

# 第 1 步：身体 + 头（闭合填充，一条搞定轮廓）
cat > step1.json <<'JSON'
[{"op":"add_stroke","coordinate_space":"px","stroke":{"id":"p010_body","z":10,
   "geometry":{"type":"bezier","closure":"closed","control_points":[
     [500,300],[650,300],[700,450],[650,600],[500,650],[350,600],[300,450],[350,300],[500,300]]},
   "style":{"color":"#141414","width":4,"fill":"#ffffff"}}}]
JSON
strocasso --store $S apply --ops step1.json --preview   # 回显画面；遇锁自动转发

# 第 2 步：轮子（图元，别手写圆）
cat > step2.json <<'JSON'
[{"op":"add_primitive","id":"p020_wheel_rear","kind":"circle","coordinate_space":"px",
   "center":[300,800],"r":90,"z":5,"style":{"color":"#141414","width":5,"fill":"none"}},
 {"op":"add_primitive","id":"p021_wheel_front","kind":"circle","coordinate_space":"px",
   "center":[700,800],"r":90,"z":5,"style":{"color":"#141414","width":5,"fill":"none"}}]
JSON
strocasso --store $S apply --ops step2.json --preview

# 看结构 / 评价 / 修正
strocasso --store $S describe --lod full
strocasso --store $S critique p010_body --loop inner
```

MCP 等价：`apply_ops{ops, preview:true}` → 读 `preview_png_base64` → `query{kind:render}` →
`query{kind:critique}` → 下一步。画布经 WS 逐 commit 成像，无需重启服务。

- **先干跑**：`apply_ops{ops, dry_run:true}`（CLI `apply --dry-run`）只执行+求解并返回
  `diff/solver_facts/warnings/hints`，不提交、不移动 head；拒绝契约与提交路径完全一致。
- **预览瘦身**：整帧 base64 很贵时，`preview_max_px:200` 取缩略图，或 `preview_path:"/tmp/p.png"`
  （`query{kind:"render", params:{path, max_px}}` 同理）落盘只回路径不回 base64。
- **多场景 / 换图**：所有工具接受可选 `store` 参数（目录路径）。缺省用服务 `--store`；
  目录不存在或为空 → 自动 init 新场景（scene_id 取目录名）；不必另起服务、不会覆盖原画。

## 约束：让构图可操控（审稿 P6.1）

stroke 以**刚性平移自由度**接入求解器。锚点（`center`/`first`/`last`/`tl`/`tr`/`bl`/`br`）
= 基准位置 + 平移。用声明代替手算坐标：

```jsonc
// 轮心 = 后叉端点：先锚定参考 stroke（fork），再让 wheel 附上去
{"op":"anchor","id":"fork"}
{"op":"set_constraint","id":"c_attach","subject":"wheel","type":"coincide",
 "object":"fork","params":{"subject_anchor":"center","object_anchor":"last"},"priority":"required"}
```

- `coincide`：subject_anchor + (dx,dy) = object_anchor。subject/object 可为元素或 stroke。
- stroke subject 亦支持 `relative_to`/`absolute`(x/y)/`align_left`/`align_top`（bbox 平移）。
- 表达式可引用锚点：`"dx": "fork.last_x - wheel.center_x"`、`"x": "el_a.center_x"`。
- **锚定参考**：`anchor` 对 stroke 提升平移 stay 为 strong（固定参考）；未锚定者弱 stay。
  两个自由 stroke 间的 required coincide 会按 stay 强度分配位移——锚定你要固定的那个。
- 平移不改变 economy（弧长/曲率/控制点数不变）；未触碰 stroke 不动（C-13）。
- `describe` 返回每条 stroke 的 `constraint_status`；`solver_facts.moved_by_solver` 含被动移动 stroke。

## 回放（审稿 P6.4）

commit 序列就是手稿。REST `GET /commits` 返回历史；`POST /render {commit}` 渲染任意历史 commit。
画布侧栏有**回放时间轴**滑块：拖动逐 commit 重绘，「回到最新」恢复实时成像。

## 实时流：人机共视（审稿 P7）

agent 不再一次次拉整帧——订阅事件流，看着画布长：

- **SSE 通道**：`GET /events/sse`（长连接 HTTP，harness 无关）。推送总线全部事件：
  - `stroke_delta`：携带真实几何/样式（added/updated/removed）——客户端增量渲染，无需整帧光栅。
  - `render_ready`：服务端 draft 渲染就绪即推 png_base64（图像主动推送，取代 poll）。
  - `committed` / 手势 / job 状态。
- **画布**：消费 `render_ready` 直显（去 poll）+ `stroke_delta` 客户端增量画新笔触（canvas2D，
  bezier/polyline、fill/描边、(z,id) 排序）——逐笔「长出来」。WS `/events` 仍供浏览器。
- **agent 用法**：开一条 SSE 连接watch 实时帧；按需仍用 `describe`（含 control_points/样式）/
  `query{render}`。人画 agent 即时可见，反之亦然。

```bash
curl -N http://127.0.0.1:8080/events/sse   # 实时事件流（stroke_delta / render_ready / committed）
```

### 渐进帧（审稿 P8.1）

单 commit 内也「看着它长」：reactor 逐批绘制 stroke，推 `render_progress`（drawn/total 部分帧），
末了 `render_ready` 整帧。12 笔 → 12 帧逐笔出现。max_frames 节流编码成本。

### CRDT 并发合并（审稿 P8.2）

多客户端并发编辑的收敛层（`strocasso-crdt`，Loro）：各 peer 持本地 LoroDoc，编辑产生 update，
互导后确定性收敛（不同 stroke 都保留；同 stroke LWW 裁决）。无状态合并服务：

```bash
# 多 peer 快照（base64）→ 收敛 stroke 集
curl -X POST http://127.0.0.1:8080/crdt/merge -H 'Content-Type: application/json' \
  -d '{"updates":["<peer_a_snapshot_b64>","<peer_b_snapshot_b64>"]}'
```

**权威边界（C-17）**：CRDT 是合并引擎，不是内容权威。收敛结果经 `apply_ops` 提交，
commit DAG 仍唯一权威。把 CRDT 提升为权威写路径（替代 flock 单写者，#9 终态）需 ADR 决策。

### 流式扩散（审稿 P9，Track B）

局部精修的去噪流：`POST /diffuse {target, prompt, seed}` 起 job，逐 step 推 `diffusion_progress`
（step/total + png_base64），终态 C-18 内容层回写（source=diffusion 的 RasterLayer，measured 不入内容）。

```bash
curl -X POST http://127.0.0.1:8080/diffuse -H 'Content-Type: application/json' \
  -d '{"target":"el_a","prompt":"...","seed":7}'   # → job_id；SSE 看 diffusion_progress 帧
```

后端（env gated，同 B0 critic 范式）：
- 缺省 `StubDiffusion`（确定性进度步，无光栅）。
- `STROCASSO_DIFFUSION=sidecar` → Python `sidecar/diffusion.py`（stub_stream_v1 纯 stdlib 渐进帧）。
- `STROCASSO_DIFFUSION=real` → diffusers LCM/SDXL-Turbo img2img，callback 逐 step 解码 latent 推帧
  （StreamDiffusion 式）。需 GPU/模型 + base_image_ref；`STROCASSO_DIFFUSION_MODEL`/`_STEPS` 可调。

## 常见陷阱

- 想画圆却手写 4 个控制点 → 用 `add_primitive`。
- 轮廓画两层（黑粗+彩细）→ 现在一条 `fill`+`width` 即可，ops 减半。
- 靠 id 命名控制遮挡 → 用 `z`；事后改层级 → `set_z`（不用重画/回滚）。
- 写错一层的白色覆盖 → `remove_stroke` 删掉它，再补新笔触（不必整组重画）。
- 拼错字段名以为生效了？不会：未知字段直接拒绝（`deny_unknown_fields`）。
- 一次提交上百 op 才看画面 → 小步提交，每步回显。
- px 坐标忘带 `coordinate_space:"px"` → 被域校验拒绝（按提示重提）。
- 手算坐标对齐部件 → 用 `coincide`/`relative_to` 约束 + 锚定参考 stroke。
- 两个自由 stroke 间 coincide 发现各动一半 → 锚定你要固定的参考 stroke。