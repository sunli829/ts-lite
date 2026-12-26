//! Precompiled `.tslc` binary module format (`CompiledModule`).
//!
//! A `.tslc` artifact stores the compiled register bytecode, optional MIR (for
//! Cranelift JIT), and exported function signatures, prefixed with a compact
//! header carrying format version, flags, and a hash of the
//! VM's registered host function signatures. Loading a `.tslc` skips parsing,
//! type checking, prelude compilation, and MIR optimization completely.

use serde::{Deserialize, Serialize};
use tsl_diagnostics::Diagnostics;
use tsl_driver::ExportInfo;
use tsl_hir::{HostKind, HostSig, TypeTable};

use crate::{Error, Result};

/// Magic header of `.tslc` precompiled binaries.
pub const MAGIC: &[u8; 4] = b"TSLC";
/// Current `.tslc` binary format version.
const FORMAT_VERSION: u32 = 17;
// Bit 0 was the removed `compressed-ptrs` mode; it is rejected as unknown.
const FLAG_HAS_MIR: u32 = 1 << 1;
const KNOWN_FLAGS: u32 = FLAG_HAS_MIR;
const HEADER_LEN: usize = 32;

/// The signature of a function a [`CompiledModule`] exports.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExportSig<'a> {
    pub name: &'a str,
    pub params: &'a [crate::Type],
    pub ret: crate::Type,
}

/// A precompiled TypeScript module that can be serialized to `.tslc` bytes and
/// loaded into a [`crate::Vm`] without re-running the frontend compiler.
#[derive(Debug, Clone)]
pub struct CompiledModule {
    /// Shared, so that loading a module into several VMs does not copy it.
    pub(crate) bytecode: std::sync::Arc<tsl_bytecode::Program>,
    /// (Its functions in bytes, as native code is made from few of them.)
    pub(crate) mir: Option<std::sync::Arc<tsl_mir::Packed>>,
    pub(crate) exports: Vec<ExportInfo>,
    pub(crate) warnings: Diagnostics,
    pub(crate) host_sig_hash: u64,
    pub(crate) host_count: u32,
}

#[derive(Serialize)]
struct Payload<'a> {
    bytecode: &'a tsl_bytecode::Program,
    mir: Option<&'a tsl_mir::Packed>,
    types: TypeTable,
    exports: Vec<Export>,
}

#[derive(Deserialize)]
struct PayloadOwned {
    bytecode: tsl_bytecode::Program,
    mir: Option<tsl_mir::Packed>,
    types: TypeTable,
    exports: Vec<Export>,
}

/// An [`ExportInfo`], its types in the [`TypeTable`].
#[derive(Serialize, Deserialize)]
struct Export {
    name: String,
    func: u32,
    params: Vec<u32>,
    ret: u32,
}

impl CompiledModule {
    /// Magic header bytes of `.tslc` files (`b"TSLC"`).
    pub const MAGIC: &'static [u8; 4] = MAGIC;

    /// Returns `true` if `bytes` starts with the `.tslc` magic header.
    pub fn is_tslc(bytes: &[u8]) -> bool {
        bytes.len() >= MAGIC.len() && &bytes[..4] == MAGIC
    }

    /// Drops the MIR payload, keeping only register bytecode for smaller
    /// `.tslc` artifacts (loads in interpreter mode).
    pub fn strip_mir(&mut self) {
        self.mir = None;
    }

    /// Whether this artifact contains MIR for native JIT compilation.
    pub fn has_mir(&self) -> bool {
        self.mir.is_some()
    }

    /// Warnings emitted when compiling from source (empty after deserializing
    /// from `.tslc` bytes).
    pub fn warnings(&self) -> &Diagnostics {
        &self.warnings
    }

    /// The signatures of the functions this module exports (not the
    /// compiler's internal `__` entries).
    pub fn exports(&self) -> impl Iterator<Item = ExportSig<'_>> {
        self.exports
            .iter()
            .filter(|e| !e.name.starts_with("__"))
            .map(|e| ExportSig {
                name: &e.name,
                params: &e.params,
                ret: e.ret,
            })
    }

    /// Serializes this compiled module into compact `.tslc` binary bytes.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut flags = 0u32;
        if self.mir.is_some() {
            flags |= FLAG_HAS_MIR;
        }
        let mut out = Vec::with_capacity(4096);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&self.host_sig_hash.to_le_bytes());
        out.extend_from_slice(&self.host_count.to_le_bytes());
        out.extend_from_slice(&tsl_bytecode::SCHEMA_HASH.to_le_bytes());
        debug_assert_eq!(out.len(), HEADER_LEN);

        let types = self
            .exports
            .iter()
            .flat_map(|e| e.params.iter().chain([&e.ret]).copied());
        let (types, at) = TypeTable::new(types);
        let mut at = at.into_iter();
        let exports = self
            .exports
            .iter()
            .map(|e| Export {
                name: e.name.clone(),
                func: e.func,
                params: at.by_ref().take(e.params.len()).collect(),
                ret: at.next().expect("the types of each export"),
            })
            .collect();
        let payload = Payload {
            bytecode: &self.bytecode,
            mir: self.mir.as_deref(),
            types,
            exports,
        };
        tsl_mir::codec::encode(&payload, &mut out)
            .map_err(|e| Error::Binary(format!("failed to encode .tslc binary: {e}")))?;
        Ok(out)
    }

    /// Deserializes a `.tslc` binary produced by [`CompiledModule::to_bytes`]
    /// of the same build of ts-lite (checked by a fingerprint of the
    /// program formats).
    ///
    /// The contents are not verified: load only binaries from a trusted
    /// source (a crafted one can make the interpreter or the JIT misbehave).
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        Self::from_bytes_with(bytes, &|_| None)
    }

    /// [`CompiledModule::from_bytes`] in which the host classes are those
    /// `class` gives by name.
    pub(crate) fn from_bytes_with(
        bytes: &[u8],
        class: &dyn Fn(&str) -> Option<crate::Type>,
    ) -> Result<Self> {
        if bytes.len() < HEADER_LEN || &bytes[..4] != MAGIC {
            return Err(Error::Binary(
                "not a ts-lite compiled binary (missing `TSLC` header)".into(),
            ));
        }
        let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        if version != FORMAT_VERSION {
            return Err(Error::Binary(format!(
                "unsupported .tslc format version {version} (expected {FORMAT_VERSION})"
            )));
        }
        let flags = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        if flags & !KNOWN_FLAGS != 0 {
            return Err(Error::Binary(format!(
                "unsupported .tslc header flags {flags:#x}"
            )));
        }
        let has_mir = (flags & FLAG_HAS_MIR) != 0;
        let host_sig_hash = u64::from_le_bytes(bytes[12..20].try_into().unwrap());
        let host_count = u32::from_le_bytes(bytes[20..24].try_into().unwrap());
        let schema = u64::from_le_bytes(bytes[24..32].try_into().unwrap());
        if schema != tsl_bytecode::SCHEMA_HASH {
            return Err(Error::Binary(
                "the .tslc binary was built by another version of ts-lite; rebuild it".into(),
            ));
        }

        let (payload, rest) = tsl_mir::codec::decode::<PayloadOwned>(&bytes[HEADER_LEN..])
            .map_err(|e| Error::Binary(format!("invalid .tslc binary payload: {e}")))?;
        if !rest.is_empty() {
            return Err(Error::Binary(format!(
                "trailing {} bytes in .tslc binary",
                rest.len()
            )));
        }
        if has_mir != payload.mir.is_some() {
            return Err(Error::Binary("corrupted .tslc header flags".into()));
        }
        let types = payload.types;
        let exports = payload
            .exports
            .into_iter()
            .map(|e| {
                let mut all = types.types(e.params.into_iter().chain([e.ret]), class)?;
                Some(ExportInfo {
                    name: e.name,
                    func: e.func,
                    ret: all.pop()?,
                    params: all,
                })
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| Error::Binary("invalid types in the .tslc binary".into()))?;
        Ok(Self {
            bytecode: payload.bytecode.into(),
            mir: payload.mir.map(Into::into),
            exports,
            warnings: Diagnostics::new(),
            host_sig_hash,
            host_count,
        })
    }
}

/// Deterministic FNV-1a 64-bit hash of the VM's registered host function
/// signatures (order, module, name, kind, parameter types, return type).
pub(crate) fn host_sig_hash(sigs: &[HostSig]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(&(sigs.len() as u64).to_le_bytes());
    for sig in sigs {
        match &sig.module {
            Some(m) => {
                feed(&[1]);
                feed(m.as_bytes());
            }
            None => feed(&[0]),
        }
        feed(&[0xff]);
        feed(sig.name.as_bytes());
        feed(&[0xff]);
        let (tag, idx) = match sig.kind {
            HostKind::Function => (0u8, 0u32),
            HostKind::AsyncFunction => (1, 0),
            HostKind::Class => (2, 0),
            HostKind::Constructor(c) => (3, c),
            HostKind::Method(c) => (4, c),
        };
        feed(&[tag]);
        feed(&idx.to_le_bytes());
        feed(&(sig.params.len() as u32).to_le_bytes());
        for p in &sig.params {
            feed(p.to_string().as_bytes());
            feed(&[0xfe]);
        }
        feed(sig.ret.to_string().as_bytes());
        feed(&[0xfd]);
    }
    h
}
