//! Functions between native code and the rest.

use cranelift_codegen::{
    ir,
    ir::{types, InstBuilder},
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_jit::JITModule;
use cranelift_module::{FuncId, Module};
use tsl_mir as mir;
use tsl_runtime::native::ctx_offset;

use super::ctx::{from_raw, mem, to_raw};

/// `trampoline(ctx, args) -> raw`: loads the raw arguments, calls the
/// function and returns its raw result.
pub(crate) fn trampoline(
    module: &mut JITModule,
    func: &mut ir::Function,
    fctx: &mut FunctionBuilderContext,
    f: &mir::Function,
    target: FuncId,
) {
    let mut b = FunctionBuilder::new(func, fctx);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let (ctx, args) = {
        let p = b.block_params(entry);
        (p[0], p[1])
    };
    let mut vals = vec![ctx];
    for (i, p) in f.params.iter().enumerate() {
        let raw = b.ins().load(types::I64, mem(), args, (i * 8) as i32);
        let t = f.vars[p.0 as usize];
        vals.push(from_raw(&mut b, t, raw));
    }
    let fref = module.declare_func_in_func(target, b.func);
    let call = b.ins().call(fref, &vals);
    let result = b.inst_results(call).first().copied();
    let raw = match (f.ret, result) {
        (Some(t), Some(r)) => to_raw(&mut b, t, r),
        _ => b.ins().iconst(types::I64, 0),
    };
    b.ins().return_(&[raw]);
    b.seal_all_blocks();
    b.finalize(module.target_config());
}

/// The body of the stub through which generated code calls runtime helper
/// `helper`: records the stub's frame pointer in `VmCtx::exit_fp` (the
/// caller's frame pointer and return address follow from it), then calls
/// the helper with the same arguments.
pub(crate) fn exit_stub(
    module: &mut JITModule,
    func: &mut ir::Function,
    fctx: &mut FunctionBuilderContext,
    helper: FuncId,
) {
    let mut b = FunctionBuilder::new(func, fctx);
    let block = b.create_block();
    b.append_block_params_for_function_params(block);
    b.switch_to_block(block);
    let params = b.block_params(block).to_vec();
    let fp = b.ins().get_frame_pointer(types::I64);
    b.ins().store(mem(), fp, params[0], ctx_offset::EXIT_FP);
    let callee = module.declare_func_in_func(helper, b.func);
    let call = b.ins().call(callee, &params);
    let results = b.inst_results(call).to_vec();
    b.ins().return_(&results);
    b.seal_all_blocks();
    b.finalize(module.target_config());
}
