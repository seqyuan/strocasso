//! Cassowary 式增量布局求解器（C-13 稳定性 / C-14 错误契约）。
//!
//! solver_rules_v1（确定性规则，版本化）：
//! - 变量创建按元素 ID 升序，属性序 x/y/w/h。
//! - 约束应用/诊断迭代按约束 ID 升序。
//! - stay 约束 = edit variable + suggest 当前值；默认 WEAK，anchor 提升 STRONG。
//! - 满足容差 SATISFACTION_EPS=1e-6；位移检测 MOVE_EPS=1e-9。
//! - Rust 无 fast-math：同插入序 → 同 IEEE754 运算序 → 同解。
//!
//! no_overlap / must_not_occlude 非线性（析取），A0 为解后几何检查，报告 violated，
//! 不作为求解器约束（v2 考虑分区求解）。

use crate::expr::{parse_expr, Affine, Attr, ParseCtx, StrokeGeom, StrokeTrans, VarRef};
use crate::SolveError;
use cassowary::strength::{MEDIUM, REQUIRED, STRONG, WEAK};
use cassowary::{
    AddConstraintError, Constraint as CassConstraint, Expression, RelationalOperator,
    Solver as CassSolver, Term, Variable,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use strocasso_types::{
    Canvas, Constraint, ConstraintId, ConstraintStatus, Element, ElementId, Priority, Stroke,
    StrokeId,
};

pub const SOLVER_RULES: &str = "solver_rules_v1";
pub const SATISFACTION_EPS: f64 = 1e-6;
pub const MOVE_EPS: f64 = 1e-9;

pub use strocasso_types::Rect;

#[derive(Debug, Clone)]
pub struct SolveOutcome {
    pub values: BTreeMap<ElementId, Rect>,
    /// 本次求解相对上次的位移（kernel 过滤 touched 后得 moved_by_solver）。
    pub changed: Vec<(ElementId, Attr)>,
    /// 无任何非 stay 约束引用的变量（"el_id.attr"）。
    pub underdetermined: Vec<String>,
    pub statuses: BTreeMap<ConstraintId, ConstraintStatus>,
    pub violated: Vec<ConstraintId>,
    /// 审稿 P6.1：stroke 刚性平移增量（px）。kernel 回写控制点；几何已含先前位移，
    /// 每次求解从 0 起算 → 未触碰 stroke 不动（C-13）。
    pub stroke_translations: BTreeMap<StrokeId, [f64; 2]>,
    pub stroke_changed: Vec<StrokeId>,
}

#[derive(Clone, Copy)]
struct ElemVars {
    x: Variable,
    y: Variable,
    w: Variable,
    h: Variable,
}

impl ElemVars {
    fn new() -> Self {
        Self {
            x: Variable::new(),
            y: Variable::new(),
            w: Variable::new(),
            h: Variable::new(),
        }
    }
    fn get(&self, a: Attr) -> Variable {
        match a {
            Attr::X => self.x,
            Attr::Y => self.y,
            Attr::W => self.w,
            Attr::H => self.h,
        }
    }
    fn all(&self) -> [(Attr, Variable); 4] {
        [
            (Attr::X, self.x),
            (Attr::Y, self.y),
            (Attr::W, self.w),
            (Attr::H, self.h),
        ]
    }
}

struct LinearItem {
    handle: CassConstraint,
    affine: Affine,
    op: RelationalOperator,
}

/// 审稿 P6.1：stroke 平移变量（tx,ty）。锚点 = 基准 + 平移。
#[derive(Clone, Copy)]
struct StrokeVars {
    tx: Variable,
    ty: Variable,
}

impl StrokeVars {
    fn new() -> Self {
        Self {
            tx: Variable::new(),
            ty: Variable::new(),
        }
    }
}

enum CheckKind {
    NoOverlap,
    MustNotOcclude,
}

struct Check {
    kind: CheckKind,
    ids: Vec<ElementId>,
}

struct Registered {
    kind: String,
    priority: Priority,
    items: Vec<LinearItem>,
    checks: Vec<Check>,
    defines: Vec<VarRef>,
    refs: BTreeSet<VarRef>,
}

struct Compiled {
    items: Vec<(Affine, RelationalOperator)>,
    checks: Vec<Check>,
    defines: Vec<VarRef>,
    refs: BTreeSet<VarRef>,
}

pub struct LayoutSolver {
    solver: CassSolver,
    canvas: Canvas,
    vars: BTreeMap<ElementId, ElemVars>,
    registered: BTreeMap<ConstraintId, Registered>,
    anchors: BTreeSet<ElementId>,
    last: BTreeMap<ElementId, Rect>,
    /// 审稿 P6.1：stroke 平移变量/几何基准/锚定/上次平移。
    stroke_vars: BTreeMap<StrokeId, StrokeVars>,
    stroke_base: BTreeMap<StrokeId, StrokeGeom>,
    stroke_anchors: BTreeSet<StrokeId>,
    last_stroke: BTreeMap<StrokeId, [f64; 2]>,
}

fn strength(p: Priority) -> f64 {
    match p {
        Priority::Required => REQUIRED,
        Priority::Strong => STRONG,
        Priority::Medium => MEDIUM,
        Priority::Weak => WEAK,
    }
}

impl LayoutSolver {
    pub fn new(canvas: Canvas) -> Self {
        Self {
            solver: CassSolver::new(),
            canvas,
            vars: BTreeMap::new(),
            registered: BTreeMap::new(),
            anchors: BTreeSet::new(),
            last: BTreeMap::new(),
            stroke_vars: BTreeMap::new(),
            stroke_base: BTreeMap::new(),
            stroke_anchors: BTreeSet::new(),
            last_stroke: BTreeMap::new(),
        }
    }

    pub fn canvas(&self) -> &Canvas {
        &self.canvas
    }

    /// kernel 集成：重建求解器后，约束应用前，将上次解注入为 stay 目标（跨事务稳定性）。
    pub fn seed_values(&mut self, id: &ElementId, rect: &Rect) -> Result<(), SolveError> {
        let vs = self
            .vars
            .get(id)
            .ok_or_else(|| SolveError::UnknownReference {
                reference: id.to_string(),
            })?;
        for (a, v) in vs.all() {
            self.solver
                .suggest_value(v, rect.get(a))
                .map_err(|e| SolveError::Internal(format!("{e:?}")))?;
        }
        // 位移基准同步为注入值：重建求解器后 changed 只反映本次真实移动。
        self.last.insert(id.clone(), *rect);
        Ok(())
    }

    fn stay_strength(&self, id: &ElementId) -> f64 {
        if self.anchors.contains(id) {
            STRONG
        } else {
            WEAK
        }
    }

    fn resolve(&self, r: &VarRef) -> Result<f64, SolveError> {
        match r {
            VarRef::CanvasW => Ok(self.canvas.w),
            VarRef::CanvasH => Ok(self.canvas.h),
            VarRef::Elem(id, a) => self.last.get(id).map(|rect| rect.get(*a)).ok_or_else(|| {
                SolveError::UnknownReference {
                    reference: r.label(),
                }
            }),
            VarRef::Stroke(id, a) => self
                .last_stroke
                .get(id)
                .map(|t| match a {
                    StrokeTrans::Tx => t[0],
                    StrokeTrans::Ty => t[1],
                })
                .ok_or_else(|| SolveError::UnknownReference {
                    reference: r.label(),
                }),
        }
    }

    fn eval(&self, a: &Affine) -> Result<f64, SolveError> {
        let mut v = a.constant;
        for (r, c) in &a.terms {
            v += c * self.resolve(r)?;
        }
        Ok(v)
    }

    fn to_expression(&self, a: &Affine) -> Result<Expression, SolveError> {
        let mut terms = Vec::new();
        let mut constant = a.constant;
        for (r, c) in &a.terms {
            match r {
                VarRef::CanvasW => constant += c * self.canvas.w,
                VarRef::CanvasH => constant += c * self.canvas.h,
                VarRef::Elem(id, attr) => {
                    let v = self
                        .vars
                        .get(id)
                        .ok_or_else(|| SolveError::UnknownReference {
                            reference: r.label(),
                        })?
                        .get(*attr);
                    terms.push(Term {
                        variable: v,
                        coefficient: *c,
                    });
                }
                VarRef::Stroke(id, a) => {
                    let vs =
                        self.stroke_vars
                            .get(id)
                            .ok_or_else(|| SolveError::UnknownReference {
                                reference: r.label(),
                            })?;
                    let v = match a {
                        StrokeTrans::Tx => vs.tx,
                        StrokeTrans::Ty => vs.ty,
                    };
                    terms.push(Term {
                        variable: v,
                        coefficient: *c,
                    });
                }
            }
        }
        Ok(Expression::new(terms, constant))
    }

    /// 同步元素集合：新元素建变量+弱 stay；删除元素清理。约束须先由 kernel 移除。
    pub fn sync_elements(
        &mut self,
        elements: &BTreeMap<ElementId, Element>,
    ) -> Result<(), SolveError> {
        // 悬空引用检查（原子：先检查后变更）。
        for reg in self.registered.values() {
            for r in &reg.refs {
                if let VarRef::Elem(id, _) = r {
                    if !elements.contains_key(id) {
                        return Err(SolveError::UnknownReference {
                            reference: r.label(),
                        });
                    }
                }
            }
        }
        let removed: Vec<ElementId> = self
            .vars
            .keys()
            .filter(|id| !elements.contains_key(*id))
            .cloned()
            .collect();
        for id in removed {
            if let Some(vs) = self.vars.remove(&id) {
                for (_, v) in vs.all() {
                    if self.solver.has_edit_variable(&v) {
                        let _ = self.solver.remove_edit_variable(v);
                    }
                }
            }
            self.last.remove(&id);
            self.anchors.remove(&id);
        }
        for id in elements.keys() {
            if !self.vars.contains_key(id) {
                let vs = ElemVars::new();
                for (_, v) in vs.all() {
                    self.solver
                        .add_edit_variable(v, WEAK)
                        .map_err(|e| SolveError::Internal(format!("{e:?}")))?;
                    self.solver
                        .suggest_value(v, 0.0)
                        .map_err(|e| SolveError::Internal(format!("{e:?}")))?;
                }
                self.vars.insert(id.clone(), vs);
                self.last.insert(id.clone(), Rect::default());
            }
        }
        Ok(())
    }

    /// 审稿 P6.1：同步 stroke 集合。每个 stroke 建平移变量 (tx,ty) + 弱 stay（suggest 0）；
    /// 几何基准（bbox + 锚点 px）从当前几何计算。平移是每次求解增量，几何已含先前位移。
    pub fn sync_strokes(&mut self, strokes: &BTreeMap<StrokeId, Stroke>) -> Result<(), SolveError> {
        for reg in self.registered.values() {
            for r in &reg.refs {
                if let VarRef::Stroke(id, _) = r {
                    if !strokes.contains_key(id) {
                        return Err(SolveError::UnknownReference {
                            reference: r.label(),
                        });
                    }
                }
            }
        }
        let removed: Vec<StrokeId> = self
            .stroke_vars
            .keys()
            .filter(|id| !strokes.contains_key(*id))
            .cloned()
            .collect();
        for id in removed {
            if let Some(vs) = self.stroke_vars.remove(&id) {
                for v in [vs.tx, vs.ty] {
                    if self.solver.has_edit_variable(&v) {
                        let _ = self.solver.remove_edit_variable(v);
                    }
                }
            }
            self.stroke_base.remove(&id);
            self.last_stroke.remove(&id);
            self.stroke_anchors.remove(&id);
        }
        for (id, st) in strokes {
            let mut anchors = BTreeMap::new();
            for name in ["center", "first", "last", "tl", "tr", "bl", "br"] {
                if let Some(p) = st.anchor_px(name, &self.canvas) {
                    anchors.insert(name.to_string(), p);
                }
            }
            let geom = StrokeGeom {
                bbox: st.bbox_px(&self.canvas),
                anchors,
            };
            self.stroke_base.insert(id.clone(), geom);
            if !self.stroke_vars.contains_key(id) {
                let vs = StrokeVars::new();
                let s = self.stroke_stay_strength(id);
                for v in [vs.tx, vs.ty] {
                    self.solver
                        .add_edit_variable(v, s)
                        .map_err(|e| SolveError::Internal(format!("{e:?}")))?;
                    self.solver
                        .suggest_value(v, 0.0)
                        .map_err(|e| SolveError::Internal(format!("{e:?}")))?;
                }
                self.stroke_vars.insert(id.clone(), vs);
                self.last_stroke.insert(id.clone(), [0.0, 0.0]);
            }
        }
        Ok(())
    }

    fn stroke_stay_strength(&self, id: &StrokeId) -> f64 {
        if self.stroke_anchors.contains(id) {
            STRONG
        } else {
            WEAK
        }
    }

    /// 审稿 P6.1：stroke 锚定（提升平移 stay 为 strong，抵抗被动移动）。
    pub fn set_anchor_stroke(&mut self, id: &StrokeId, anchored: bool) -> Result<(), SolveError> {
        if !self.stroke_vars.contains_key(id) {
            return Err(SolveError::UnknownReference {
                reference: id.to_string(),
            });
        }
        if anchored {
            self.stroke_anchors.insert(id.clone());
        } else {
            self.stroke_anchors.remove(id);
        }
        let s = self.stroke_stay_strength(id);
        let vs = self.stroke_vars[id];
        for v in [vs.tx, vs.ty] {
            let cur = self.solver.get_value(v);
            if self.solver.has_edit_variable(&v) {
                let _ = self.solver.remove_edit_variable(v);
            }
            self.solver
                .add_edit_variable(v, s)
                .map_err(|e| SolveError::Internal(format!("{e:?}")))?;
            self.solver
                .suggest_value(v, cur)
                .map_err(|e| SolveError::Internal(format!("{e:?}")))?;
        }
        Ok(())
    }

    pub fn set_anchor(&mut self, id: &ElementId, anchored: bool) -> Result<(), SolveError> {
        if !self.vars.contains_key(id) {
            return Err(SolveError::UnknownReference {
                reference: id.to_string(),
            });
        }
        if anchored {
            self.anchors.insert(id.clone());
        } else {
            self.anchors.remove(id);
        }
        let s = self.stay_strength(id);
        let vs = self.vars[id];
        for (_, v) in vs.all() {
            let cur = self.solver.get_value(v);
            if self.solver.has_edit_variable(&v) {
                let _ = self.solver.remove_edit_variable(v);
            }
            self.solver
                .add_edit_variable(v, s)
                .map_err(|e| SolveError::Internal(format!("{e:?}")))?;
            self.solver
                .suggest_value(v, cur)
                .map_err(|e| SolveError::Internal(format!("{e:?}")))?;
        }
        Ok(())
    }

    /// 原子设置约束：编译 → 环检测 → 替换/添加；required 冲突 → 诊断，状态不变（C-14）。
    pub fn set_constraint(
        &mut self,
        c: &Constraint,
        elements: &BTreeMap<ElementId, Element>,
    ) -> Result<(), SolveError> {
        let compiled = self.compile(c, elements)?;
        // 环检测（假设集合 = 现有 - 同 ID + 新）。
        if let Some(path) = self.find_cycle(Some((&c.id, &compiled))) {
            return Err(SolveError::Cycle { path });
        }
        let old = self.registered.remove(&c.id);
        if let Some(o) = &old {
            for item in &o.items {
                let _ = self.solver.remove_constraint(&item.handle);
            }
        }
        let mut added: Vec<LinearItem> = Vec::new();
        for (affine, op) in &compiled.items {
            let expr = self.to_expression(affine)?;
            let handle = CassConstraint::new(expr, *op, strength(c.priority));
            match self.solver.add_constraint(handle.clone()) {
                Ok(()) => added.push(LinearItem {
                    handle,
                    affine: affine.clone(),
                    op: *op,
                }),
                Err(AddConstraintError::UnsatisfiableConstraint) => {
                    // 回滚本批 + 恢复旧约束 → 状态不变。
                    for item in &added {
                        let _ = self.solver.remove_constraint(&item.handle);
                    }
                    if let Some(o) = &old {
                        for item in &o.items {
                            let _ = self.solver.add_constraint(item.handle.clone());
                        }
                        self.registered.insert(c.id.clone(), clone_registered(o));
                    }
                    let (conflicts, repair_options) = self.diagnose(c, &compiled, elements);
                    return Err(SolveError::Conflict {
                        conflicts,
                        explanation: format!(
                            "required constraint '{}' ({}) is unsatisfiable with existing required constraints",
                            c.id, c.kind
                        ),
                        repair_options,
                    });
                }
                Err(e) => {
                    for item in &added {
                        let _ = self.solver.remove_constraint(&item.handle);
                    }
                    if let Some(o) = &old {
                        for item in &o.items {
                            let _ = self.solver.add_constraint(item.handle.clone());
                        }
                        self.registered.insert(c.id.clone(), clone_registered(o));
                    }
                    return Err(SolveError::Internal(format!("{e:?}")));
                }
            }
        }
        let refs = compiled
            .items
            .iter()
            .flat_map(|(a, _)| a.terms.keys().cloned())
            .collect::<BTreeSet<VarRef>>();
        self.registered.insert(
            c.id.clone(),
            Registered {
                kind: c.kind.clone(),
                priority: c.priority,
                items: added,
                checks: compiled.checks,
                defines: compiled.defines,
                refs,
            },
        );
        Ok(())
    }

    pub fn remove_constraint(&mut self, id: &ConstraintId) -> Result<(), SolveError> {
        if let Some(reg) = self.registered.remove(id) {
            for item in &reg.items {
                let _ = self.solver.remove_constraint(&item.handle);
            }
        }
        Ok(())
    }

    /// IIS 冲突诊断 v2（删除过滤）：不可约不可行子集——移除任一成员即可行，
    /// 冗余成员剔除。确定性序：新约束在前，现有 required 按 ID 升序。
    /// O(n²) 求解器操作（n = required 数）；场景规模可接受。开_questions #3 关闭。
    fn diagnose(
        &mut self,
        new: &Constraint,
        compiled: &Compiled,
        _elements: &BTreeMap<ElementId, Element>,
    ) -> (Vec<ConstraintId>, Vec<Value>) {
        let mut candidates: Vec<(ConstraintId, Vec<CassConstraint>)> = Vec::new();
        let new_handles: Vec<CassConstraint> = compiled
            .items
            .iter()
            .filter_map(|(affine, op)| {
                self.to_expression(affine)
                    .ok()
                    .map(|e| CassConstraint::new(e, *op, strength(new.priority)))
            })
            .collect();
        candidates.push((new.id.clone(), new_handles));
        for (id, reg) in &self.registered {
            if reg.priority == Priority::Required {
                candidates.push((
                    id.clone(),
                    reg.items.iter().map(|i| i.handle.clone()).collect(),
                ));
            }
        }
        let all_handles: Vec<CassConstraint> = candidates
            .iter()
            .skip(1)
            .flat_map(|(_, hs)| hs.clone())
            .collect();
        // 可行性试验：移除全部 required → 加入子集 → 恢复。
        // 软约束留在求解器中（不可能造成 required 不可行）。
        let feasible =
            |solver: &mut CassSolver, subset: &[(ConstraintId, Vec<CassConstraint>)]| -> bool {
                for h in &all_handles {
                    let _ = solver.remove_constraint(h);
                }
                let mut added: Vec<CassConstraint> = Vec::new();
                let mut ok = true;
                'outer: for (_, hs) in subset {
                    for h in hs {
                        match solver.add_constraint(h.clone()) {
                            Ok(()) => added.push(h.clone()),
                            Err(_) => {
                                ok = false;
                                break 'outer;
                            }
                        }
                    }
                }
                for h in &added {
                    let _ = solver.remove_constraint(h);
                }
                for h in &all_handles {
                    let _ = solver.add_constraint(h.clone());
                }
                ok
            };
        // 删除过滤：若去掉某成员后仍不可行，该成员冗余。
        let mut iis = candidates.clone();
        for (id, _) in &candidates {
            if !iis.iter().any(|(i, _)| i == id) {
                continue;
            }
            let trial: Vec<_> = iis.iter().filter(|(i, _)| i != id).cloned().collect();
            if !feasible(&mut self.solver, &trial) {
                iis = trial;
            }
        }
        let members: Vec<ConstraintId> = iis.into_iter().map(|(id, _)| id).collect();
        let mut repairs = vec![json!({
            "op": "set_constraint",
            "params": {"id": new.id, "priority": "strong"},
            "hint": "降低新约束优先级，让 required 先满足"
        })];
        for m in members.iter().skip(1) {
            repairs.push(json!({
                "op": "remove_constraint",
                "params": {"id": m},
                "hint": "移除冲突的现有 required 约束（IIS 成员）"
            }));
        }
        (members, repairs)
    }

    /// 引用图环检测：defines → refs 边，DFS。
    fn find_cycle(&self, extra: Option<(&ConstraintId, &Compiled)>) -> Option<Vec<String>> {
        let mut adj: BTreeMap<VarRef, BTreeSet<VarRef>> = BTreeMap::new();
        for (id, reg) in &self.registered {
            if let Some((eid, _)) = extra {
                if id == eid {
                    continue;
                }
            }
            let defs: BTreeSet<&VarRef> = reg.defines.iter().collect();
            for d in &reg.defines {
                adj.entry(d.clone()).or_default().extend(
                    reg.refs
                        .iter()
                        .filter(|r| *r != d && !defs.contains(r))
                        .cloned(),
                );
            }
        }
        if let Some((_, c)) = extra {
            let defs: BTreeSet<&VarRef> = c.defines.iter().collect();
            for d in &c.defines {
                adj.entry(d.clone()).or_default().extend(
                    c.refs
                        .iter()
                        .filter(|r| *r != d && !defs.contains(r))
                        .cloned(),
                );
            }
        }
        // 画布是常量，无出边。
        adj.remove(&VarRef::CanvasW);
        adj.remove(&VarRef::CanvasH);

        let mut state: BTreeMap<VarRef, u8> = BTreeMap::new(); // 0 unvisited, 1 in-stack, 2 done
        let mut stack: Vec<VarRef> = Vec::new();
        fn dfs(
            n: &VarRef,
            adj: &BTreeMap<VarRef, BTreeSet<VarRef>>,
            state: &mut BTreeMap<VarRef, u8>,
            stack: &mut Vec<VarRef>,
        ) -> Option<Vec<String>> {
            state.insert(n.clone(), 1);
            stack.push(n.clone());
            if let Some(ns) = adj.get(n) {
                for m in ns {
                    match state.get(m).copied().unwrap_or(0) {
                        1 => {
                            let mut path: Vec<String> = stack.iter().map(|v| v.label()).collect();
                            path.push(m.label());
                            return Some(path);
                        }
                        0 => {
                            if let Some(p) = dfs(m, adj, state, stack) {
                                return Some(p);
                            }
                        }
                        _ => {}
                    }
                }
            }
            stack.pop();
            state.insert(n.clone(), 2);
            None
        }
        let nodes: Vec<VarRef> = adj.keys().cloned().collect();
        for n in nodes {
            if state.get(&n).copied().unwrap_or(0) == 0 {
                if let Some(p) = dfs(&n, &adj, &mut state, &mut stack) {
                    return Some(p);
                }
            }
        }
        None
    }

    /// 读取当前解；计算位移/欠约束/约束状态。
    pub fn solve(&mut self) -> Result<SolveOutcome, SolveError> {
        // 确保 stay 存在（sync_elements 已建；防御性补齐）。
        for (id, vs) in &self.vars {
            let s = self.stay_strength(id);
            for (_, v) in vs.all() {
                if !self.solver.has_edit_variable(&v) {
                    self.solver
                        .add_edit_variable(v, s)
                        .map_err(|e| SolveError::Internal(format!("{e:?}")))?;
                }
            }
        }
        let mut values = BTreeMap::new();
        let mut changed = Vec::new();
        for (id, vs) in &self.vars {
            let rect = Rect {
                x: self.solver.get_value(vs.x),
                y: self.solver.get_value(vs.y),
                w: self.solver.get_value(vs.w),
                h: self.solver.get_value(vs.h),
            };
            if let Some(old) = self.last.get(id) {
                for a in [Attr::X, Attr::Y, Attr::W, Attr::H] {
                    if (rect.get(a) - old.get(a)).abs() > MOVE_EPS {
                        changed.push((id.clone(), a));
                    }
                }
            }
            values.insert(id.clone(), rect);
        }
        self.last = values.clone();
        // solve 后更新 stay 目标为当前值：下次编辑的最小变更基准是本次解。
        for (id, vs) in &self.vars {
            let rect = &self.last[id];
            for (a, v) in vs.all() {
                self.solver
                    .suggest_value(v, rect.get(a))
                    .map_err(|e| SolveError::Internal(format!("{e:?}")))?;
            }
        }

        // 审稿 P6.1：stroke 平移增量（px）。几何已含先前位移，每次从 0 起算（C-13）。
        let mut stroke_translations = BTreeMap::new();
        let mut stroke_changed = Vec::new();
        for (id, vs) in &self.stroke_vars {
            let t = [self.solver.get_value(vs.tx), self.solver.get_value(vs.ty)];
            if let Some(old) = self.last_stroke.get(id) {
                if (t[0] - old[0]).abs() > MOVE_EPS || (t[1] - old[1]).abs() > MOVE_EPS {
                    stroke_changed.push(id.clone());
                }
            }
            stroke_translations.insert(id.clone(), t);
        }
        self.last_stroke = stroke_translations.clone();

        let constrained: BTreeSet<VarRef> = self
            .registered
            .values()
            .flat_map(|r| r.refs.iter().cloned())
            .collect();
        let mut underdetermined = Vec::new();
        for (id, vs) in &self.vars {
            for (a, _) in vs.all() {
                if !constrained.contains(&VarRef::Elem(id.clone(), a)) {
                    underdetermined.push(format!("{id}.{}", a.as_str()));
                }
            }
        }

        let mut statuses = BTreeMap::new();
        let mut violated = Vec::new();
        for (id, reg) in &self.registered {
            let mut ok = true;
            for item in &reg.items {
                let v = self.eval(&item.affine)?;
                let sat = match item.op {
                    RelationalOperator::Equal => v.abs() <= SATISFACTION_EPS,
                    RelationalOperator::LessOrEqual => v <= SATISFACTION_EPS,
                    RelationalOperator::GreaterOrEqual => v >= -SATISFACTION_EPS,
                };
                if !sat {
                    ok = false;
                    break;
                }
            }
            if ok {
                for check in &reg.checks {
                    if !self.eval_check(check, &values) {
                        ok = false;
                        break;
                    }
                }
            }
            let st = if ok {
                ConstraintStatus::Satisfied
            } else {
                ConstraintStatus::Violated
            };
            if !ok {
                violated.push(id.clone());
            }
            statuses.insert(id.clone(), st);
        }
        Ok(SolveOutcome {
            values,
            changed,
            underdetermined,
            statuses,
            violated,
            stroke_translations,
            stroke_changed,
        })
    }

    fn eval_check(&self, check: &Check, values: &BTreeMap<ElementId, Rect>) -> bool {
        let rects: Vec<&Rect> = check.ids.iter().filter_map(|id| values.get(id)).collect();
        match check.kind {
            CheckKind::NoOverlap => {
                for i in 0..rects.len() {
                    for j in (i + 1)..rects.len() {
                        if rects[i].overlaps(rects[j]) {
                            return false;
                        }
                    }
                }
                true
            }
            CheckKind::MustNotOcclude => {
                if rects.len() == 2 {
                    !rects[0].overlaps(rects[1])
                } else {
                    true
                }
            }
        }
    }

    pub fn values(&self) -> &BTreeMap<ElementId, Rect> {
        &self.last
    }

    // ---- 约束编译 ----

    fn compile(
        &self,
        c: &Constraint,
        elements: &BTreeMap<ElementId, Element>,
    ) -> Result<Compiled, SolveError> {
        let subject = ElementId::from(c.subject.clone());
        let ctx = ParseCtx {
            canvas: &self.canvas,
            subject: &subject,
            elements,
            strokes: &self.stroke_base,
        };
        // 审稿 P6.1：coincide（点重合）支持元素/stroke 混合 subject/object。
        if c.kind == "coincide" {
            return self.compile_coincide(c, &ctx);
        }
        // 审稿 P6.1：stroke subject（bbox 刚性平移）。
        let sid = StrokeId::from(c.subject.clone());
        if self.stroke_vars.contains_key(&sid) {
            return self.compile_stroke_subject(c, &sid, &ctx);
        }
        if !self.vars.contains_key(&subject) {
            return Err(SolveError::UnknownReference {
                reference: c.subject.clone(),
            });
        }
        let mut items: Vec<(Affine, RelationalOperator)> = Vec::new();
        let mut checks = Vec::new();
        let mut defines: Vec<VarRef> = Vec::new();
        let sx = VarRef::Elem(subject.clone(), Attr::X);
        let sy = VarRef::Elem(subject.clone(), Attr::Y);
        let sw = VarRef::Elem(subject.clone(), Attr::W);
        let sh = VarRef::Elem(subject.clone(), Attr::H);

        let obj = |kind: &str| -> Result<ElementId, SolveError> {
            c.object
                .clone()
                .map(ElementId::from)
                .ok_or_else(|| SolveError::Unsupported {
                    kind: kind.into(),
                    hint: "requires object".into(),
                })
        };
        let gap = c.params.get("gap").and_then(Value::as_f64).unwrap_or(0.0);
        let eq = RelationalOperator::Equal;

        match c.kind.as_str() {
            "left_of" | "right_of" | "above" | "below" => {
                let o = obj(&c.kind)?;
                let (a, d) = match c.kind.as_str() {
                    "left_of" => {
                        let mut a = Affine::single(sx.clone(), 1.0);
                        a.terms.insert(sw.clone(), 1.0);
                        a.terms.insert(VarRef::Elem(o.clone(), Attr::X), -1.0);
                        a.constant = gap;
                        (a, vec![sx.clone()])
                    }
                    "right_of" => {
                        let mut a = Affine::single(sx.clone(), 1.0);
                        a.terms.insert(VarRef::Elem(o.clone(), Attr::X), -1.0);
                        a.terms.insert(VarRef::Elem(o.clone(), Attr::W), -1.0);
                        a.constant = -gap;
                        (a, vec![sx.clone()])
                    }
                    "above" => {
                        let mut a = Affine::single(sy.clone(), 1.0);
                        a.terms.insert(sh.clone(), 1.0);
                        a.terms.insert(VarRef::Elem(o.clone(), Attr::Y), -1.0);
                        a.constant = gap;
                        (a, vec![sy.clone()])
                    }
                    _ => {
                        let mut a = Affine::single(sy.clone(), 1.0);
                        a.terms.insert(VarRef::Elem(o.clone(), Attr::Y), -1.0);
                        a.terms.insert(VarRef::Elem(o.clone(), Attr::H), -1.0);
                        a.constant = -gap;
                        (a, vec![sy.clone()])
                    }
                };
                items.push((a.clone(), eq));
                let align = c.params.get("align").and_then(Value::as_str);
                match (c.kind.as_str(), align) {
                    ("left_of" | "right_of", Some("top")) => {
                        let mut b = Affine::single(sy.clone(), 1.0);
                        b.terms.insert(VarRef::Elem(o.clone(), Attr::Y), -1.0);
                        items.push((b, eq));
                        defines.push(sy.clone());
                    }
                    ("above" | "below", Some("left")) => {
                        let mut b = Affine::single(sx.clone(), 1.0);
                        b.terms.insert(VarRef::Elem(o.clone(), Attr::X), -1.0);
                        items.push((b, eq));
                        defines.push(sx.clone());
                    }
                    _ => {}
                }
                defines.extend(d);
            }
            "align_top" | "align_left" => {
                let o = obj(&c.kind)?;
                let (s, oa) = if c.kind == "align_top" {
                    (sy.clone(), Attr::Y)
                } else {
                    (sx.clone(), Attr::X)
                };
                let mut a = Affine::single(s.clone(), 1.0);
                a.terms.insert(VarRef::Elem(o, oa), -1.0);
                items.push((a, eq));
                defines.push(s);
            }
            "center_in" => {
                let o = obj(&c.kind)?;
                for (s, oa, os) in [(&sx, Attr::X, Attr::W), (&sy, Attr::Y, Attr::H)] {
                    let mut a = Affine::single(s.clone(), 1.0);
                    a.terms.insert(VarRef::Elem(subject.clone(), os), 0.5);
                    a.terms.insert(VarRef::Elem(o.clone(), oa), -1.0);
                    a.terms.insert(VarRef::Elem(o.clone(), os), -0.5);
                    items.push((a, eq));
                }
                defines.extend([sx.clone(), sy.clone()]);
            }
            "fill" => {
                let o = c
                    .object
                    .clone()
                    .map(ElementId::from)
                    .or_else(|| elements.get(&subject).and_then(|e| e.parent.clone()))
                    .ok_or_else(|| SolveError::Unsupported {
                        kind: "fill".into(),
                        hint: "requires object or parent".into(),
                    })?;
                let p = c
                    .params
                    .get("padding")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                for (s, oa, k) in [
                    (&sx, Attr::X, p),
                    (&sy, Attr::Y, p),
                    (&sw, Attr::W, -2.0 * p),
                    (&sh, Attr::H, -2.0 * p),
                ] {
                    let mut a = Affine::single(s.clone(), 1.0);
                    a.terms.insert(VarRef::Elem(o.clone(), oa), -1.0);
                    a.constant = -k;
                    items.push((a, eq));
                }
                defines.extend([sx.clone(), sy.clone(), sw.clone(), sh.clone()]);
            }
            "relative_to" => {
                let o = obj(&c.kind)?;
                let dx = self
                    .param_affine(&c.params, "dx", &ctx)?
                    .unwrap_or(Affine::constant(0.0));
                let dy = self
                    .param_affine(&c.params, "dy", &ctx)?
                    .unwrap_or(Affine::constant(0.0));
                let mut ax = Affine::single(sx.clone(), 1.0);
                ax.terms.insert(VarRef::Elem(o.clone(), Attr::X), -1.0);
                ax.add(&dx, -1.0);
                let mut ay = Affine::single(sy.clone(), 1.0);
                ay.terms.insert(VarRef::Elem(o.clone(), Attr::Y), -1.0);
                ay.add(&dy, -1.0);
                items.push((ax, eq));
                items.push((ay, eq));
                defines.extend([sx.clone(), sy.clone()]);
            }
            "absolute" | "size" | "fit_content" => {
                let keys: &[(&str, VarRef)] = if c.kind == "size" || c.kind == "fit_content" {
                    &[("w", sw.clone()), ("h", sh.clone())]
                } else {
                    &[
                        ("x", sx.clone()),
                        ("y", sy.clone()),
                        ("w", sw.clone()),
                        ("h", sh.clone()),
                    ]
                };
                if c.kind == "fit_content"
                    && c.params.get("w").is_none()
                    && c.params.get("h").is_none()
                {
                    return Err(SolveError::Unsupported {
                        kind: "fit_content".into(),
                        hint: "kernel must resolve fit_content via font metrics before solve"
                            .into(),
                    });
                }
                for (key, var) in keys {
                    if let Some(rhs) = self.param_affine(&c.params, key, &ctx)? {
                        let mut a = Affine::single(var.clone(), 1.0);
                        a.add(&rhs, -1.0);
                        items.push((a, eq));
                        defines.push(var.clone());
                    }
                }
            }
            "no_overlap" | "must_not_occlude" => {
                let mut ids = vec![subject.clone()];
                if let Some(o) = &c.object {
                    ids.push(ElementId::from(o.clone()));
                }
                if let Some(arr) = c.params.get("ids").and_then(Value::as_array) {
                    for v in arr {
                        if let Some(s) = v.as_str() {
                            ids.push(ElementId::from(s));
                        }
                    }
                }
                checks.push(Check {
                    kind: if c.kind == "no_overlap" {
                        CheckKind::NoOverlap
                    } else {
                        CheckKind::MustNotOcclude
                    },
                    ids,
                });
            }
            other => {
                return Err(SolveError::Unsupported {
                    kind: other.into(),
                    hint: "unknown constraint kind".into(),
                });
            }
        }
        let refs = items
            .iter()
            .flat_map(|(a, _)| a.terms.keys().cloned())
            .collect();
        Ok(Compiled {
            items,
            checks,
            defines,
            refs,
        })
    }

    /// 审稿 P6.1：点锚点 → 仿射式 (x,y)。stroke = 基准 + 平移；元素 = rect 变量组合。
    fn point_affine(&self, id: &str, anchor: &str) -> Result<(Affine, Affine), SolveError> {
        let sid = StrokeId::from(id);
        if let Some(g) = self.stroke_base.get(&sid) {
            let p = g
                .anchors
                .get(anchor)
                .ok_or_else(|| SolveError::Unsupported {
                    kind: "coincide".into(),
                    hint: format!("unknown stroke anchor '{anchor}'"),
                })?;
            let mut ax = Affine::single(VarRef::Stroke(sid.clone(), StrokeTrans::Tx), 1.0);
            ax.constant = p[0];
            let mut ay = Affine::single(VarRef::Stroke(sid.clone(), StrokeTrans::Ty), 1.0);
            ay.constant = p[1];
            return Ok((ax, ay));
        }
        let eid = ElementId::from(id);
        if !self.vars.contains_key(&eid) {
            return Err(SolveError::UnknownReference {
                reference: id.to_string(),
            });
        }
        let x = VarRef::Elem(eid.clone(), Attr::X);
        let y = VarRef::Elem(eid.clone(), Attr::Y);
        let w = VarRef::Elem(eid.clone(), Attr::W);
        let h = VarRef::Elem(eid.clone(), Attr::H);
        let (mut ax, mut ay) = (Affine::default(), Affine::default());
        match anchor {
            "center" | "first" | "last" => {
                ax.terms.insert(x, 1.0);
                ax.terms.insert(w, 0.5);
                ay.terms.insert(y, 1.0);
                ay.terms.insert(h, 0.5);
            }
            "tl" => {
                ax.terms.insert(x, 1.0);
                ay.terms.insert(y, 1.0);
            }
            "tr" => {
                ax.terms.insert(x, 1.0);
                ax.terms.insert(w, 1.0);
                ay.terms.insert(y, 1.0);
            }
            "bl" => {
                ax.terms.insert(x, 1.0);
                ay.terms.insert(y, 1.0);
                ay.terms.insert(h, 1.0);
            }
            "br" => {
                ax.terms.insert(x, 1.0);
                ax.terms.insert(w, 1.0);
                ay.terms.insert(y, 1.0);
                ay.terms.insert(h, 1.0);
            }
            _ => {
                return Err(SolveError::Unsupported {
                    kind: "coincide".into(),
                    hint: format!("unknown anchor '{anchor}'"),
                })
            }
        }
        Ok((ax, ay))
    }

    /// 审稿 P6.1：subject 自由度（stroke 平移 / 元素 x,y）——环检测 defines 边。
    fn subject_dof(&self, id: &str) -> Vec<VarRef> {
        let sid = StrokeId::from(id);
        if self.stroke_vars.contains_key(&sid) {
            return vec![
                VarRef::Stroke(sid.clone(), StrokeTrans::Tx),
                VarRef::Stroke(sid, StrokeTrans::Ty),
            ];
        }
        let eid = ElementId::from(id);
        if self.vars.contains_key(&eid) {
            return vec![
                VarRef::Elem(eid.clone(), Attr::X),
                VarRef::Elem(eid, Attr::Y),
            ];
        }
        vec![]
    }

    /// 审稿 P6.1：coincide——subject_anchor + (dx,dy) = object_anchor。元素/stroke 混合。
    /// 「轮心=后叉端点」= coincide(subject=wheel, subject_anchor=center, object=fork, object_anchor=last)。
    fn compile_coincide(&self, c: &Constraint, ctx: &ParseCtx<'_>) -> Result<Compiled, SolveError> {
        let sa = c
            .params
            .get("subject_anchor")
            .and_then(Value::as_str)
            .unwrap_or("center");
        let oa = c
            .params
            .get("object_anchor")
            .and_then(Value::as_str)
            .unwrap_or("center");
        let obj = c.object.clone().ok_or_else(|| SolveError::Unsupported {
            kind: "coincide".into(),
            hint: "requires object".into(),
        })?;
        let (sx, sy) = self.point_affine(&c.subject, sa)?;
        let (ox, oy) = self.point_affine(&obj, oa)?;
        let dx = self
            .param_affine(&c.params, "dx", ctx)?
            .unwrap_or(Affine::constant(0.0));
        let dy = self
            .param_affine(&c.params, "dy", ctx)?
            .unwrap_or(Affine::constant(0.0));
        let mut ax = sx;
        ax.add(&ox, -1.0);
        ax.add(&dx, 1.0);
        let mut ay = sy;
        ay.add(&oy, -1.0);
        ay.add(&dy, 1.0);
        let items = vec![
            (ax, RelationalOperator::Equal),
            (ay, RelationalOperator::Equal),
        ];
        let defines = self.subject_dof(&c.subject);
        let refs = items
            .iter()
            .flat_map(|(a, _)| a.terms.keys().cloned())
            .collect();
        Ok(Compiled {
            items,
            checks: vec![],
            defines,
            refs,
        })
    }

    /// 审稿 P6.1：stroke subject（bbox 刚性平移）——relative_to/absolute/align_left/align_top。
    fn compile_stroke_subject(
        &self,
        c: &Constraint,
        sid: &StrokeId,
        ctx: &ParseCtx<'_>,
    ) -> Result<Compiled, SolveError> {
        let g = &self.stroke_base[sid];
        let tx = VarRef::Stroke(sid.clone(), StrokeTrans::Tx);
        let ty = VarRef::Stroke(sid.clone(), StrokeTrans::Ty);
        let mut sx = Affine::single(tx.clone(), 1.0);
        sx.constant = g.bbox[0];
        let mut sy = Affine::single(ty.clone(), 1.0);
        sy.constant = g.bbox[1];
        let eq = RelationalOperator::Equal;
        let mut items = Vec::new();
        let mut defines = Vec::new();
        let obj = |kind: &str| -> Result<String, SolveError> {
            c.object.clone().ok_or_else(|| SolveError::Unsupported {
                kind: kind.into(),
                hint: "requires object".into(),
            })
        };
        match c.kind.as_str() {
            "relative_to" => {
                let o = obj("relative_to")?;
                let dx = self
                    .param_affine(&c.params, "dx", ctx)?
                    .unwrap_or(Affine::constant(0.0));
                let dy = self
                    .param_affine(&c.params, "dy", ctx)?
                    .unwrap_or(Affine::constant(0.0));
                let (ox, oy) = self.point_affine(&o, "tl")?;
                let mut ax = sx.clone();
                ax.add(&ox, -1.0);
                ax.add(&dx, -1.0);
                let mut ay = sy.clone();
                ay.add(&oy, -1.0);
                ay.add(&dy, -1.0);
                items.push((ax, eq));
                items.push((ay, eq));
                defines.extend([tx.clone(), ty.clone()]);
            }
            "absolute" => {
                if let Some(rhs) = self.param_affine(&c.params, "x", ctx)? {
                    let mut a = sx.clone();
                    a.add(&rhs, -1.0);
                    items.push((a, eq));
                    defines.push(tx.clone());
                }
                if let Some(rhs) = self.param_affine(&c.params, "y", ctx)? {
                    let mut a = sy.clone();
                    a.add(&rhs, -1.0);
                    items.push((a, eq));
                    defines.push(ty.clone());
                }
            }
            "align_left" => {
                let o = obj("align_left")?;
                let (ox, _) = self.point_affine(&o, "tl")?;
                let mut a = sx.clone();
                a.add(&ox, -1.0);
                items.push((a, eq));
                defines.push(tx.clone());
            }
            "align_top" => {
                let o = obj("align_top")?;
                let (_, oy) = self.point_affine(&o, "tl")?;
                let mut a = sy.clone();
                a.add(&oy, -1.0);
                items.push((a, eq));
                defines.push(ty.clone());
            }
            other => {
                return Err(SolveError::Unsupported {
                    kind: other.into(),
                    hint:
                        "stroke subject supports coincide/relative_to/absolute/align_left/align_top"
                            .into(),
                })
            }
        }
        let refs = items
            .iter()
            .flat_map(|(a, _)| a.terms.keys().cloned())
            .collect();
        Ok(Compiled {
            items,
            checks: vec![],
            defines,
            refs,
        })
    }

    fn param_affine(
        &self,
        params: &Value,
        key: &str,
        ctx: &ParseCtx<'_>,
    ) -> Result<Option<Affine>, SolveError> {
        match params.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(n)) => {
                let f = n.as_f64().ok_or_else(|| SolveError::Parse {
                    expr: key.into(),
                    reason: "non-finite number".into(),
                })?;
                Ok(Some(Affine::constant(f)))
            }
            Some(Value::String(s)) => Ok(Some(parse_expr(s, ctx)?)),
            Some(_) => Err(SolveError::Parse {
                expr: key.into(),
                reason: "expected number or expression string".into(),
            }),
        }
    }
}

fn clone_registered(r: &Registered) -> Registered {
    Registered {
        kind: r.kind.clone(),
        priority: r.priority,
        items: r
            .items
            .iter()
            .map(|i| LinearItem {
                handle: i.handle.clone(),
                affine: i.affine.clone(),
                op: i.op,
            })
            .collect(),
        checks: r
            .checks
            .iter()
            .map(|c| Check {
                kind: match c.kind {
                    CheckKind::NoOverlap => CheckKind::NoOverlap,
                    CheckKind::MustNotOcclude => CheckKind::MustNotOcclude,
                },
                ids: c.ids.clone(),
            })
            .collect(),
        defines: r.defines.clone(),
        refs: r.refs.clone(),
    }
}
