//! xtask：schema-gen（ADR-0002 单一事实源）与 dep-check（依赖铁律，contracts.md）。

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("schema-gen") => schema_gen(),
        Some("dep-check") => dep_check(),
        _ => {
            eprintln!("usage: xtask <schema-gen|dep-check>");
            std::process::exit(2);
        }
    }
}

fn repo_root() -> std::path::PathBuf {
    let out = Command::new(env!("CARGO"))
        .args(["locate-project", "--workspace", "--message-format", "plain"])
        .output()
        .expect("cargo locate-project");
    let p = String::from_utf8(out.stdout).expect("utf8");
    std::path::PathBuf::from(p.trim())
        .parent()
        .unwrap()
        .to_path_buf()
}

fn schema_gen() {
    let dir = repo_root().join("schemas");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, schema) in strocasso_types::schema_specs() {
        let path = dir.join(format!("{name}.schema.json"));
        let mut s = serde_json::to_string_pretty(&schema).unwrap();
        s.push('\n');
        std::fs::write(&path, s).unwrap();
        println!("wrote {}", path.display());
    }
}

/// 依赖铁律（contracts.md）：
/// - kernel ✗→ render；render ✗→ kernel；mcp ✗→ render
/// - agent ✗→ kernel 内部（A0.5 公平性）
/// - types ✗→ 任何内部 crate
/// - solver/fonts/evidence/gate 只允许依赖 types
fn dep_check() {
    let out = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1"])
        .current_dir(repo_root())
        .output()
        .expect("cargo metadata");
    assert!(out.status.success(), "cargo metadata failed");
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();

    let members: BTreeSet<String> = meta["workspace_members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();

    let mut internal_deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for p in meta["packages"].as_array().unwrap() {
        let id = p["id"].as_str().unwrap();
        if !members.contains(id) {
            continue;
        }
        let name = p["name"].as_str().unwrap().to_owned();
        let deps: BTreeSet<String> = p["dependencies"]
            .as_array()
            .unwrap()
            .iter()
            // 铁律约束生产依赖；dev/build 依赖（测试装配）不受限。
            .filter(|d| d["kind"].is_null())
            .map(|d| d["name"].as_str().unwrap().to_owned())
            .filter(|d| d.starts_with("strocasso-"))
            .collect();
        internal_deps.insert(name, deps);
    }

    let forbidden: &[(&str, &str)] = &[
        ("strocasso-kernel", "strocasso-render"),
        ("strocasso-render", "strocasso-kernel"),
        ("strocasso-mcp", "strocasso-render"),
        ("strocasso-agent", "strocasso-kernel"),
    ];
    let only_types: &[&str] = &[
        "strocasso-solver",
        "strocasso-fonts",
        "strocasso-evidence",
        "strocasso-gate",
    ];

    let mut violations = Vec::new();
    for (pkg, deps) in &internal_deps {
        for (a, b) in forbidden {
            if pkg == a && deps.contains(*b) {
                violations.push(format!("{pkg} -> {b} (forbidden edge)"));
            }
        }
        if pkg == "strocasso-types" && !deps.is_empty() {
            violations.push(format!("types must have no internal deps, got {deps:?}"));
        }
        if only_types.contains(&pkg.as_str()) {
            for d in deps {
                if d != "strocasso-types" {
                    violations.push(format!("{pkg} -> {d} (only types allowed)"));
                }
            }
        }
        if pkg == "strocasso-render" {
            for d in deps {
                if d != "strocasso-types" && d != "strocasso-fonts" {
                    violations.push(format!("{pkg} -> {d} (render only types/fonts allowed)"));
                }
            }
        }
        if pkg == "strocasso-kernel" {
            let allowed = [
                "strocasso-types",
                "strocasso-solver",
                "strocasso-fonts",
                "strocasso-evidence",
                "strocasso-gate",
            ];
            for d in deps {
                if !allowed.contains(&d.as_str()) {
                    violations.push(format!("{pkg} -> {d} (kernel allowlist)"));
                }
            }
        }
        if pkg == "strocasso-jobs" {
            for d in deps {
                if d != "strocasso-types" && d != "strocasso-kernel" {
                    violations.push(format!("{pkg} -> {d} (jobs only types/kernel allowed)"));
                }
            }
        }
    }

    if violations.is_empty() {
        println!("dep-check OK ({} workspace crates)", internal_deps.len());
    } else {
        for v in &violations {
            eprintln!("VIOLATION: {v}");
        }
        std::process::exit(1);
    }
}
