//! 约束表达式文法（v0.6 §7.5）与仿射表达式。
//!
//! 支持：`12px`、`70%canvas.w`、`0.7*parent.w + 12`、`el_b.x + 12`、括号、一元负号。
//! 乘法仅允许 常数×表达式（仿射闭包）；除法仅允许 表达式÷非零常数。
//! 引用图环检测在 layout.rs（提交时 DAG 检查，C-14）。

use crate::SolveError;
use std::collections::BTreeMap;
use strocasso_types::{Canvas, Element, ElementId};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Attr {
    X,
    Y,
    W,
    H,
}

impl Attr {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "x" => Some(Self::X),
            "y" => Some(Self::Y),
            "w" => Some(Self::W),
            "h" => Some(Self::H),
            _ => None,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::W => "w",
            Self::H => "h",
        }
    }
}

/// 变量引用：画布尺寸是常量（编译时折叠），元素属性是求解变量。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum VarRef {
    CanvasW,
    CanvasH,
    Elem(ElementId, Attr),
}

impl VarRef {
    pub fn label(&self) -> String {
        match self {
            Self::CanvasW => "canvas.w".into(),
            Self::CanvasH => "canvas.h".into(),
            Self::Elem(id, a) => format!("{id}.{}", a.as_str()),
        }
    }
}

/// 仿射表达式：Σ coeff·var + constant。
#[derive(Debug, Clone, Default)]
pub struct Affine {
    pub terms: BTreeMap<VarRef, f64>,
    pub constant: f64,
}

impl Affine {
    pub fn constant(c: f64) -> Self {
        Self {
            terms: BTreeMap::new(),
            constant: c,
        }
    }

    pub fn single(r: VarRef, coeff: f64) -> Self {
        let mut a = Self::default();
        a.terms.insert(r, coeff);
        a
    }

    fn add_term(&mut self, r: VarRef, c: f64) {
        *self.terms.entry(r).or_insert(0.0) += c;
    }

    pub(crate) fn scale(&mut self, k: f64) {
        for v in self.terms.values_mut() {
            *v *= k;
        }
        self.constant *= k;
    }

    pub(crate) fn add(&mut self, other: &Affine, k: f64) {
        for (r, c) in &other.terms {
            self.add_term(r.clone(), k * c);
        }
        self.constant += k * other.constant;
    }

    pub fn is_constant(&self) -> bool {
        self.terms.is_empty()
    }
}

/// 解析上下文：parent 引用需要 subject 的父元素。
pub struct ParseCtx<'a> {
    pub canvas: &'a Canvas,
    pub subject: &'a ElementId,
    pub elements: &'a BTreeMap<ElementId, Element>,
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    LParen,
    RParen,
    Dot,
    Percent,
}

fn lex(s: &str) -> Result<Vec<Tok>, String> {
    let mut toks = Vec::new();
    let mut it = s.chars().peekable();
    while let Some(&ch) = it.peek() {
        match ch {
            ' ' | '\t' | '\n' | '\r' => {
                it.next();
            }
            '+' => {
                it.next();
                toks.push(Tok::Plus);
            }
            '-' => {
                it.next();
                toks.push(Tok::Minus);
            }
            '*' => {
                it.next();
                toks.push(Tok::Star);
            }
            '/' => {
                it.next();
                toks.push(Tok::Slash);
            }
            '(' => {
                it.next();
                toks.push(Tok::LParen);
            }
            ')' => {
                it.next();
                toks.push(Tok::RParen);
            }
            '.' => {
                it.next();
                toks.push(Tok::Dot);
            }
            '%' => {
                it.next();
                toks.push(Tok::Percent);
            }
            '0'..='9' => {
                let mut num = String::new();
                while let Some(&c) = it.peek() {
                    if c.is_ascii_digit() || c == '.' {
                        num.push(c);
                        it.next();
                    } else {
                        break;
                    }
                }
                let v: f64 = num.parse().map_err(|_| format!("bad number '{num}'"))?;
                toks.push(Tok::Num(v));
            }
            'a'..='z' | 'A'..='Z' | '_' => {
                let mut id = String::new();
                while let Some(&c) = it.peek() {
                    if c.is_ascii_alphanumeric() || c == '_' {
                        id.push(c);
                        it.next();
                    } else {
                        break;
                    }
                }
                toks.push(Tok::Ident(id));
            }
            _ => return Err(format!("unexpected character '{ch}'")),
        }
    }
    Ok(toks)
}

struct Parser<'a> {
    toks: Vec<Tok>,
    pos: usize,
    ctx: &'a ParseCtx<'a>,
    src: String,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn err(&self, reason: impl Into<String>) -> SolveError {
        SolveError::Parse {
            expr: self.src.clone(),
            reason: reason.into(),
        }
    }

    fn expr(&mut self) -> Result<Affine, SolveError> {
        let mut a = self.term()?;
        loop {
            match self.peek() {
                Some(Tok::Plus) => {
                    self.next();
                    let b = self.term()?;
                    a.add(&b, 1.0);
                }
                Some(Tok::Minus) => {
                    self.next();
                    let b = self.term()?;
                    a.add(&b, -1.0);
                }
                _ => break,
            }
        }
        Ok(a)
    }

    fn term(&mut self) -> Result<Affine, SolveError> {
        let mut a = self.factor()?;
        loop {
            match self.peek() {
                Some(Tok::Star) => {
                    self.next();
                    let b = self.factor()?;
                    if b.is_constant() {
                        a.scale(b.constant);
                    } else if a.is_constant() {
                        let k = a.constant;
                        a = b;
                        a.scale(k);
                    } else {
                        return Err(self.err("nonlinear multiplication (variable × variable)"));
                    }
                }
                Some(Tok::Slash) => {
                    self.next();
                    let b = self.factor()?;
                    if b.is_constant() && b.constant != 0.0 {
                        a.scale(1.0 / b.constant);
                    } else {
                        return Err(self.err("division must be by a nonzero constant"));
                    }
                }
                _ => break,
            }
        }
        Ok(a)
    }

    fn factor(&mut self) -> Result<Affine, SolveError> {
        match self.peek().cloned() {
            Some(Tok::Minus) => {
                self.next();
                let mut a = self.factor()?;
                a.scale(-1.0);
                Ok(a)
            }
            Some(Tok::Plus) => {
                self.next();
                self.factor()
            }
            Some(Tok::LParen) => {
                self.next();
                let a = self.expr()?;
                if self.next() != Some(Tok::RParen) {
                    return Err(self.err("expected ')'"));
                }
                Ok(a)
            }
            Some(Tok::Num(n)) => {
                self.next();
                match self.peek() {
                    Some(Tok::Percent) => {
                        self.next();
                        let r = self.refpath()?;
                        let mut a = Affine::single(r, 1.0);
                        a.scale(n / 100.0);
                        Ok(a)
                    }
                    Some(Tok::Ident(u)) if u == "px" => {
                        self.next();
                        Ok(Affine::constant(n))
                    }
                    _ => Ok(Affine::constant(n)),
                }
            }
            Some(Tok::Ident(_)) => {
                let r = self.refpath()?;
                Ok(Affine::single(r, 1.0))
            }
            _ => Err(self.err("expected number, reference, or '('")),
        }
    }

    fn refpath(&mut self) -> Result<VarRef, SolveError> {
        let base = match self.next() {
            Some(Tok::Ident(s)) => s,
            _ => return Err(self.err("expected reference identifier")),
        };
        if self.next() != Some(Tok::Dot) {
            return Err(self.err(format!(
                "reference '{base}' needs an attribute (.{base}.x/y/w/h)"
            )));
        }
        let attr_s = match self.next() {
            Some(Tok::Ident(s)) => s,
            _ => return Err(self.err("expected attribute after '.'")),
        };
        let attr = Attr::parse(&attr_s)
            .ok_or_else(|| self.err(format!("unknown attribute '{attr_s}'")))?;
        match base.as_str() {
            "canvas" => match attr {
                Attr::W => Ok(VarRef::CanvasW),
                Attr::H => Ok(VarRef::CanvasH),
                _ => Err(self.err("canvas only has w/h")),
            },
            "parent" => {
                let parent = self
                    .ctx
                    .elements
                    .get(self.ctx.subject)
                    .and_then(|e| e.parent.clone())
                    .ok_or_else(|| SolveError::UnknownReference {
                        reference: format!("parent (subject {} has no parent)", self.ctx.subject),
                    })?;
                Ok(VarRef::Elem(parent, attr))
            }
            _ => {
                let id = ElementId::from(base.clone());
                if !self.ctx.elements.contains_key(&id) {
                    return Err(SolveError::UnknownReference { reference: base });
                }
                Ok(VarRef::Elem(id, attr))
            }
        }
    }
}

/// 解析表达式为仿射式。
pub fn parse_expr(src: &str, ctx: &ParseCtx<'_>) -> Result<Affine, SolveError> {
    let toks = lex(src).map_err(|reason| SolveError::Parse {
        expr: src.into(),
        reason,
    })?;
    let mut p = Parser {
        toks,
        pos: 0,
        ctx,
        src: src.into(),
    };
    let a = p.expr()?;
    if p.pos != p.toks.len() {
        return Err(p.err("trailing tokens"));
    }
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_elements() -> BTreeMap<ElementId, Element> {
        let mut m = BTreeMap::new();
        for id in ["el_a", "el_b"] {
            m.insert(
                ElementId::from(id),
                Element {
                    id: ElementId::from(id),
                    kind: strocasso_types::ElementType::Shape,
                    parent: None,
                    layer: "content".into(),
                    z: 0,
                    semantic_role: "test".into(),
                    role_description: None,
                    style_resolved: BTreeMap::new(),
                    theme_ref: None,
                    payload: serde_json::Value::Null,
                    constraints: vec![],
                    state: strocasso_types::ElementState::Resolved,
                    provenance: Default::default(),
                },
            );
        }
        m
    }

    #[test]
    fn percent_canvas() {
        let els = ctx_elements();
        let canvas = Canvas {
            w: 1200.0,
            h: 800.0,
            unit: "px".into(),
        };
        let subject = ElementId::from("el_a");
        let ctx = ParseCtx {
            canvas: &canvas,
            subject: &subject,
            elements: &els,
        };
        let a = parse_expr("70%canvas.w", &ctx).unwrap();
        assert_eq!(a.terms[&VarRef::CanvasW], 0.7);
        assert_eq!(a.constant, 0.0);
    }

    #[test]
    fn mixed_expr() {
        let els = ctx_elements();
        let canvas = Canvas::default();
        let subject = ElementId::from("el_a");
        let ctx = ParseCtx {
            canvas: &canvas,
            subject: &subject,
            elements: &els,
        };
        let a = parse_expr("0.5*el_b.w + 12px", &ctx).unwrap();
        assert_eq!(
            a.terms[&VarRef::Elem(ElementId::from("el_b"), Attr::W)],
            0.5
        );
        assert_eq!(a.constant, 12.0);
    }

    #[test]
    fn unknown_reference_rejected() {
        let els = ctx_elements();
        let canvas = Canvas::default();
        let subject = ElementId::from("el_a");
        let ctx = ParseCtx {
            canvas: &canvas,
            subject: &subject,
            elements: &els,
        };
        assert!(matches!(
            parse_expr("el_nope.x + 1", &ctx),
            Err(SolveError::UnknownReference { .. })
        ));
    }

    #[test]
    fn nonlinear_rejected() {
        let els = ctx_elements();
        let canvas = Canvas::default();
        let subject = ElementId::from("el_a");
        let ctx = ParseCtx {
            canvas: &canvas,
            subject: &subject,
            elements: &els,
        };
        assert!(matches!(
            parse_expr("el_a.w * el_b.w", &ctx),
            Err(SolveError::Parse { .. })
        ));
    }
}
