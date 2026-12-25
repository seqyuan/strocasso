//! 不透明 ID newtype 与内容哈希键（C-10/C-17：ID 是键，不是指针）。

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::fmt;

macro_rules! string_id {
    ($name:ident, $doc:expr) => {
        #[doc = $doc]
        #[derive(
            Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
        )]
        #[serde(transparent)]
        #[schemars(with = "String")]
        pub struct $name(pub String);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                Self(s.to_owned())
            }
        }
        impl From<String> for $name {
            fn from(s: String) -> Self {
                Self(s)
            }
        }
    };
}

string_id!(SceneId, "场景 ID（单租户命名空间，C-09）。");
string_id!(ElementId, "元素 ID（含组）。");
string_id!(StrokeId, "笔画 ID。");
string_id!(ConstraintId, "约束 ID。");
string_id!(CommitId, "commit ID（DAG 节点）。");
string_id!(TxId, "事务 ID。");
string_id!(JobId, "长任务 ID。");
string_id!(ReportId, "CriticReport ID。");
string_id!(RequestId, "闸门审批请求 ID。");

/// 内容寻址键：sha256(canonical_v1 字节)。证据库与渲染缓存的键基。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, JsonSchema)]
#[schemars(with = "String")]
pub struct ContentKey(pub [u8; 32]);

impl ContentKey {
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let mut h = Sha256::new();
        h.update(bytes);
        Self(h.finalize().into())
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(s: &str) -> Result<Self, crate::TypesError> {
        let v = hex::decode(s).map_err(|e| crate::TypesError::Hex(e.to_string()))?;
        let a: [u8; 32] = v
            .try_into()
            .map_err(|v: Vec<u8>| crate::TypesError::KeyLen(v.len()))?;
        Ok(Self(a))
    }
}

impl fmt::Debug for ContentKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContentKey({})", self.to_hex())
    }
}

impl fmt::Display for ContentKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for ContentKey {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for ContentKey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::from_hex(&s).map_err(serde::de::Error::custom)
    }
}
