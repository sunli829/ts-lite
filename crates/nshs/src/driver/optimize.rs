//! The optimization passes, in order.

use crate::{
    diagnostics::map::HashSet,
    driver::timings::Timings,
    mir::{FuncId, Program},
};

/// Optimizes `mir`. Functions may move: `roots`, those the host calls, are
/// updated. `made`: the constants to make even if nothing reads them, by
/// their keys.
pub(crate) fn optimize(
    mir: &mut Program,
    roots: &mut [FuncId],
    made: &HashSet<u64>,
    t: &mut Timings,
) {
    let drop_unreachable = |mir: &mut Program, roots: &mut [FuncId]| {
        let dropped = crate::mir::drop_unreachable_functions(mir, roots, made);
        if crate::diagnostics::timing::enabled() {
            let left = mir.funcs.len();
            eprintln!("timing {dropped} unreachable functions dropped, {left} left");
        }
    };
    drop_unreachable(mir, roots);
    t.lap("drop_unreachable_functions");
    t.functions(mir, "lowered");
    crate::mir::insert_null_checks(mir);
    t.lap("insert_null_checks");
    // (Before the others: they lose which fields code assigns.)
    crate::mir::resolve_flows(mir, roots);
    t.lap("resolve_flows");
    crate::mir::devirtualize_interfaces(mir);
    t.lap("devirtualize_interfaces");
    crate::mir::eliminate_bounds_checks_dataflow(mir);
    t.lap("eliminate_bounds_checks_dataflow");
    crate::mir::fold_constant_globals(mir);
    t.lap("fold_constant_globals");
    crate::mir::simplify_branches(mir);
    t.lap("simplify_branches");
    crate::mir::inline_small_functions(mir);
    t.lap("inline_small_functions");
    if crate::mir::devirtualize_interfaces(mir) {
        crate::mir::inline_small_functions(mir);
    }
    t.lap("devirtualize_interfaces 2");
    crate::mir::scalar_replace_aggregates(mir);
    t.lap("scalar_replace_aggregates");
    crate::mir::localize_dynamic_values(mir);
    t.lap("localize_dynamic_values");
    crate::mir::fold_constants(mir);
    crate::mir::simplify_branches(mir);
    t.lap("fold_constants");
    crate::mir::thread_states(mir);
    t.lap("thread_states");
    crate::mir::hoist_loop_invariants(mir);
    t.lap("hoist_loop_invariants");
    // `i++` lowers to `t = i; u = t + 1; i = u`: copy propagation leaves
    // `i = i + 1`, the form the narrowing passes recognize.
    crate::mir::propagate_copies(mir);
    t.lap("propagate_copies");
    use crate::diagnostics::timing::part;
    let narrowed = part("narrow_int_loops", || crate::mir::narrow_int_loops(mir));
    let (versioned, fallbacks) = part("version_int_loops", || crate::mir::version_int_loops(mir));
    let int_versions = part("version_int_params", || {
        crate::mir::version_int_params(mir, &fallbacks)
    });
    let changed = part("integer_arithmetic", || {
        crate::mir::integer_arithmetic(mir, &int_versions)
    });
    if changed || versioned || narrowed || !int_versions.is_empty() {
        part("fold_constants", || crate::mir::fold_constants(mir));
    }
    t.lap("integer passes");
    crate::mir::eliminate_bounds_checks(mir);
    t.lap("eliminate_bounds_checks");
    crate::mir::reuse_reads(mir);
    t.lap("reuse_reads");
    crate::mir::drop_store_checks(mir);
    t.lap("drop_store_checks");
    crate::mir::propagate_copies(mir);
    t.lap("propagate_copies 2");
    crate::mir::insert_null_checks(mir);
    t.lap("insert_null_checks 2");
    crate::mir::merge_blocks(mir);
    t.lap("merge_blocks");
    // (Last: for the interpreter, and out of the form the others look for.)
    crate::mir::gather_first_values(mir);
    t.lap("gather_first_values");
    crate::mir::copy_objects(mir);
    t.lap("copy_objects");
    crate::mir::arrange_blocks(mir);
    t.lap("arrange_blocks");
    // (Those inlined everywhere.)
    drop_unreachable(mir, roots);
    t.lap("drop_unreachable_functions 2");
    t.functions(mir, "optimized");
    crate::mir::census::report(mir);
}
