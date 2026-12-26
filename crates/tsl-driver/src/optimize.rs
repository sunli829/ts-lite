//! The optimization passes, in order.

use tsl_mir::{FuncId, Program};

use crate::timings::Timings;

/// Optimizes `mir`. Functions may move: `roots`, those the host calls, are
/// updated.
pub(crate) fn optimize(mir: &mut Program, roots: &mut [FuncId], t: &mut Timings) {
    let drop_unreachable = |mir: &mut Program, roots: &mut [FuncId]| {
        let dropped = tsl_mir::drop_unreachable_functions(mir, roots);
        if tsl_diagnostics::timing::enabled() {
            let left = mir.funcs.len();
            eprintln!("timing {dropped} unreachable functions dropped, {left} left");
        }
    };
    drop_unreachable(mir, roots);
    t.lap("drop_unreachable_functions");
    t.functions(mir, "lowered");
    tsl_mir::insert_null_checks(mir);
    t.lap("insert_null_checks");
    // (Before the others: they lose which fields code assigns.)
    tsl_mir::resolve_flows(mir, roots);
    t.lap("resolve_flows");
    tsl_mir::devirtualize_interfaces(mir);
    t.lap("devirtualize_interfaces");
    tsl_mir::eliminate_bounds_checks_dataflow(mir);
    t.lap("eliminate_bounds_checks_dataflow");
    tsl_mir::simplify_branches(mir);
    t.lap("simplify_branches");
    tsl_mir::inline_small_functions(mir);
    t.lap("inline_small_functions");
    if tsl_mir::devirtualize_interfaces(mir) {
        tsl_mir::inline_small_functions(mir);
    }
    t.lap("devirtualize_interfaces 2");
    tsl_mir::scalar_replace_aggregates(mir);
    t.lap("scalar_replace_aggregates");
    tsl_mir::localize_dynamic_values(mir);
    t.lap("localize_dynamic_values");
    tsl_mir::fold_constants(mir);
    t.lap("fold_constants");
    tsl_mir::hoist_loop_invariants(mir);
    t.lap("hoist_loop_invariants");
    // `i++` lowers to `t = i; u = t + 1; i = u`: copy propagation leaves
    // `i = i + 1`, the form the narrowing passes recognize.
    tsl_mir::propagate_copies(mir);
    t.lap("propagate_copies");
    use tsl_diagnostics::timing::part;
    let narrowed = part("narrow_int_loops", || tsl_mir::narrow_int_loops(mir));
    let (versioned, fallbacks) = part("version_int_loops", || tsl_mir::version_int_loops(mir));
    let int_versions = part("version_int_params", || {
        tsl_mir::version_int_params(mir, &fallbacks)
    });
    let changed = part("integer_arithmetic", || {
        tsl_mir::integer_arithmetic(mir, &int_versions)
    });
    if changed || versioned || narrowed || !int_versions.is_empty() {
        part("fold_constants", || tsl_mir::fold_constants(mir));
    }
    t.lap("integer passes");
    tsl_mir::eliminate_bounds_checks(mir);
    t.lap("eliminate_bounds_checks");
    tsl_mir::propagate_copies(mir);
    t.lap("propagate_copies 2");
    tsl_mir::insert_null_checks(mir);
    t.lap("insert_null_checks 2");
    tsl_mir::merge_blocks(mir);
    t.lap("merge_blocks");
    // (Those inlined everywhere.)
    drop_unreachable(mir, roots);
    t.lap("drop_unreachable_functions 2");
    t.functions(mir, "optimized");
    tsl_mir::census::report(mir);
}
