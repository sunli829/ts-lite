//! A program as native code generation reads it: each function in bytes
//! until it is compiled (most of a large program never are).

use std::sync::Arc;

use serde::{de, Deserialize, Deserializer, Serialize, Serializer};

use crate::codec::{decode, encode};
use crate::{Function, Program};

/// A program, its functions packed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Packed {
    /// The rest of the program: `funcs` is empty.
    pub prog: Program,
    #[serde(serialize_with = "write_shared", deserialize_with = "read_shared")]
    pub funcs: Arc<PackedFuncs>,
}

/// The functions of a [`Packed`] program.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedFuncs {
    /// By function: where it ends in `bytes` (it starts where the one
    /// before it ends).
    ends: Vec<u32>,
    info: Vec<FuncInfo>,
    bytes: Blob,
}

/// What is known of a function without unpacking it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FuncInfo {
    /// Whether a closure of it captures any reference.
    pub captures_refs: bool,
    /// Its number of instructions.
    pub insts: u32,
}

impl Packed {
    pub fn new(mut prog: Program) -> Self {
        let funcs = std::mem::take(&mut prog.funcs);
        let parts = crate::par::map(&funcs, |_, f| {
            let mut bytes = Vec::new();
            encode(f, &mut bytes).expect("a function is encoded");
            let info = FuncInfo {
                captures_refs: f.captures.as_ref().is_some_and(|c| c.contains(&true)),
                insts: f.blocks.iter().map(|b| b.insts.len() as u32).sum(),
            };
            (bytes, info)
        });
        let mut packed = PackedFuncs {
            ends: Vec::with_capacity(parts.len()),
            info: Vec::with_capacity(parts.len()),
            bytes: Blob(Vec::with_capacity(parts.iter().map(|p| p.0.len()).sum())),
        };
        for (bytes, info) in parts {
            packed.bytes.0.extend(bytes);
            packed.ends.push(packed.bytes.0.len() as u32);
            packed.info.push(info);
        }
        Self {
            prog,
            funcs: Arc::new(packed),
        }
    }
}

impl PackedFuncs {
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// Of each function.
    pub fn info(&self) -> &[FuncInfo] {
        &self.info
    }

    /// Unpacks function `i`.
    pub fn get(&self, i: u32) -> Function {
        let i = i as usize;
        let start = i.checked_sub(1).map_or(0, |i| self.ends[i]);
        let bytes = &self.bytes.0[start as usize..self.ends[i] as usize];
        decode(bytes).expect("a packed function").0
    }
}

fn write_shared<S: Serializer>(funcs: &Arc<PackedFuncs>, s: S) -> Result<S::Ok, S::Error> {
    funcs.as_ref().serialize(s)
}

fn read_shared<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<PackedFuncs>, D::Error> {
    PackedFuncs::deserialize(d).map(Arc::new)
}

/// A list written in parts, which several threads write and read: a field's
/// `#[serde(with = "tsl_mir::parts")]`.
pub mod parts {
    use serde::{de, de::DeserializeOwned, ser, Deserialize, Deserializer, Serialize, Serializer};

    use super::Blob;
    use crate::codec::{decode, encode};

    /// Items of a part.
    const PART: usize = 256;

    pub fn serialize<S: Serializer, T: Serialize + Sync>(
        list: &[T],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let parts: Vec<&[T]> = list.chunks(PART).collect();
        let parts = crate::par::map_large(&parts, |part| {
            let mut out = Vec::new();
            encode(*part, &mut out).map(|()| Blob(out))
        });
        let parts: Result<Vec<Blob>, _> = parts.into_iter().collect();
        parts.map_err(ser::Error::custom)?.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: DeserializeOwned + Send>(
        d: D,
    ) -> Result<Vec<T>, D::Error> {
        let parts = Vec::<Blob>::deserialize(d)?;
        let lists = crate::par::map_large(&parts, |part| decode::<Vec<T>>(&part.0).map(|r| r.0));
        let mut out = Vec::with_capacity(parts.len() * PART);
        for list in lists {
            out.extend(list.map_err(de::Error::custom)?);
        }
        Ok(out)
    }
}

/// Bytes, written as they are.
#[derive(Debug, Clone)]
struct Blob(Vec<u8>);

impl Serialize for Blob {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for Blob {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl de::Visitor<'_> for Visitor {
            type Value = Blob;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("bytes")
            }
            fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Blob, E> {
                Ok(Blob(v.to_vec()))
            }
        }
        d.deserialize_bytes(Visitor)
    }
}
