# strocasso CLI

形态 A 组合根（ADR-0003）。状态目录默认 `.strocasso`（`state.json` + `gate.json` + `evidence/`，原子写）。

```bash
source ../bin/env.sh          # 工具链（大盘安装，避开 home 配额）
cargo build -p strocasso-cli  # → target/debug/strocasso
```

## 命令

| 命令 | 说明 |
|---|---|
| `strocasso [--store DIR] init [--id s_001]` | 初始化空场景（画布 1200×800） |
| `strocasso apply --ops FILE [--base CM] [--actor A] [--intent T] [--idempotent] [--preview] [--dry-run]` | 事务；ops 为 JSON 数组文件；成功打印 TxResult（`--preview` 附 preview_png_base64），失败打印结构化错误（exit 1）。`--dry-run` 只校验+求解不提交（不移动 head，不转发）。**遇 store_locked 自动转发运行中的 serve-http**（审稿 P5.5） |
| `strocasso describe [--lod relations\|regions\|full] [--include-computed]` | 结构化描述（Kernel 单源，C-03） |
| `strocasso render [--mode formal\|draft\|line_only\|underdrawing\|debug] --out FILE.png` | headless 渲染 |
| `strocasso critique TARGET [--loop inner\|outer] [--questions Q1,Q2] [--seed N] [--roles R1,R2]` | B0 Critic 测量（C-07：不提交、不移动 head、state.json 不重写；证据落 `evidence/`） |
| `strocasso info` | head/branch/mode/layers/economy/dod |
| `strocasso gate requests` | 待审批请求 |
| `strocasso gate approve --request REQ_ID` | 人工签发 token（打印 JSON；**走 env/stdin 传递，不落 argv**，C-08） |
| `strocasso serve` | MCP stdio 服务（agent 接入；store 目录不存在时自动 init） |
| `strocasso serve-http [--port 8080]` | REST/WS + 画布（`http://127.0.0.1:8080/`） |
| `strocasso call <tool> --json '<args>'` | **官方降级客户端**：直接调用 MCP 工具（apply_ops/query/branch_op/freeze/export/scene_info），复用同一套处理器与参数；`--json -` 或缺省读 stdin，`@file` 读文件；宿主未加载 MCP 时用它，不必自写 JSON-RPC |
| `strocasso selfcheck` | 自检：store 可读/可写 → MCP 装配 → 6 工具 + 2 资源 → scene_info 可读；失败给出可区分 `reason`（`store_uninitialized` / `store_not_writable` / `mcp_init_failed` / `tools_mismatch` / `scene_info_failed`），exit 1 |

## 示例

```bash
S=.strocasso
strocasso --store $S init
echo '[{"op":"add_element","id":"el_main","role":"main_plot","type":"shape",
        "size":{"w":"70%canvas.w","h":"70%canvas.h"},"at":{"x":180,"y":120}},
       {"op":"anchor","id":"el_main"}]' > main.json
strocasso --store $S apply --ops main.json --actor llm_actor
strocasso --store $S describe --lod relations
strocasso --store $S render --mode formal --out out.png
```

## 遇锁转发（审稿 P5.5；P11 多写者后降为 dormant fallback）

> **审稿 P11**：多写者切换后 flock 已移除，CLI 直写 redb（head CAS），不再触发 StoreLocked/转发。
> 本节机制保留为兼容 fallback；正常路径是 CLI 直写 + serve DB watcher 同步画布。

单写者不变量保留（C-09）：写者是常驻 `serve-http`，CLI 退化为薄客户端。
`serve-http` 启动时写 `store/endpoint.json`（url + pid）；CLI 的
apply/describe/render/info/critique/gate 遇 `store_locked` 时读 endpoint、
GET /scene_info 验活后转发 REST（render 经 job 轮询落盘）。无服务或 endpoint
失效 → 落回 `store_locked` 结构化错误。于是「画布开着」与「agent 用 CLI」不再二选一。

```bash
strocasso --store $S serve-http --port 8080 &   # 写者常驻，画布实时成像
strocasso --store $S apply --ops step1.json --preview   # 遇锁自动转发，回显画面
strocasso --store $S render --out step1.png             # 同样转发
```

## 小步作画回路（设计目的）

核心回路 = 小步提交 → 看见 → 评价 → 修正。接口把它变成阻力最小路径：

1. 每次 8–20 个 op 一小步提交（MCP `apply_ops` 缺省 `preview:true` 回显画面）。
2. 看画面：MCP `query{kind:render}` 或 `preview_png_base64`；结构推理用 `describe`（笔触含 bbox/color/width/closed/n_ctrl/z）。
3. 评价：`critique`（内环）/ `request_critique`（外环 job）。
4. 修正后再提交。画布逐 commit 实时成像（draft→formal），人看着长出来。

笔触隐藏规则与示例见 **api/cookbook.md**。

实时流（审稿 P7）：`GET /events/sse` 推送 `stroke_delta`（向量差）+ `render_ready`（渲染就绪即推图，
取代 poll）；agent 开一条 SSE 连接即可看着画布长，人画 agent 即时可见。画布客户端增量渲染新笔触。

## B0 Critic 仪器（ADR-0006）

缺省 `StubCritic`（确定性占位，仪器串含 stub）。真实仪器走 Python sidecar：

```bash
export STROCASSO_CRITIC=sidecar
export STROCASSO_SIDECAR_PYTHON=../bin/venv-b0/bin/python   # 大盘 venv
export HF_HOME=../bin/cache/hf                              # home 零写入
strocasso critique st_012 --seed 7                          # 内环 CLIP（measured）
strocasso critique st_012 --loop outer --questions "闭合完整?"  # 外环 VLM（judged）
```

外环凭据运行时读 pi `models.json`（alibailian/qwen4-max，`enable_thinking:false`）。
校准报告：`eval/results/b0_report.md`（艺术线条 vs QuickDraw 域差）。

## 官方降级客户端（`call`）与自检

```bash
# 宿主（WorkBuddy/Claude Desktop 等）未加载 MCP 时的官方替代路径：同一套处理器
strocasso --store $S call scene_info --json '{}'
strocasso --store $S call apply_ops --json '{"actor":"cli","preview":false,"ops":[...]}'

# 多场景：store 作为参数（新目录自动 init，不必另起服务/覆盖原画）
strocasso --store $S call apply_ops --json '{"store":"/tmp/pelican2","actor":"cli","ops":[...]}'

# 安装/部署后自检（可区分失败原因；安装脚本末尾建议执行）
strocasso --store $S selfcheck
```

## 退出码与错误

- 0：成功（stdout 为 JSON）。
- 1：拒绝/错误（stdout 为结构化 JSON：`error` + `repair_options` / `gate_required` + `request_id` / `base_commit_stale` + `changes_since_base`）。

## 闸门流（C-08）

```bash
strocasso apply --ops hard_delete.json        # → gate_required + request_id
strocasso gate approve --request req_0001     # 人工 → {"token":"tk_000002"}
export GATE_TOKEN=tk_000002                   # env 传递
# ops 内 gate_token 字段从 env 注入（调用方责任）；token 单次使用
```
