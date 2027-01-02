//! Mid-level IR.
//!
//! A control-flow graph of basic blocks over typed virtual registers
//! ([`Var`]). Variables may be assigned more than once (it is not SSA);
//! the JIT builds SSA with `cranelift-frontend`, and the passes treat a
//! variable assigned once (`cfg::def_counts`) as having a single value.

mod bce;
pub mod census;
mod cfg;
pub mod class_tests;
pub mod codec;
mod const_globals;
mod copyprop;
mod devirt;
pub mod effects;
mod escape;
mod first_values;
mod flow;
mod fold;
mod inline;
mod inst;
mod int_arith;
mod int_range;
pub mod items;
mod layout;
mod licm;
pub mod live;
mod loc;
mod localize;
mod lower;
mod nullcheck;
mod object_copies;
mod operands;
pub mod osr;
mod packed;
pub mod par;
mod param_version;
mod program;
mod reach;
mod reuse;
mod small;
mod states;
mod store_checks;
pub mod table;
mod types;

pub use bce::{eliminate_bounds_checks, eliminate_bounds_checks_dataflow};
#[cfg(feature = "jit")]
pub(crate) use cfg::def_counts;
pub use cfg::{asks_interpreted, merge_blocks, settle_interpreted, simplify_branches};
pub use const_globals::fold_constant_globals;
pub use copyprop::propagate_copies;
pub use devirt::devirtualize_interfaces;
pub use escape::scalar_replace_aggregates;
pub use first_values::gather_first_values;
pub use flow::resolve_flows;
pub use fold::fold_constants;
pub use inline::inline_small_functions;
pub use inst::*;
pub use int_arith::integer_arithmetic;
pub use int_range::{narrow_int_loops, version_int_loops};
pub use layout::arrange_blocks;
pub use licm::hoist_loop_invariants;
pub use loc::*;
pub use localize::localize_dynamic_values;
pub use lower::{lower_program, lower_program_with_sources};
pub use nullcheck::{derefs, insert_null_checks, plain_bools};
pub use object_copies::copy_objects;
pub use packed::{Ifaces, Packed};
pub use param_version::{version_int_params, IntVersion};
pub use program::*;
pub use reach::drop_unreachable_functions;
pub use reuse::reuse_reads;
pub use states::thread_states;
pub use store_checks::drop_store_checks;
pub use types::*;

pub use crate::hir::{
    eval_math, hash_files, ClassKind, ClosureInfo, FnIdentity, FnKind, Intrinsic, MathOp,
    TypeOfTag, TypedArrayKind,
};

/// Fingerprint of the MIR definitions (with those of `crate::hir` they use),
/// stored by precompiled binaries: changes whenever a file with them or
/// with their encoding does.
pub const SCHEMA_HASH: u64 = hash_files(
    &[
        include_str!("types.rs"),
        include_str!("inst.rs"),
        include_str!("loc.rs"),
        include_str!("program.rs"),
        include_str!("packed.rs"),
        include_str!("table.rs"),
        include_str!("codec.rs"),
    ],
    crate::hir::SCHEMA_HASH,
);
