//! Precompiled `.nshsc` binary module format (`CompiledModule`).
//!
//! A `.nshsc` artifact stores the compiled register bytecode, optional MIR (for
//! Cranelift JIT), and exported function signatures, prefixed with a compact
//! header carrying format version, flags, and a hash of the
//! VM's registered host function signatures. Loading a `.nshsc` skips parsing,
//! type checking, prelude compilation, and MIR optimization completely.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{
    diagnostics::Diagnostics,
    driver::ExportInfo,
    hir::{HostKind, HostSig, TypeTable},
    mir::table::{decode_shared, Bytes},
    vm::{Error, Result},
};

/// Magic header of `.nshsc` precompiled binaries.
pub const MAGIC: &[u8; 4] = b"NSHS";
/// Current `.nshsc` binary format version.
const FORMAT_VERSION: u32 = 35;
// Bit 0 was the removed `compressed-ptrs` mode; it is rejected as unknown.
const FLAG_HAS_MIR: u32 = 1 << 1;
const KNOWN_FLAGS: u32 = FLAG_HAS_MIR;
const HEADER_LEN: usize = 32;

/// The signature of a function a [`CompiledModule`] exports.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExportSig<'a> {
    pub name: &'a str,
    pub params: &'a [crate::vm::Type],
    pub ret: crate::vm::Type,
}

/// A precompiled TypeScript module that can be serialized to `.nshsc` bytes and
/// loaded into a [`crate::vm::Vm`] without re-running the frontend compiler.
#[derive(Debug, Clone)]
pub struct CompiledModule {
    /// Shared, so that loading a module into several VMs does not copy it.
    pub(crate) bytecode: std::sync::Arc<crate::bytecode::Program>,
    pub(crate) mir: Option<std::sync::Arc<crate::mir::Packed>>,
    /// Native code made ahead of time, encoded (`Vm::make_native`).
    pub(crate) native: Option<Bytes>,
    pub(crate) exports: Vec<ExportInfo>,
    pub(crate) warnings: Diagnostics,
    pub(crate) host_sig_hash: u64,
    pub(crate) host_count: u32,
}

#[derive(Serialize)]
struct Payload<'a> {
    bytecode: &'a crate::bytecode::Program,
    mir: Option<&'a crate::mir::Packed>,
    native: Option<&'a Bytes>,
    types: TypeTable,
    exports: Vec<Export>,
}

#[derive(Deserialize)]
struct PayloadOwned {
    bytecode: crate::bytecode::Program,
    mir: Option<crate::mir::Packed>,
    native: Option<Bytes>,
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
    /// Magic header bytes of `.nshsc` files (`b"NSHS"`).
    pub const MAGIC: &'static [u8; 4] = MAGIC;

    /// Returns `true` if `bytes` starts with the `.nshsc` magic header.
    pub fn is_nshsc(bytes: &[u8]) -> bool {
        bytes.len() >= MAGIC.len() && &bytes[..4] == MAGIC
    }

    /// Drops the MIR payload, keeping only register bytecode for smaller
    /// `.nshsc` artifacts (loads in interpreter mode).
    pub fn strip_mir(&mut self) {
        self.mir = None;
        self.native = None;
    }

    /// What a program going on from this one while it runs is compiled with
    /// (`Project::link`), when this one was compiled with it too
    /// ([`Vm::replace`](crate::vm::Vm::replace)).
    pub fn linking(&self) -> Option<crate::vm::Linking> {
        let linked = !self.bytecode.global_keys.is_empty();
        linked.then(|| crate::vm::Linking::from(&self.bytecode))
    }

    /// The modules of a program that others can go on from
    /// ([`CompiledModule::linking`]).
    pub fn modules(&self) -> &[crate::bytecode::LinkedModule] {
        &self.bytecode.modules
    }

    /// Whether this artifact contains MIR for native JIT compilation.
    pub fn has_mir(&self) -> bool {
        self.mir.is_some()
    }

    /// Warnings emitted when compiling from source (empty after deserializing
    /// from `.nshsc` bytes).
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

    /// Serializes this compiled module into compact `.nshsc` binary bytes.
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
        out.extend_from_slice(&crate::bytecode::SCHEMA_HASH.to_le_bytes());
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
            native: self.native.as_ref(),
            types,
            exports,
        };
        crate::mir::codec::encode(&payload, &mut out)
            .map_err(|e| Error::Binary(format!("failed to encode .nshsc binary: {e}")))?;
        Ok(out)
    }

    /// Deserializes a `.nshsc` binary produced by [`CompiledModule::to_bytes`]
    /// of the same build of nshs (checked by a fingerprint of the
    /// program formats).
    ///
    /// The contents are not verified: load only binaries from a trusted
    /// source (a crafted one can make the interpreter or the JIT misbehave).
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        Self::from_bytes_with(&bytes.to_vec().into(), &|_| None)
    }

    /// [`CompiledModule::from_bytes`] in which the host classes are those
    /// `class` gives by name.
    pub(crate) fn from_bytes_with(
        bytes: &Bytes,
        class: &dyn Fn(&str) -> Option<crate::vm::Type>,
    ) -> Result<Self> {
        if bytes.len() < HEADER_LEN || &bytes[..4] != MAGIC {
            return Err(Error::Binary(
                "not an nshs compiled binary (missing `NSHS` header)".into(),
            ));
        }
        let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        if version != FORMAT_VERSION {
            return Err(Error::Binary(format!(
                "unsupported .nshsc format version {version} (expected {FORMAT_VERSION})"
            )));
        }
        let flags = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        if flags & !KNOWN_FLAGS != 0 {
            return Err(Error::Binary(format!(
                "unsupported .nshsc header flags {flags:#x}"
            )));
        }
        let has_mir = (flags & FLAG_HAS_MIR) != 0;
        let host_sig_hash = u64::from_le_bytes(bytes[12..20].try_into().unwrap());
        let host_count = u32::from_le_bytes(bytes[20..24].try_into().unwrap());
        let schema = u64::from_le_bytes(bytes[24..32].try_into().unwrap());
        if schema != crate::bytecode::SCHEMA_HASH {
            return Err(Error::Binary(
                "the .nshsc binary was built by another version of nshs; rebuild it".into(),
            ));
        }

        let (payload, rest) = decode_shared::<PayloadOwned>(&bytes.slice(HEADER_LEN..bytes.len()))
            .map_err(|e| Error::Binary(format!("invalid .nshsc binary payload: {e}")))?;
        if rest != 0 {
            return Err(Error::Binary(format!(
                "trailing {rest} bytes in .nshsc binary"
            )));
        }
        if has_mir != payload.mir.is_some() {
            return Err(Error::Binary("corrupted .nshsc header flags".into()));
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
            .ok_or_else(|| Error::Binary("invalid types in the .nshsc binary".into()))?;
        Ok(Self {
            bytecode: payload.bytecode.into(),
            mir: payload.mir.map(Into::into),
            native: payload.native,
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
    // (The text of a type is made once: hundreds of functions have a few.)
    let mut texts: HashMap<crate::hir::Ty, String> = HashMap::new();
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
        for (ty, end) in (sig.params.iter().map(|p| (*p, 0xfe))).chain([(sig.ret, 0xfd)]) {
            feed(texts.entry(ty).or_insert_with(|| ty.to_string()).as_bytes());
            feed(&[end]);
        }
    }
    h
}
