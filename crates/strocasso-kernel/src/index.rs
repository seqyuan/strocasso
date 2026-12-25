//! 派生空间索引（C-17：索引不是权威，可重建；场景图才是语义权威）。
//! 宽松四叉树：完全落入子节点的矩形下沉，跨界矩形留在父节点。

use strocasso_types::{ElementId, Rect};

const CAPACITY: usize = 8;
const MAX_DEPTH: usize = 6;

pub struct SpatialIndex {
    root: Node,
}

struct Node {
    bounds: Rect,
    items: Vec<(ElementId, Rect)>,
    children: Option<Vec<Node>>,
}

fn contains(b: &Rect, r: &Rect) -> bool {
    r.x >= b.x && r.y >= b.y && r.x + r.w <= b.x + b.w && r.y + r.h <= b.y + b.h
}

fn intersects(a: &Rect, b: &Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

fn point_in(b: &Rect, x: f64, y: f64) -> bool {
    x >= b.x && x <= b.x + b.w && y >= b.y && y <= b.y + b.h
}

impl SpatialIndex {
    pub fn build(entries: &[(ElementId, Rect)], bounds: Rect) -> Self {
        let mut root = Node {
            bounds,
            items: Vec::new(),
            children: None,
        };
        for (id, r) in entries {
            insert(&mut root, id.clone(), *r, 0);
        }
        Self { root }
    }

    pub fn point(&self, x: f64, y: f64) -> Vec<ElementId> {
        let mut out = Vec::new();
        point_rec(&self.root, x, y, &mut out);
        out
    }

    pub fn rect_query(&self, r: &Rect) -> Vec<ElementId> {
        let mut out = Vec::new();
        rect_rec(&self.root, r, &mut out);
        out
    }
}

fn subdivide(node: &mut Node, depth: usize) {
    let b = &node.bounds;
    let (hw, hh) = (b.w / 2.0, b.h / 2.0);
    let quads = [
        Rect {
            x: b.x,
            y: b.y,
            w: hw,
            h: hh,
        },
        Rect {
            x: b.x + hw,
            y: b.y,
            w: hw,
            h: hh,
        },
        Rect {
            x: b.x,
            y: b.y + hh,
            w: hw,
            h: hh,
        },
        Rect {
            x: b.x + hw,
            y: b.y + hh,
            w: hw,
            h: hh,
        },
    ];
    let mut children: Vec<Node> = quads
        .iter()
        .map(|q| Node {
            bounds: *q,
            items: Vec::new(),
            children: None,
        })
        .collect();
    let items = std::mem::take(&mut node.items);
    for (id, r) in items {
        let mut placed = false;
        for c in children.iter_mut() {
            if contains(&c.bounds, &r) {
                insert(c, id.clone(), r, depth + 1);
                placed = true;
                break;
            }
        }
        if !placed {
            node.items.push((id, r));
        }
    }
    node.children = Some(children);
}

fn insert(node: &mut Node, id: ElementId, r: Rect, depth: usize) {
    if let Some(children) = node.children.as_mut() {
        for c in children.iter_mut() {
            if contains(&c.bounds, &r) {
                insert(c, id, r, depth + 1);
                return;
            }
        }
        node.items.push((id, r));
        return;
    }
    node.items.push((id, r));
    if node.items.len() > CAPACITY && depth < MAX_DEPTH {
        subdivide(node, depth);
    }
}

fn point_rec(node: &Node, x: f64, y: f64, out: &mut Vec<ElementId>) {
    if !point_in(&node.bounds, x, y) {
        return;
    }
    for (id, r) in &node.items {
        if point_in(r, x, y) {
            out.push(id.clone());
        }
    }
    if let Some(children) = &node.children {
        for c in children {
            point_rec(c, x, y, out);
        }
    }
}

fn rect_rec(node: &Node, q: &Rect, out: &mut Vec<ElementId>) {
    if !intersects(&node.bounds, q) {
        return;
    }
    for (id, r) in &node.items {
        if intersects(r, q) {
            out.push(id.clone());
        }
    }
    if let Some(children) = &node.children {
        for c in children {
            rect_rec(c, q, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brute_point(entries: &[(ElementId, Rect)], x: f64, y: f64) -> Vec<ElementId> {
        entries
            .iter()
            .filter(|(_, r)| point_in(r, x, y))
            .map(|(i, _)| i.clone())
            .collect()
    }

    #[test]
    fn index_matches_brute_force() {
        let bounds = Rect {
            x: 0.0,
            y: 0.0,
            w: 1200.0,
            h: 800.0,
        };
        let entries: Vec<(ElementId, Rect)> = (0..40)
            .map(|i| {
                let x = (i * 37 % 1100) as f64;
                let y = (i * 53 % 700) as f64;
                (
                    ElementId::from(format!("el_{i}")),
                    Rect {
                        x,
                        y,
                        w: 60.0 + (i % 5) as f64 * 30.0,
                        h: 40.0,
                    },
                )
            })
            .collect();
        let idx = SpatialIndex::build(&entries, bounds);
        for i in 0..50 {
            let (x, y) = ((i * 23) as f64, (i * 41 % 800) as f64);
            let mut a = idx.point(x, y);
            let mut b = brute_point(&entries, x, y);
            a.sort();
            b.sort();
            assert_eq!(a, b, "point ({x},{y})");
        }
        let q = Rect {
            x: 200.0,
            y: 100.0,
            w: 400.0,
            h: 300.0,
        };
        let mut a = idx.rect_query(&q);
        let mut b: Vec<ElementId> = entries
            .iter()
            .filter(|(_, r)| intersects(r, &q))
            .map(|(i, _)| i.clone())
            .collect();
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }
}
