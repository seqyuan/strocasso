//! 行为层契约测试骨架（ADR-0004：先写为 ignored，CI 绿、红测试可追踪）。
//! 每个测试引用 contracts.md 编号；实现落地即去 ignore。
//! 列出全部待实现契约：cargo test -p strocasso-kernel -- --ignored

#[test]
#[ignore = "A0: C-03 describe 降级未实现"]
fn c03_describe_degrades_without_render() {
    // describe 默认不触发 Render；Render 不可用 → not_computed；
    // Evidence 不可用 → not_measured；结构查询不被阻塞。
    todo!()
}

#[test]
#[ignore = "A2: C-04 freeze 内容键校验未实现"]
fn c04_freeze_validates_content_key() {
    // freeze 引用 report_id 时校验证据内容键仍匹配当前内容，
    // 否则要求重测或显式 override；旧证据标 stale_for_current_content。
    todo!()
}

#[test]
#[ignore = "A2: C-05 变更型 job 三分支未实现"]
fn c05_mutation_job_three_branches() {
    // pin base + 依赖闭包；(a) committed (b) reapply_on_new_head（重验约束，
    // 新冲突转 stale）(c) stale_rejected；不得静默提交。
    todo!()
}

#[test]
#[ignore = "A0: C-06 幂等重试语义未实现"]
fn c06_idempotent_retry_semantics() {
    // 同键同 ops 返原结果；同键异 ops/scene 拒绝 idempotency_key_reuse；
    // 异 base 同键返原结果 + current_head。
    todo!()
}

#[test]
#[ignore = "A2: C-07 证据写入不移动 head 未实现"]
fn c07_evidence_write_does_not_move_head() {
    // 证据写入前后 head 不变、并发 base 不失效、渲染缓存不失效。
    todo!()
}

#[test]
#[ignore = "A0: C-08 闸门生命周期未实现"]
fn c08_gate_lifecycle() {
    // 无 token → gate_required + request_id；审批状态机；token 单次 nonce；
    // agent 不得自签/修改策略；拒绝也审计。
    todo!()
}

#[test]
#[ignore = "A1a: C-11 图表 detached 未实现"]
fn c11_chart_detached_survives_regen() {
    // 再生成前检查约束引用；detached 保留约束幸存；
    // 被覆盖元素有外部约束 → placeholder/warning，不静默删除。
    todo!()
}

#[test]
#[ignore = "A0: C-12 declared-only freeze 禁止未实现"]
fn c12_declared_only_cannot_freeze() {
    // freeze 感知依据必须 measured/judged 或显式 override（审计）。
    todo!()
}

#[test]
#[ignore = "A0: C-13 stay 稳定性未实现"]
fn c13_edit_does_not_rearrange() {
    // 加图例不移动主图；未触碰元素位移=0；moved_by_solver 报告。
    todo!()
}

#[test]
#[ignore = "A0: C-14 错误契约未实现"]
fn c14_rejection_has_repair_options() {
    // 原子拒绝 + conflicts + explanation + repair_options；环检测。
    todo!()
}

#[test]
#[ignore = "A0: C-15 导入消毒未实现"]
fn c15_import_sanitize() {
    // 外部 scene.json 不可信数据处理。
    todo!()
}

#[test]
#[ignore = "A1b: C-16 手势合并未实现"]
fn c16_gesture_coalescing() {
    // 一次拖拽一个 commit；WS 预览非权威。
    todo!()
}

#[test]
#[ignore = "A0: C-17 缓存非权威未实现"]
fn c17_cache_not_authority() {
    // 删除全部缓存后从 commit DAG 重建一致。
    todo!()
}

#[test]
#[ignore = "A2: C-18 diffusion 回写内容层未实现"]
fn c18_diffusion_writeback_content_only() {
    // 回写只含 source/artifact_ref/provenance/affected_regions；
    // measured/confidence 入证据库。
    todo!()
}
