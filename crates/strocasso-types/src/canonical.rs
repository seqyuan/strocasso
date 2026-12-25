//! canonical_v1（C-10）：确定性序列化与内容哈希。
//!
//! 规则（版本化，改动需 ADR + 重放回归）：
//! 1. 紧凑 JSON，无空白。
//! 2. 对象键序固定：serde_json 默认 Map = BTreeMap（未启用 preserve_order），按键升序。
//! 3. 整数按整数输出；浮点定点 6 位小数（`{:.6}`）。
//!    注意：canonical 形式依赖 JSON number 种类（f64 字段恒走浮点路径）——内容类型固定字段种类，故稳定。
//! 4. -0.0 规范化为 0.000000。
//! 5. 非有限数（NaN/Inf）：serde_json 在序列化边界映射为 null；
//!    kernel 必须在 op 校验阶段拒绝非有限坐标（A0），不得依赖此兜底。
//! 6. scene_hash 只覆盖内容投影（Scene::content_value），不含 head/branch/索引元数据/存储引用（避免循环）。

use crate::{ContentKey, TypesError};
use serde::Serialize;
use serde_json::Value;

pub const CANONICAL_VERSION: &str = "canonical_v1";

/// 序列化为 canonical_v1 字节。
pub fn canonical_bytes<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, TypesError> {
    let v = serde_json::to_value(value)?;
    let mut out = String::new();
    write_canonical(&v, &mut out)?;
    Ok(out.into_bytes())
}

/// sha256(canonical_v1)。
pub fn content_key<T: Serialize + ?Sized>(value: &T) -> Result<ContentKey, TypesError> {
    Ok(ContentKey::from_bytes(&canonical_bytes(value)?))
}

/// 将 JSON Value 写为 canonical_v1 文本。
pub fn write_canonical(v: &Value, out: &mut String) -> Result<(), TypesError> {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                out.push_str(&u.to_string());
            } else if let Some(i) = n.as_i64() {
                out.push_str(&i.to_string());
            } else {
                let f = n.as_f64().ok_or(TypesError::NonFiniteNumber)?;
                if !f.is_finite() {
                    return Err(TypesError::NonFiniteNumber);
                }
                let f = if f == 0.0 { 0.0 } else { f }; // 规范化 -0.0
                out.push_str(&format!("{f:.6}"));
            }
        }
        Value::String(s) => out.push_str(&serde_json::to_string(s)?),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(x, out)?;
            }
            out.push(']');
        }
        Value::Object(m) => {
            out.push('{');
            for (i, (k, x)) in m.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k)?);
                out.push(':');
                write_canonical(x, out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

/// 解析 canonical 文本（重放/校验用）。
pub fn parse_canonical(s: &str) -> Result<Value, TypesError> {
    Ok(serde_json::from_str(s)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn key_order_independent() {
        let a = json!({"b": 1, "a": 2});
        let b = json!({"a": 2, "b": 1});
        assert_eq!(canonical_bytes(&a).unwrap(), canonical_bytes(&b).unwrap());
    }

    #[test]
    fn float_fixed_six_decimals() {
        let v = json!(0.1 + 0.2);
        let s = String::from_utf8(canonical_bytes(&v).unwrap()).unwrap();
        assert_eq!(s, "0.300000");
    }

    #[test]
    fn negative_zero_normalized() {
        let v = json!(-0.0f64);
        let s = String::from_utf8(canonical_bytes(&v).unwrap()).unwrap();
        assert_eq!(s, "0.000000");
    }

    #[test]
    fn non_finite_maps_to_null_at_serde_boundary() {
        // 已知边界：kernel 须在 op 校验拒绝 NaN（见模块文档第 5 条）。
        assert_eq!(serde_json::to_value(f64::NAN).unwrap(), Value::Null);
    }

    #[test]
    fn roundtrip_idempotent() {
        let v = json!({"x": 1.5, "y": [1, 2.25, "s"], "z": {"k": true}});
        let c1 = canonical_bytes(&v).unwrap();
        let parsed = parse_canonical(std::str::from_utf8(&c1).unwrap()).unwrap();
        let c2 = canonical_bytes(&parsed).unwrap();
        assert_eq!(c1, c2);
    }
}
