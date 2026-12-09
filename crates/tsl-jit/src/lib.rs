//! Native code generation with Cranelift (design doc 5.3).
//!
//! Every function is compiled. Calls to interpreted functions (when a
//! function could not be compiled) and dynamically dispatched calls go
//! through runtime helpers, which may run the interpreter. Strings, arrays,
//! objects and unions are handled inline or by runtime helpers provided by the
//! interpreter ([`HelperTable`]). Native functions use the platform calling
//! convention with the [`VmCtx`](tsl_runtime::native::VmCtx) pointer as their
//! first parameter; errors are reported through
//! [`VmCtx::pending`](tsl_runtime::native::VmCtx::pending) and every caller
//! returns as soon as it sees one. A trampoline per function adapts the
//! interpreter's raw-value calling convention.

mod translate;

use std::collections::HashMap;

use cranelift_codegen::{
    ir::{types, AbiParam, Signature},
    isa::CallConv,
    settings::{self, Configurable},
};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Linkage, Module};
use tsl_mir::{self as mir, Inst, MTy, Terminator};
use tsl_runtime::native::{Arg, Helper, HelperTable, NativeCode, NativeFn};

/// Errors while generating native code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JitError(pub String);

impl std::fmt::Display for JitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for JitError {}

/// Runtime helpers called by generated code.
pub(crate) struct Helpers {
    pub pow: FuncId,
    pub fmod: FuncId,
    pub fmodf: FuncId,
    pub f64_to_i32: FuncId,
    pub f64_to_i64: FuncId,
    /// Indexed by [`Helper`].
    pub rt: Vec<FuncId>,
}

extern "C" fn rt_pow(a: f64, b: f64) -> f64 {
    tsl_runtime::num::js_pow(a, b)
}
extern "C" fn rt_fmod(a: f64, b: f64) -> f64 {
    a % b
}
extern "C" fn rt_fmodf(a: f32, b: f32) -> f32 {
    a % b
}
extern "C" fn rt_f64_to_i32(x: f64) -> i32 {
    tsl_runtime::num::f64_to_i32(x)
}
extern "C" fn rt_f64_to_i64(x: f64) -> i64 {
    tsl_runtime::num::f64_to_i64(x)
}

/// The machine type of a MIR value type.
pub(crate) fn clif_ty(t: MTy) -> types::Type {
    match t {
        MTy::Bool => types::I8,
        MTy::I32 => types::I32,
        MTy::I64 | MTy::Str | MTy::Ref => types::I64,
        MTy::F32 => types::F32,
        MTy::F64 => types::F64,
    }
}

fn arg_ty(a: Arg) -> types::Type {
    match a {
        Arg::Ptr => types::I64,
        Arg::I32 => types::I32,
        Arg::F64 => types::F64,
    }
}

/// Compiled functions whose frames are recorded on the frame stack, so that
/// errors created while they are active get complete stack traces: those
/// that handle or throw errors, may call the interpreter (directly or
/// through a dynamically dispatched call), or call such a function.
fn on_frame_stack(prog: &mir::Program, ok: &[bool]) -> Vec<bool> {
    fn insts(f: &mir::Function) -> impl Iterator<Item = &Inst> {
        f.blocks.iter().flat_map(|b| &b.insts)
    }
    let mut r: Vec<bool> = prog
        .funcs
        .iter()
        .map(|f| {
            let handles = f
                .blocks
                .iter()
                .any(|b| b.handler.is_some() || matches!(b.term, Terminator::Throw(_)));
            handles
                || insts(f).any(|i| match i {
                    Inst::CallVirtual { .. }
                    | Inst::CallIface { .. }
                    | Inst::CallClosure { .. } => true,
                    Inst::Call { func, .. } => !ok[func.0 as usize],
                    _ => false,
                })
        })
        .collect();
    loop {
        let mut changed = false;
        for (i, f) in prog.funcs.iter().enumerate() {
            if r[i] {
                continue;
            }
            let calls =
                insts(f).any(|inst| matches!(inst, Inst::Call { func, .. } if r[func.0 as usize]));
            if calls {
                r[i] = true;
                changed = true;
            }
        }
        if !changed {
            return r;
        }
    }
}

fn signature(call_conv: CallConv, f: &mir::Function) -> Signature {
    let mut sig = Signature::new(call_conv);
    sig.params.push(AbiParam::new(types::I64));
    for &p in &f.params {
        sig.params
            .push(AbiParam::new(clif_ty(f.vars[p.0 as usize])));
    }
    if let Some(r) = f.ret {
        sig.returns.push(AbiParam::new(clif_ty(r)));
    }
    sig
}

/// Compiles the functions of `prog` that `select` chooses (by index and
/// name) to native code that calls the runtime through `rt`.
pub fn compile(
    prog: &mir::Program,
    rt: &HelperTable,
    select: &dyn Fn(u32, &str) -> bool,
) -> Result<NativeCode, JitError> {
    let ok: Vec<bool> = prog
        .funcs
        .iter()
        .enumerate()
        .map(|(i, f)| select(i as u32, &f.name))
        .collect();
    let reenter = on_frame_stack(prog, &ok);
    let mut flags = settings::builder();
    let set = |b: &mut settings::Builder, k: &str, v: &str| {
        b.set(k, v)
            .map_err(|e| JitError(format!("cranelift setting {k}: {e}")))
    };
    set(&mut flags, "opt_level", "speed")?;
    set(&mut flags, "use_colocated_libcalls", "false")?;
    set(&mut flags, "is_pic", "false")?;
    let isa = cranelift_native::builder()
        .map_err(|e| JitError(format!("unsupported host: {e}")))?
        .finish(settings::Flags::new(flags))
        .map_err(|e| JitError(format!("cranelift: {e}")))?;
    let call_conv = isa.default_call_conv();
    let mut builder = JITBuilder::with_isa(isa, default_libcall_names());
    builder.symbol("tsl_pow", rt_pow as *const u8);
    builder.symbol("tsl_fmod", rt_fmod as *const u8);
    builder.symbol("tsl_fmodf", rt_fmodf as *const u8);
    builder.symbol("tsl_f64_to_i32", rt_f64_to_i32 as *const u8);
    builder.symbol("tsl_f64_to_i64", rt_f64_to_i64 as *const u8);
    for &h in Helper::ALL {
        builder.symbol(h.symbol(), rt.get(h));
    }
    let mut module = JITModule::new(builder);

    let mut helper = |name: &str, params: &[types::Type], ret: types::Type| {
        let mut sig = Signature::new(call_conv);
        sig.params.extend(params.iter().map(|t| AbiParam::new(*t)));
        sig.returns.push(AbiParam::new(ret));
        module
            .declare_function(name, Linkage::Import, &sig)
            .map_err(|e| JitError(format!("declaring {name}: {e}")))
    };
    let helpers = Helpers {
        pow: helper("tsl_pow", &[types::F64, types::F64], types::F64)?,
        fmod: helper("tsl_fmod", &[types::F64, types::F64], types::F64)?,
        fmodf: helper("tsl_fmodf", &[types::F32, types::F32], types::F32)?,
        f64_to_i32: helper("tsl_f64_to_i32", &[types::F64], types::I32)?,
        f64_to_i64: helper("tsl_f64_to_i64", &[types::F64], types::I64)?,
        rt: Vec::new(),
    };
    let mut helpers = helpers;
    for &h in Helper::ALL {
        let mut sig = Signature::new(call_conv);
        sig.params
            .extend(h.params().iter().map(|a| AbiParam::new(arg_ty(*a))));
        if let Some(r) = h.ret() {
            sig.returns.push(AbiParam::new(arg_ty(r)));
        }
        let id = module
            .declare_function(h.symbol(), Linkage::Import, &sig)
            .map_err(|e| JitError(format!("declaring {}: {e}", h.symbol())))?;
        helpers.rt.push(id);
    }

    // Declare all compiled functions first so they can call each other.
    let mut ids: HashMap<u32, FuncId> = HashMap::new();
    for (i, f) in prog.funcs.iter().enumerate() {
        if !ok[i] {
            continue;
        }
        let sig = signature(call_conv, f);
        let id = module
            .declare_function(&format!("f{i}"), Linkage::Local, &sig)
            .map_err(|e| JitError(format!("declaring `{}`: {e}", f.name)))?;
        ids.insert(i as u32, id);
    }
    let mut ctx = module.make_context();
    let mut fctx = cranelift_frontend::FunctionBuilderContext::new();
    let mut trampolines: HashMap<u32, FuncId> = HashMap::new();
    for (i, f) in prog.funcs.iter().enumerate() {
        let Some(&id) = ids.get(&(i as u32)) else {
            continue;
        };
        ctx.func.signature = signature(call_conv, f);
        translate::function(
            &mut module,
            &mut ctx.func,
            &mut fctx,
            (i as u32, reenter[i]),
            f,
            &ids,
            &helpers,
        );
        module
            .define_function(id, &mut ctx)
            .map_err(|e| JitError(format!("compiling `{}`: {e:?}", f.name)))?;
        module.clear_context(&mut ctx);

        let mut tsig = Signature::new(call_conv);
        tsig.params.push(AbiParam::new(types::I64));
        tsig.params.push(AbiParam::new(types::I64));
        tsig.returns.push(AbiParam::new(types::I64));
        let tid = module
            .declare_function(&format!("t{i}"), Linkage::Local, &tsig)
            .map_err(|e| JitError(format!("declaring a trampoline: {e}")))?;
        ctx.func.signature = tsig;
        translate::trampoline(&mut module, &mut ctx.func, &mut fctx, f, id);
        module
            .define_function(tid, &mut ctx)
            .map_err(|e| JitError(format!("compiling a trampoline: {e:?}")))?;
        module.clear_context(&mut ctx);
        trampolines.insert(i as u32, tid);
    }
    module
        .finalize_definitions()
        .map_err(|e| JitError(format!("finalizing: {e}")))?;
    let mut entries: Vec<Option<NativeFn>> = vec![None; prog.funcs.len()];
    for (i, tid) in trampolines {
        let ptr = module.get_finalized_function(tid);
        // SAFETY: the trampoline was generated with the `NativeFn`
        // signature in the platform calling convention.
        entries[i as usize] = Some(unsafe { std::mem::transmute::<*const u8, NativeFn>(ptr) });
    }
    Ok(NativeCode {
        entries,
        owner: Box::new(JitOwner(Some(module))),
    })
}

/// Frees the executable memory when dropped.
struct JitOwner(Option<JITModule>);

impl Drop for JitOwner {
    fn drop(&mut self) {
        if let Some(m) = self.0.take() {
            // SAFETY: the code is only reachable through `NativeCode`, which
            // is being dropped.
            unsafe { m.free_memory() };
        }
    }
}
