# 形态 A：最小闭环部署

**用途**：A0/A0.5 验证与日常单用户开发。单二进制，进程可合、边界不可合（ADR-0003）。

## 组件

```text
strocasso serve        = Kernel + MCP stdio + Gate stub + Renderer（进程内）
strocasso serve-http   = Kernel + REST/WS + 画布 + JobManager + Gate stub
strocasso <one-shot>   = Kernel 进程内直操（init/apply/describe/render/gate）
```

不需要：Canvas 之外的 UI、Critic、diffusion、多租户、独立数据库（redb 嵌入式足够）。

## 部署步骤

```bash
# 1. 工具链（大盘，避开 home 1G 配额）
source /annogene/data2/bioinfo/PMO/yuanzan/project/comm/commander_test/bin/env.sh

# 2. 构建
cd strocasso && cargo build --release -p strocasso-cli

# 3. 初始化状态目录（MCP serve 首次访问新目录也会自动 init；init 可显式指定 --id/--canvas）
target/release/strocasso --store ./mystore init

# 3b. 自检（安装脚本末尾建议执行；失败给出可区分 reason，exit 1）
target/release/strocasso --store ./mystore selfcheck
#   ok=false 时 reason ∈ store_uninitialized / store_not_writable /
#   mcp_init_failed / tools_mismatch / scene_info_failed

# 4a. agent 接入（MCP stdio）——客户端配置示例（command 用绝对路径）：
#   { "mcpServers": { "strocasso": {
#       "command": "/path/to/strocasso",
#       "args": ["--store", "/path/to/mystore", "serve"] } } }
# 注意：多数宿主（如 WorkBuddy）只写 mcp.json 不会热加载，需在连接器管理里
# 点「信任/启用」并新开会话；验收：会话里能列出 6 工具（apply_ops/query/branch_op/
# freeze/export/scene_info）。宿主不可用时用官方镜像：strocasso call <tool> --json '<args>'。
# 多场景：工具参数带 store:"/other/dir" 即可切/建新场景，无需改 mcp.json 或重启服务。
target/release/strocasso --store ./mystore serve

# 4b. 人机同编（REST/WS + 画布）
target/release/strocasso --store ./mystore serve-http --port 8080
#   浏览器 http://127.0.0.1:8080/  → 拖拽 = 一次手势 = 一个 commit
```

## 并发与一致性

- 乐观并发：apply 携带 base_commit；过期 → `base_commit_stale` + `changes_since_base`（retry-on-stale，非 rebase）。
- 幂等：`--idempotent` / MCP `idempotent:true` → 键 (actor, scene, ops_hash)；响应丢失重试安全。
- 手势：预览非权威（WS 广播），end 单 commit（C-16）。
- 持久化：meta.redb（head 行级 CAS + commits/meta 表，ACID 事务）+ 每 commit 快照文件 + gate.json；重启后 stay 基准从持久化上次解重建。存量 state.json 自动迁移。

## 闸门（本地 stub）

高风险 op（hard_delete/export/adopt/override）→ `gate_required + request_id` →
`strocasso gate approve --request ...`（人工）→ token 经 env/stdin 注入 ops → 单次使用。
策略预授权（GatePolicy）默认关闭；启用须版本化 + 显式 allow_high_risk（C-08）。

## A0.5 实验运行

```bash
cd eval/harness
python3 run.py --condition scripted     # 无需 LLM，验证 harness（30/30）
python3 run.py --condition T1 --k 1     # 需 LLM 端点（pi models.json alibailian，或 STROCASSO_LLM_* env）
python3 compare.py                      # 判定
```

## 升级到形态 B

拆服务 = trait 实现换 RPC（RenderBackend/DiffusionWorker/EvidenceStore/Gate 已在契约层定义）；
引入 rusqlite head CAS + 内容寻址对象存储 + Critic Service（Track B B0）。领域代码零改动。
