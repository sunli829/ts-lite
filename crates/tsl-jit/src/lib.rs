//! Native code generation with Cranelift (design doc 5.3).
//!
//! Functions are compiled ahead of time or on their first call, in batches:
//! a function together with the not yet compiled functions it calls
//! directly, so that direct calls stay direct. Calls to interpreted
//! functions and dynamically dispatched calls go through runtime helpers,
//! which may compile the callee or run the interpreter. Strings, arrays,
//! objects and unions are handled inline or by runtime helpers provided by the
//! interpreter ([`HelperTable`]). Native functions use the platform calling
//! convention with the [`VmCtx`](tsl_runtime::native::VmCtx) pointer as their
//! first parameter; errors are reported through
//! [`VmCtx::pending`](tsl_runtime::native::VmCtx::pending) and every caller
//! returns as soon as it sees one. A trampoline per function adapts the
//! interpreter's raw-value calling convention.

mod translate;

use tsl_diagnostics::map::{HashMap, HashSet};

use cranelift_codegen::{
    ir::{types, AbiParam, Signature},
    isa::CallConv,
    settings::{self, Configurable},
};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Linkage, Module};
use tsl_mir::{self as mir, Inst, MTy};
use tsl_runtime::native::{
    Arg, Compiled, Compiler, Helper, HelperTable, NativeCode, NativeFn, StackMap,
};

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
    /// Emit fuel checks (design doc 6.7).
    pub limits: bool,
    /// Allocate objects inline (off under `gc_stress`, which collects at
    /// every allocation).
    pub inline_alloc: bool,
    /// Size and "has reference fields" of each class's objects.
    pub classes: Vec<(u32, bool)>,
    /// The non-zero words of each class's new objects
    /// ([`mir::ClassLayout::initial_words`]).
    pub class_init: Vec<Vec<(u32, u64)>>,
    /// Whether closure function `i` has any reference captures (needs GC scan).
    pub closure_scan: Vec<bool>,
    /// The program's checked cast targets.
    pub casts: Vec<mir::CastTarget>,
    /// Dispatch table dimensions (compile-time constants of `prog`).
    pub n_classes: u32,
    pub vt_stride: u32,
    pub n_ifaces: u32,
    /// Whether function `i` is a leaf function that can never fail (set
    /// `VmCtx::pending`).
    pub no_fail: Vec<bool>,
    /// Whether function `i` (and everything it calls directly) can never
    /// allocate or trigger garbage collection.
    pub no_gc: Vec<bool>,
    /// Signature code of each MIR function (matches [`sig_code`]).
    pub func_sigs: Vec<u32>,
    /// For interface methods with 1..=4 implementing classes: `(class, func)`.
    pub iface_targets: HashMap<(u32, u32), Vec<(u32, u32)>>,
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

fn insts(f: &mir::Function) -> impl Iterator<Item = &Inst> {
    f.blocks.iter().flat_map(|b| &b.insts)
}

/// A code for the native signature `(ctx, params) -> ret` (the types as
/// produced by [`clif_ty`]); 0 when there are more than 8 parameters.
/// Indirect calls compare it with the callee's code before calling the
/// callee's code directly.
pub(crate) fn sig_code(params: &[types::Type], ret: Option<types::Type>) -> u32 {
    fn code(t: types::Type) -> u32 {
        match t {
            types::I8 => 1,
            types::I32 => 2,
            types::I64 => 3,
            types::F32 => 4,
            types::F64 => 5,
            _ => unreachable!("not a value type: {t}"),
        }
    }
    if params.len() > 8 {
        return 0;
    }
    let mut c = 1 << 31 | (params.len() as u32) << 27 | ret.map_or(0, code);
    for (i, &p) in params.iter().enumerate() {
        c |= code(p) << (3 + 3 * i);
    }
    c
}

/// The calling convention between compiled TypeScript functions.
///
/// On Windows x86_64 we prefer `SystemV` over `WindowsFastcall` because it has
/// more argument registers, fewer callee-saved registers (no callee-saved XMM),
/// and no shadow space. On all other targets (Linux, macOS x86_64/ARM64, etc.)
/// we use the platform's native calling convention (e.g., `AppleAarch64` on
/// Apple Silicon, `SystemV` on Linux/macOS x86_64). Code called from Rust
/// (trampolines) and Rust helpers always use `platform`.
pub(crate) fn internal_call_conv(platform: CallConv) -> CallConv {
    if platform == CallConv::WindowsFastcall {
        CallConv::SystemV
    } else {
        platform
    }
}

/// The signature of a compiled function ([`internal_call_conv`]).
fn signature(platform: CallConv, f: &mir::Function) -> Signature {
    let mut sig = Signature::new(internal_call_conv(platform));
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

/// Native code for the functions of `prog` that `select` chooses (by index
/// and name), calling the runtime through `rt`: all compiled now, or each
/// on its first call when `lazy`.
pub fn compile(
    prog: &mir::Program,
    rt: &HelperTable,
    select: &dyn Fn(u32, &str) -> bool,
    lazy: bool,
    limits: bool,
    inline_alloc: bool,
    tier_calls: u32,
) -> Result<NativeCode, JitError> {
    let mut jit = Jit::new(prog.clone(), rt, select, limits, inline_alloc)?;
    jit.with_callees = tier_calls == 0;
    let n = prog.funcs.len();
    let ready = if lazy {
        Vec::new()
    } else {
        let all: Vec<u32> = (0..n as u32).collect();
        jit.compile_batch(&all)?
    };
    // Functions with loops are compiled on their first call (a long loop
    // would otherwise stay interpreted); the others after `tier_calls`
    // calls from interpreted code or the host.
    let tier = prog
        .funcs
        .iter()
        .map(|f| if has_loop(f) { 0 } else { tier_calls })
        .collect();
    Ok(NativeCode::new(n, Box::new(jit), ready, lazy, tier))
}

/// Whether the control-flow graph of `f` has a cycle (or an exception
/// handler, which may loop back).
fn has_loop(f: &mir::Function) -> bool {
    let n = f.blocks.len();
    // 0: not visited, 1: on the DFS stack, 2: done.
    let mut state = vec![0u8; n];
    let mut stack: Vec<(usize, usize)> = Vec::new();
    if n == 0 {
        return false;
    }
    let succ = |b: usize| -> Vec<usize> {
        let block = &f.blocks[b];
        let mut out = match &block.term {
            mir::Terminator::Jump(t) => vec![t.0 as usize],
            mir::Terminator::Branch { then, else_, .. } => vec![then.0 as usize, else_.0 as usize],
            _ => Vec::new(),
        };
        if let Some((h, _)) = block.handler {
            out.push(h.0 as usize);
        }
        out
    };
    state[0] = 1;
    stack.push((0, 0));
    while let Some(&mut (b, ref mut i)) = stack.last_mut() {
        let next = succ(b);
        if *i < next.len() {
            let s = next[*i];
            *i += 1;
            match state[s] {
                1 => return true,
                0 => {
                    state[s] = 1;
                    stack.push((s, 0));
                }
                _ => {}
            }
        } else {
            state[b] = 2;
            stack.pop();
        }
    }
    false
}

/// A function defined in a batch: its index, trampoline, code size, stack maps
/// and source location table.
type Defined = (u32, FuncId, usize, Vec<StackMap>, Vec<(u32, u32)>);

/// The native functions generated code calls directly (see
/// [`Jit::callable`]), by MIR function.
pub(crate) struct Callable<'a> {
    ids: &'a [FuncId],
    callable: &'a [bool],
}

impl Callable<'_> {
    pub fn get(&self, func: u32) -> Option<FuncId> {
        self.contains(func).then(|| self.ids[func as usize])
    }

    pub fn contains(&self, func: u32) -> bool {
        self.callable[func as usize]
    }
}

/// The code generator of one program.
pub struct Jit {
    prog: mir::Program,
    module: Option<JITModule>,
    call_conv: CallConv,
    helpers: Helpers,
    /// Declared native function of every MIR function.
    ids: Vec<FuncId>,
    selected: Vec<bool>,
    compiled: Vec<bool>,
    /// The functions compiled code calls directly: the compiled ones and
    /// those of the batch being compiled.
    callable: Vec<bool>,
    /// A batch also compiles the functions its roots call directly
    /// (transitively). Off with tiered compilation: callees are compiled
    /// when they become hot themselves.
    with_callees: bool,
    /// A batch failed; nothing more is compiled.
    broken: bool,
    ctx: cranelift_codegen::Context,
    fctx: cranelift_frontend::FunctionBuilderContext,
}

impl Jit {
    /// Prepares code generation for `prog`; compiles nothing yet.
    pub fn new(
        prog: mir::Program,
        rt: &HelperTable,
        select: &dyn Fn(u32, &str) -> bool,
        limits: bool,
        inline_alloc: bool,
    ) -> Result<Self, JitError> {
        let mut flags = settings::builder();
        let set = |b: &mut settings::Builder, k: &str, v: &str| {
            b.set(k, v)
                .map_err(|e| JitError(format!("cranelift setting {k}: {e}")))
        };
        set(&mut flags, "opt_level", "speed")?;
        // Stack traces follow the frame pointer chain.
        set(&mut flags, "preserve_frame_pointers", "true")?;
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
        let n_classes = prog.classes.len() as u32;
        let vt_stride = mir::table_stride(prog.classes.iter().map(|c| c.vtable.len()));
        let n_ifaces = prog.n_ifaces;
        let no_fail: Vec<bool> = prog
            .funcs
            .iter()
            .map(|f| !limits && translate::is_no_fail(f))
            .collect();
        let no_gc = translate::compute_no_gc(&prog, limits);
        let func_sigs: Vec<u32> = prog
            .funcs
            .iter()
            .map(|f| {
                let params: Vec<types::Type> = f
                    .params
                    .iter()
                    .map(|p| clif_ty(f.vars[p.0 as usize]))
                    .collect();
                sig_code(&params, f.ret.map(clif_ty))
            })
            .collect();
        let mut iface_targets: HashMap<(u32, u32), Vec<(u32, u32)>> = HashMap::default();
        // (Built-in types have no class id to compare: they take the
        // runtime lookup.)
        for t in prog
            .itables
            .iter()
            .filter(|t| (t.class as usize) < prog.classes.len())
        {
            for (m, &fid) in t.methods.iter().enumerate() {
                iface_targets
                    .entry((t.iface, m as u32))
                    .or_default()
                    .push((t.class, fid.0));
            }
        }
        iface_targets.retain(|_, v| !v.is_empty() && v.len() <= 4);

        let mut helpers = Helpers {
            pow: helper("tsl_pow", &[types::F64, types::F64], types::F64)?,
            fmod: helper("tsl_fmod", &[types::F64, types::F64], types::F64)?,
            fmodf: helper("tsl_fmodf", &[types::F32, types::F32], types::F32)?,
            f64_to_i32: helper("tsl_f64_to_i32", &[types::F64], types::I32)?,
            f64_to_i64: helper("tsl_f64_to_i64", &[types::F64], types::I64)?,
            rt: Vec::new(),
            limits,
            inline_alloc,
            classes: prog
                .classes
                .iter()
                .map(|c| (c.size, !c.ptr_offsets.is_empty()))
                .collect(),
            class_init: prog.classes.iter().map(|c| c.initial_words()).collect(),
            closure_scan: prog
                .funcs
                .iter()
                .map(|f| f.captures.as_ref().is_some_and(|c| c.iter().any(|&r| r)))
                .collect(),
            casts: prog.casts.clone(),
            n_classes,
            vt_stride,
            n_ifaces,
            no_fail,
            no_gc,
            func_sigs,
            iface_targets,
        };
        // Generated code calls each helper through a stub that records its
        // frame pointer in `VmCtx::exit_fp`, so that the runtime can find
        // the native frames (stack traces).
        let mut sctx = module.make_context();
        let mut sfctx = cranelift_frontend::FunctionBuilderContext::new();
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
            if !h.takes_ctx() {
                // No exit stub: it records the frame in the context.
                helpers.rt.push(id);
                continue;
            }
            let stub = module
                .declare_function(&format!("x_{}", h.symbol()), Linkage::Local, &sig)
                .map_err(|e| JitError(format!("declaring a stub: {e}")))?;
            sctx.func.signature = sig;
            translate::exit_stub(&mut module, &mut sctx.func, &mut sfctx, id);
            let defined = module
                .define_function(stub, &mut sctx)
                .map_err(|e| JitError(format!("compiling a stub: {e:?}")));
            module.clear_context(&mut sctx);
            defined?;
            helpers.rt.push(stub);
        }

        // Declare every function up front; only compiled ones are defined.
        let mut ids = Vec::with_capacity(prog.funcs.len());
        for (i, f) in prog.funcs.iter().enumerate() {
            let sig = signature(call_conv, f);
            let id = module
                .declare_function(&format!("f{i}"), Linkage::Local, &sig)
                .map_err(|e| JitError(format!("declaring `{}`: {e}", f.name)))?;
            ids.push(id);
        }
        let n = prog.funcs.len();
        let selected = prog
            .funcs
            .iter()
            .enumerate()
            .map(|(i, f)| select(i as u32, &f.name))
            .collect();
        let ctx = module.make_context();
        Ok(Self {
            prog,
            module: Some(module),
            call_conv,
            helpers,
            ids,
            selected,
            compiled: vec![false; n],
            callable: vec![false; n],
            with_callees: true,
            broken: false,
            ctx,
            fctx: cranelift_frontend::FunctionBuilderContext::new(),
        })
    }

    /// Compiles `roots` and the not yet compiled functions they call
    /// directly (transitively); returns the trampolines of the new ones.
    pub fn compile_batch(&mut self, roots: &[u32]) -> Result<Vec<Compiled>, JitError> {
        let mut in_batch = HashSet::default();
        let mut batch = Vec::new();
        let mut stack = roots.to_vec();
        while let Some(f) = stack.pop() {
            let i = f as usize;
            if self.compiled[i] || !self.selected[i] || !in_batch.insert(f) {
                continue;
            }
            batch.push(f);
            if !self.with_callees {
                continue;
            }
            for inst in insts(&self.prog.funcs[i]) {
                match inst {
                    Inst::Call { func, .. } => stack.push(func.0),
                    Inst::CallIface { iface, method, .. } => {
                        if let Some(targets) = self.helpers.iface_targets.get(&(*iface, *method)) {
                            for &(_, fid) in targets {
                                stack.push(fid);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if batch.is_empty() {
            return Ok(Vec::new());
        }
        batch.sort_unstable();
        // (The batch's functions call each other and the compiled ones
        // directly.)
        for &f in &batch {
            self.callable[f as usize] = true;
        }
        let result = self.define_batch(&batch);
        if result.is_err() {
            self.broken = true;
        }
        let trampolines = result?;
        let module = self.module.as_mut().expect("module");
        module
            .finalize_definitions()
            .map_err(|e| JitError(format!("finalizing: {e}")))?;
        let mut ready = Vec::with_capacity(trampolines.len());
        for (f, tid, code_len, stack_maps, src_locs) in trampolines {
            let ptr = module.get_finalized_function(tid);
            let func = &self.prog.funcs[f as usize];
            let params: Vec<types::Type> = func
                .params
                .iter()
                .map(|p| clif_ty(func.vars[p.0 as usize]))
                .collect();
            ready.push(Compiled {
                func: f,
                // SAFETY: the trampoline was generated with the `NativeFn`
                // signature in the platform calling convention.
                entry: unsafe { std::mem::transmute::<*const u8, NativeFn>(ptr) },
                direct: module.get_finalized_function(self.ids[f as usize]),
                sig: sig_code(&params, func.ret.map(clif_ty)),
                code_len,
                stack_maps,
                src_locs,
            });
            self.compiled[f as usize] = true;
        }
        Ok(ready)
    }

    fn define_batch(&mut self, batch: &[u32]) -> Result<Vec<Defined>, JitError> {
        let ids = &Callable {
            ids: &self.ids,
            callable: &self.callable,
        };
        let module = self.module.as_mut().expect("module");
        let ctx = &mut self.ctx;
        let fctx = &mut self.fctx;
        let mut trampolines = Vec::with_capacity(batch.len());
        for &i in batch {
            let f = &self.prog.funcs[i as usize];
            let id = self.ids[i as usize];
            ctx.func.signature = signature(self.call_conv, f);
            if std::env::var_os("TSL_MIR_DUMP").is_some() {
                eprintln!(
                    "; MIR {}
{f:#?}",
                    f.name
                );
            }
            translate::function(module, &mut ctx.func, fctx, i, f, ids, &self.helpers);
            if std::env::var_os("TSL_JIT_DUMP").is_some() {
                eprintln!(
                    "; {}
{}",
                    f.name,
                    ctx.func.display()
                );
            }
            let asm = std::env::var_os("TSL_JIT_ASM").is_some();
            if asm {
                ctx.set_disasm(true);
            }
            let defined = module
                .define_function(id, ctx)
                .map_err(|e| JitError(format!("compiling `{}`: {e:?}", f.name)));
            if asm {
                if let Some(cc) = ctx.compiled_code() {
                    eprintln!(
                        "; asm {}
{}",
                        f.name,
                        cc.vcode.as_deref().unwrap_or("")
                    );
                }
            }
            let code_len = ctx
                .compiled_code()
                .map_or(0, |c| c.code_info().total_size as usize);
            let stack_maps = ctx.compiled_code().map_or(Vec::new(), |c| {
                c.buffer
                    .user_stack_maps()
                    .iter()
                    .map(|(ret, span, map)| StackMap {
                        ret: *ret,
                        span: *span,
                        offsets: map.entries().map(|(_, off)| off).collect(),
                    })
                    .collect()
            });
            let base_srcloc = ctx.func.params.base_srcloc();
            let src_locs = ctx.compiled_code().map_or(Vec::new(), |c| {
                let mut out: Vec<(u32, u32)> = Vec::new();
                for s in c.buffer.get_srclocs_sorted() {
                    let bits = if s.loc.is_abs() {
                        s.loc.as_abs().bits()
                    } else {
                        s.loc.relocate(base_srcloc).bits()
                    };
                    if bits != 0 && bits != u32::MAX && out.last().is_none_or(|&(_, p)| p != bits) {
                        out.push((s.start, bits));
                    }
                }
                out
            });
            module.clear_context(ctx);
            defined?;

            let mut tsig = Signature::new(self.call_conv);
            tsig.params.push(AbiParam::new(types::I64));
            tsig.params.push(AbiParam::new(types::I64));
            tsig.returns.push(AbiParam::new(types::I64));
            let tid = module
                .declare_function(&format!("t{i}"), Linkage::Local, &tsig)
                .map_err(|e| JitError(format!("declaring a trampoline: {e}")))?;
            ctx.func.signature = tsig;
            translate::trampoline(module, &mut ctx.func, fctx, f, id);
            let defined = module
                .define_function(tid, ctx)
                .map_err(|e| JitError(format!("compiling a trampoline: {e:?}")));
            module.clear_context(ctx);
            defined?;
            trampolines.push((i, tid, code_len, stack_maps, src_locs));
        }
        Ok(trampolines)
    }
}

impl Compiler for Jit {
    fn compile(&mut self, func: u32) -> Vec<Compiled> {
        if self.broken {
            return Vec::new();
        }
        // A failed batch stays interpreted (and stops compilation).
        self.compile_batch(&[func]).unwrap_or_default()
    }
}

impl Drop for Jit {
    fn drop(&mut self) {
        if let Some(m) = self.module.take() {
            // SAFETY: the code is only reachable through the `NativeCode`
            // that owns this compiler, which is being dropped.
            unsafe { m.free_memory() };
        }
    }
}
