//! Mid-level IR.
//!
//! A control-flow graph of basic blocks over typed virtual registers
//! ([`Var`]). Variables may be assigned more than once (it is not SSA);
//! the JIT builds SSA with `cranelift-frontend`, and the passes treat a
//! variable assigned once (`cfg::def_counts`) as having a single value.

mod bce;
pub mod census;
mod cfg;
pub mod codec;
mod copyprop;
mod devirt;
pub mod effects;
mod escape;
mod flow;
mod fold;
mod inline;
mod inst;
mod int_arith;
mod int_range;
mod licm;
pub mod live;
mod loc;
mod localize;
mod lower;
mod nullcheck;
mod operands;
pub mod osr;
mod packed;
pub mod par;
mod param_version;
mod program;
mod reach;
mod types;

pub use bce::{eliminate_bounds_checks, eliminate_bounds_checks_dataflow};
pub use cfg::{merge_blocks, simplify_branches};
pub use copyprop::propagate_copies;
pub use devirt::devirtualize_interfaces;
pub use escape::scalar_replace_aggregates;
pub use flow::resolve_flows;
pub use fold::fold_constants;
pub use inline::inline_small_functions;
pub use inst::*;
pub use int_arith::integer_arithmetic;
pub use int_range::{narrow_int_loops, version_int_loops};
pub use licm::hoist_loop_invariants;
pub use loc::*;
pub use localize::localize_dynamic_values;
pub use lower::{lower_program, lower_program_with_sources};
pub use nullcheck::{derefs, insert_null_checks, plain_bools};
pub use packed::{parts, FuncInfo, Packed, PackedFuncs};
pub use param_version::{version_int_params, IntVersion};
pub use program::*;
pub use reach::drop_unreachable_functions;
pub use tsl_hir::{eval_math, hash_files, ClassKind, Intrinsic, MathOp, TypeOfTag, TypedArrayKind};
pub use types::*;

/// Fingerprint of the MIR definitions (with those of `tsl_hir` they use),
/// stored by precompiled binaries: changes whenever a file with them or
/// with their encoding does.
pub const SCHEMA_HASH: u64 = hash_files(
    &[
        include_str!("types.rs"),
        include_str!("inst.rs"),
        include_str!("loc.rs"),
        include_str!("program.rs"),
        include_str!("packed.rs"),
        include_str!("codec.rs"),
    ],
    tsl_hir::SCHEMA_HASH,
);
