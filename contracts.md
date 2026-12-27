# Strocasso 契约不变量（contracts.md）

**版本**：v0.1（对应 design-v0.6 + 启动提示词 v0.1.0 的 v0.6.1 契约清理）  
**地位**：本文件是实现的最高验收依据。每条不变量有唯一编号；每个编号至少一个命名测试引用；类型系统能在编译期消灭的违反，优先类型化（见 `strocasso-types`）。  
**状态标记**：`[T]` 类型层已强制 · `[G]` 测试已绿 · `[R]` 测试已写待实现（ignored） · `[ ]` 未开始

---

## A. 内容与证据

### C-01 内容/证据分离 `[T][G]`
Stroke/Element 内容类型**不得含** `measured`/`confidence` 字段。测量与评审是 `EvidenceEntry`，存于内容寻址证据库，描述查询时 join。
- 强制：`strocasso-types` 内容结构无此字段（编译期）；schema 结构测试断言。
- 测试：`types::contract_types::c01_no_measured_in_content_schemas`

### C-02 四源不混写 `[T][G]`
一切度量带 `SourceTag::{computed, measured, judged, declared}`；`declared` 永远不得冒充 `measured`；描述中分区呈现。
- 强制：`SourceTag` 枚举；`VisualDescription.metric_sources` 逐字段标注。
- 测试：`c02_source_tag_roundtrip`

### C-07 测量不移动 head `[G]`
证据写入不产生内容 commit、不移动 head、不失效并发 base 与渲染缓存。证据写入 API 签名上不返回 CommitId。
- 测试：`kernel::contract_kernel::c07_evidence_write_does_not_move_head`（绿）；`kernel::c07_critique_does_not_move_head`（B0 critique 全路径，绿）

### C-04 证据内容哈希匹配 `[G]`
证据键 = hash(目标内容 + brush + 渲染上下文 + instrument + seed)。join 按**当前**内容哈希匹配；不匹配标 `stale_for_current_content`。`freeze` 引用 report_id 时校验内容键仍匹配，否则要求重测或显式 override。
- 类型辅助：`Stroke::content_fingerprint()`、`evidence_key()`。
- 测试：`c04_stroke_fingerprint_tracks_content`（类型层，绿）；`kernel::c04_freeze_validates_content_key`（绿）；`kernel::c04_critique_stale_after_content_change`（B0，绿）

### C-12 declared-only 不得 freeze `[G]`
freeze/accept 的感知依据必须是 `measured/judged` 报告或显式 override（入 provenance，可审计）。探索阶段 declared-only 合法。
- 测试：`kernel::c12_declared_only_cannot_freeze`（绿）；`kernel::c12_freeze_with_measured_critique`（B0 measured 证据支撑 freeze，绿）

### C-18 diffusion 回写只提交内容层 `[G]`
diffusion 回写提交：`source="diffusion"`、`artifact_ref`、`provenance`、`affected_regions`。`measured/confidence` 入证据库，不入内容。
- 测试：`kernel::c18_diffusion_writeback_content_only`（绿；StubDiffusion，真实 GPU worker 在 Track B sidecar）

---

## B. 描述与渲染

### C-03 describe 单源 + 降级 `[G]`
`describe` 由 Kernel 直接服务，默认不触发 Render；`solver_facts/layout_summary` 始终可用。`include_computed=true` 才触发 Render。Render 不可用 → computed 字段标 `not_computed`；Evidence 不可用 → 测量字段标 `not_measured`。**结构查询不得被渲染或证据阻塞。**
- 强制：依赖铁律 kernel ✗→ render（xtask dep-check）；`VisualDescription` 降级枚举。
- 测试：`kernel::c03_describe_degrades_without_render`（绿）

### C-17 权威边界 `[T][G]`
commit DAG 是内容权威；渲染缓存不是权威；证据库不是内容；Render 不产出 VisualDescription（只做光栅 + computed）。
- 强制：crate 依赖方向（dep-check）；缓存键含 scene_hash/mode/region/lod/seeds/versions。
- 测试：`xtask dep-check`（CI）；`kernel::c17_cache_not_authority`（绿）

---

## C. 事务与并发

### C-05 变更型 job 三分支 + 依赖闭包 `[G]`
suppress_detail/T3 生成/diffusion 回写必须 pin `base_commit` + **依赖闭包/影响区域**（不只目标区域）。完成时：
(a) base 仍是 head → `committed`；
(b) base 过期但闭包内容未变 → `reapply_on_new_head`（**不叫 rebase**），reapply 后**必须重新验证约束与 solver_facts**，引入新冲突则转 (c)；
(c) 闭包已变或重验冲突 → `stale_rejected`，产物入证据库，返回冲突 + 重跑选项。**不得静默提交。**
- 强制：`MutationValidation` 枚举（serde: committed / reapply_on_new_head / stale_rejected）；提交路径只接受前两者。
- 测试：`kernel::c05_mutation_job_three_branches`（绿）；`jobs::mutation_smoke`（stale 产物存档，绿）；REST `/mutations` 端点

### C-06 幂等键语义 `[T][G]`
幂等键绑定 `(actor, scene, ops_hash)` 三元组，构造即绑定。
- 同键同 ops → 返回原结果（含原 base/result）；
- 同键不同 ops 或不同 scene → 拒绝 `idempotency_key_reuse`；
- base 不同但键相同 → 返回原结果并附 `current_head`，客户端决定是否重规划。
- 强制：`IdempotencyKey` 三字段结构体。
- 测试：`c06_idempotency_key_binding`（类型层，绿）；`kernel::c06_idempotent_retry_semantics`（绿）

### C-13 稳定性（stay） `[G]`
已求解坐标自动生成弱 stay；anchor 提升 strong；编辑最小变更，未触碰元素位移 = 0；`solver_facts.moved_by_solver` 列出被动移动。
- 测试：`solver::c13_edit_does_not_rearrange` / `c13_weak_stay_holds_free_dof` / `c13_stability_proptest`（绿）；`kernel::c13_edit_does_not_rearrange`（绿）

### C-14 错误契约 `[G]`
失败原子拒绝 + `conflicts + explanation + repair_options`；引用环提交时检测拒绝；不自动降级 required。
- 测试：`solver::c14_conflict_atomic_rejection` / `c14_cycle_rejected`（绿）；`kernel::c14_rejection_has_repair_options`（绿）

### C-16 手势合并（A1b） `[G]`
UI 拖拽一次手势 = 一个 commit；拖拽期间预览非权威（WS 广播，不移动 head）；end 时乐观并发（base 过期 → StaleBase）。
- 测试：`kernel::c16_gesture_coalescing`（绿）；`rest::rest_smoke`（HTTP 手势 + WS 事件，绿）

---

## D. 闸门与安全

### C-08 闸门闭环 `[T][G]`
- agent 不得自签 token；token 由人工/策略签发。
- 审批状态机：`pending/approved/denied/expired/revoked`；拒绝也审计。
- token 单次 nonce、短 TTL、绑定 actor/op/target/scene/commit 范围；走 env/stdin 不走 argv。
- 策略预授权：版本化、可审计、显式开关；高风险 op（硬删除/export/adopt/override）默认人工审批；**agent 不得修改策略**。
- 强制：`ApprovalState` 枚举 + `can_transition_to` 穷尽转移。
- 测试：`c08_approval_state_machine`（类型层，绿）；`gate::c08_lifecycle_single_use_and_no_self_sign`（绿）；`kernel::c08_gate_lifecycle`（绿）

### C-09 单租户语义 `[T]`
单租户 ≠ 单用户：一个信任域，多客户端、多 scene、可能多用户。不做跨租户隔离机器；`scene_id` 命名空间与认证钩子保留扩展。多客户端靠乐观并发 + 幂等 + 闸门。
多写者（审稿 P11，#9 终态）：移除 flock，redb head 行级 CAS 乐观并发（expected 不匹配→retry-on-stale）；serve DB watcher 同步外部直写。**P11.1 修正**：redb 是单进程独占锁（非跨进程 MVCC），多写者靠短开短关 + open bounded retry 退避 + watcher mtime 闸门（未变不 open）。单写者过渡（v0.1.3 flock）已退役。
- 强制：架构约束（无 tenant 字段/隔离层）；README/设计文档声明。

### C-15 导入/导出消毒 `[G]`
外部 scene.json 导入视为不可信数据（描述/标注文本分隔处理）；SVG 导出剥离 script/外部引用/远程实体。
- 测试：`kernel::c15_import_sanitize`（绿）；`render::c15_svg_export_sanitize`（绿）；`cli::c15_export_svg_gate_and_sanitize`（闸门+消毒 e2e，绿）

---

## E. 确定性与重放

### C-10 canonical + pin + 重放三分 `[T][G][R]`
- `canonical_v1`：紧凑 JSON、键序固定（BTreeMap）、浮点定点 6 位小数、-0.0 规范化为 0、禁止 NaN/Inf；规则本身版本化。
- `pinned_versions` 含 `font_metrics` 与 `font_files` 哈希；求解器 epsilon/主元序规则版本化（`solver_rules_v1`）。
- 重放三分：computed 重算；measured 重算或按内容哈希取回；**judged/diffusion 工件只取回存档，永不重推导**。
- scene_hash 只覆盖内容投影（不含 head/branch/索引元数据/存储引用），避免循环。
- 测试：`c10_canonical_determinism`、`c10_replay_policy_judged_fetch`（类型层，绿）；`solver::c10_deterministic_replay`（绿）；跨平台 replay gate（CI，A0）。

---

## F. 图表与语义

### C-11 图表展开与 detached `[G]`
chart_spec 提交时展开为真实元素（`generated_from`）；再生成前检查约束引用；detached 元素保留其约束并幸存；被覆盖元素若有外部约束 → 转 placeholder 或 warning，**不静默删除**。
- 语义细则：直接操作（style/role/move/resize/anchor）标 detached；约束引用不算编辑，走外部约束→placeholder 路径。再生成跳过被幸存元素占用的 ID。
- 测试：`kernel::c11_chart_detached_survives_regen`（绿）；`a1a_composite_chart_layout` / `a1a_lod_collapses_chart_internals` / `a1a_addressing_roundtrip`（绿）

---

## 依赖铁律（xtask dep-check 强制）

```text
types ← solver / fonts / evidence / gate ← kernel ← jobs ← mcp ← cli
render ← types, fonts（独立）
kernel ✗→ render      （C-03/C-17）
render ✗→ kernel      （C-17）
agent  ✗→ kernel 内部 （A0.5 公平性：参考 agent 与外部 actor 同权）
mcp    ✗→ render      （经 kernel 的 RenderBackend trait）
types  ✗→ 任何内部 crate
```

## 测试索引

| 编号 | 类型/求解器层测试（绿） | 行为测试（待实现） | 里程碑 |
|---|---|---|---|
| C-01 | c01_no_measured_in_content_schemas | — | v0.6.1 |
| C-02 | c02_source_tag_roundtrip | — | v0.6.1 |
| C-03 | kernel::c03_describe_degrades_without_render | — | A0 ✅ |
| C-04 | c04_stroke_fingerprint_tracks_content / kernel::c04_freeze_validates_content_key / kernel::c04_critique_stale_after_content_change | — | A0/B0 ✅ |
| C-05 | kernel::c05_mutation_job_three_branches / jobs::mutation_smoke / kernel::c05_mutation_stale_via_transitive_closure / kernel::p4_dependency_closure_transitive | — | A2/P4 ✅ |
| C-06 | c06_idempotency_key_binding / kernel::c06_idempotent_retry_semantics | — | A0 ✅ |
| C-07 | kernel::c07_evidence_write_does_not_move_head / kernel::c07_critique_does_not_move_head | — | A0/B0 ✅ |
| C-08 | c08_approval_state_machine / gate::c08_lifecycle / kernel::c08_gate_lifecycle | — | A0 ✅ |
| C-09 | 架构约束 | — | 持续 |
| C-10 | c10_canonical_determinism / c10_replay_policy_judged_fetch / solver::c10_deterministic_replay / b0_judged_evidence_fetch_only_integration / kernel::b0_critique_replay_deterministic_and_judged_fetch / fonts::p3_inter_version_and_pin_match_manifest / kernel::p3_fit_content_metrics_v1_and_pin | 跨平台 replay gate | A0/B0/P3 ✅ |
| C-11 | kernel::c11_chart_detached_survives_regen / a1a_composite_chart_layout | — | A1a ✅ |
| C-12 | kernel::c12_declared_only_cannot_freeze / kernel::c12_freeze_with_measured_critique | — | A0/B0 ✅ |
| C-13 | solver::c13_* / kernel::c13_edit_does_not_rearrange | — | A0 ✅ |
| C-14 | solver::c14_* / solver::c14_iis_minimal_conflict_set / kernel::c14_rejection_has_repair_options | — | A0/P4 ✅ |
| C-15 | kernel::c15_import_sanitize / render::c15_svg_export_sanitize / cli::c15_export_svg_gate_and_sanitize | — | A0/P4 ✅ |
| C-16 | kernel::c16_gesture_coalescing / rest::rest_smoke | — | A1b ✅ |
| C-17 | dep-check / kernel::c17_cache_not_authority / kernel::c17_snapshot_head_hygiene | — | A0 ✅ |
| C-18 | kernel::c18_diffusion_writeback_content_only | — | A2 ✅ |
