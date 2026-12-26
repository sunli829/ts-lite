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

use cranelift_codegen::{
    ir::{types, AbiParam, Signature},
    isa::CallConv,
    settings::{self, Configurable},
};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Linkage, Module};
use tsl_diagnostics::map::{HashMap, HashSet};
use tsl_mir::{self as mir, Inst, MTy, Packed, PackedFuncs};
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
    /// The program's checked cast targets that are primitives.
    pub casts: Vec<Option<mir::PrimKind>>,
    /// Dispatch table dimensions (compile-time constants of `prog`).
    pub n_classes: u32,
    pub vt_stride: u32,
    /// Whether function `i` is a leaf function that can never fail (set
    /// `VmCtx::pending`). (This and those below: of the callable ones.)
    pub no_fail: Vec<bool>,
    /// Whether function `i` (and everything it calls directly) can never
    /// allocate or trigger garbage collection.
    pub no_gc: Vec<bool>,
    /// Signature code of each MIR function (matches [`sig_code`]).
    pub func_sigs: Vec<u32>,
    /// For interface methods with 1..=4 implementing classes: `(class, func)`.
    pub iface_targets: HashMap<(u32, u32), Vec<(u32, u32)>>,
    /// By interface, how many methods its itables list (their fields come
    /// after them, see `VmCtx::itables`).
    pub iface_methods: Vec<u32>,
    /// By class, the classes whose objects are instances of it.
    pub instances: Vec<Vec<u32>>,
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

/// The [`sig_code`] of `f`.
fn func_sig(f: &mir::Function) -> u32 {
    let params: Vec<types::Type> = f
        .params
        .iter()
        .map(|p| clif_ty(f.vars[p.0 as usize]))
        .collect();
    sig_code(&params, f.ret.map(clif_ty))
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

/// Which functions are compiled, by index and name.
pub type Select<'a> = &'a dyn Fn(u32, &str) -> bool;

/// How a program is compiled ([`compile`]).
pub struct Config<'a> {
    /// The functions compiled (all when `None`).
    pub select: Option<Select<'a>>,
    /// Whether a function is compiled when it is called often, instead of
    /// all of them now.
    pub lazy: bool,
    /// Whether to check interrupts and limits.
    pub limits: bool,
    /// Whether to allocate inline.
    pub inline_alloc: bool,
    /// Calls from interpreted code or the host before a function is
    /// compiled (`lazy`).
    pub tier_calls: u32,
    /// Rounds of a function's loops before the interpreter goes on in
    /// native code ([`NativeCode::entry_at`]).
    pub loop_rounds: u32,
}

/// Native code for the functions of `prog`, calling the runtime through
/// `rt`.
pub fn compile(
    prog: &Packed,
    rt: &HelperTable,
    config: &Config<'_>,
) -> Result<NativeCode, JitError> {
    let mut jit = Jit::new(prog, rt, config.select, config.limits, config.inline_alloc)?;
    jit.with_callees = config.tier_calls == 0;
    let n = prog.funcs.len();
    let ready = if config.lazy {
        Vec::new()
    } else {
        let all: Vec<u32> = (0..n as u32).collect();
        jit.compile_batch(&all)?
    };
    Ok(NativeCode::new(
        n,
        Box::new(jit),
        ready,
        config.lazy,
        config.tier_calls,
        config.loop_rounds,
    ))
}

/// Functions are not entered at a loop when more instructions than this
/// follow (the top-level code of a large program is all its modules in one
/// function, whose loops are not worth compiling the rest for).
const LARGE_REST: usize = 5000;

/// A function defined in a batch: its index, trampoline, code size, stack maps
/// and source location table.
type Defined = (u32, FuncId, usize, Vec<StackMap>, Vec<(u32, u32)>);

/// The native functions generated code calls directly (see
/// [`Jit::callable`]), by MIR function.
pub(crate) struct Callable<'a> {
    ids: &'a [Option<FuncId>],
    callable: &'a [bool],
}

impl Callable<'_> {
    pub fn get(&self, func: u32) -> Option<FuncId> {
        self.ids[func as usize].filter(|_| self.contains(func))
    }

    pub fn contains(&self, func: u32) -> bool {
        self.callable[func as usize]
    }
}

/// The code generator of one program.
pub struct Jit {
    funcs: std::sync::Arc<PackedFuncs>,
    /// The program's files, for [`perf_map`] (empty when it is off).
    source_files: Vec<String>,
    module: Option<JITModule>,
    call_conv: CallConv,
    helpers: Helpers,
    /// The native functions of the MIR functions declared so far.
    ids: Vec<Option<FuncId>>,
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
        packed: &Packed,
        rt: &HelperTable,
        select: Option<Select<'_>>,
        limits: bool,
        inline_alloc: bool,
    ) -> Result<Self, JitError> {
        let mut flags = settings::builder();
        let set = |b: &mut settings::Builder, k: &str, v: &str| {
            b.set(k, v)
                .map_err(|e| JitError(format!("cranelift setting {k}: {e}")))
        };
        set(&mut flags, "opt_level", "speed")?;
        // (The verifier checks what this crate makes: for its tests.)
        let verify = if cfg!(debug_assertions) {
            "true"
        } else {
            "false"
        };
        set(&mut flags, "enable_verifier", verify)?;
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
        let prog = &packed.prog;
        let n_classes = prog.classes.len() as u32;
        let vt_stride = mir::table_stride(prog.classes.iter().map(|c| c.vtable.len()));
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
        // (The itables of an interface list the same methods.)
        let mut iface_methods = vec![0; prog.n_ifaces as usize];
        for t in &prog.itables {
            iface_methods[t.iface as usize] = t.methods.len() as u32;
        }
        iface_targets.retain(|_, v| !v.is_empty() && v.len() <= 4);

        let funcs = packed.funcs.clone();
        let n = funcs.len();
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
            closure_scan: funcs.info().iter().map(|f| f.captures_refs).collect(),
            casts: prog
                .casts
                .iter()
                .map(|c| match c {
                    mir::CastTarget::Prim(k) => Some(*k),
                    _ => None,
                })
                .collect(),
            n_classes,
            vt_stride,
            no_fail: vec![false; n],
            no_gc: vec![false; n],
            func_sigs: vec![0; n],
            iface_targets,
            iface_methods,
            instances: mir::instances(&prog.classes),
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
            translate::stubs::exit_stub(&mut module, &mut sctx.func, &mut sfctx, id);
            let defined = module
                .define_function(stub, &mut sctx)
                .map_err(|e| JitError(format!("compiling a stub: {e:?}")));
            module.clear_context(&mut sctx);
            defined?;
            helpers.rt.push(stub);
        }

        let selected = match select {
            Some(select) => (0..n as u32)
                .map(|i| select(i, &funcs.get(i).name))
                .collect(),
            None => vec![true; n],
        };
        let ctx = module.make_context();
        Ok(Self {
            funcs,
            source_files: match std::env::var_os("TSL_PERF_MAP") {
                Some(_) => prog.source_files.clone(),
                None => Vec::new(),
            },
            module: Some(module),
            call_conv,
            helpers,
            ids: vec![None; n],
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
        let mut batch: Vec<(u32, mir::Function)> = Vec::new();
        let mut stack = roots.to_vec();
        while let Some(f) = stack.pop() {
            let i = f as usize;
            if self.compiled[i] || !self.selected[i] || !in_batch.insert(f) {
                continue;
            }
            let func = self.funcs.get(f);
            let callees = insts(&func).filter(|_| self.with_callees);
            for inst in callees {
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
            batch.push((f, func));
        }
        if batch.is_empty() {
            return Ok(Vec::new());
        }
        batch.sort_unstable_by_key(|b| b.0);
        // (The batch's functions call each other and the compiled ones
        // directly.)
        let module = self.module.as_mut().expect("module");
        for (i, f) in &batch {
            let id = module
                .declare_function(
                    &format!("f{i}"),
                    Linkage::Local,
                    &signature(self.call_conv, f),
                )
                .map_err(|e| JitError(format!("declaring `{}`: {e}", f.name)))?;
            let i = *i as usize;
            self.ids[i] = Some(id);
            self.callable[i] = true;
            self.helpers.func_sigs[i] = func_sig(f);
            self.helpers.no_fail[i] = !self.helpers.limits && translate::analysis::is_no_fail(f);
        }
        if !self.helpers.limits {
            let no_gc = &mut self.helpers.no_gc;
            translate::analysis::compute_no_gc(&batch, &self.callable, no_gc);
        }
        let result = self.define_batch(&batch, None);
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
            let id = self.ids[f as usize].expect("declared");
            perf_map(module.get_finalized_function(id), code_len, || {
                place_name(&self.funcs.get(f), &self.source_files)
            });
            ready.push(Compiled {
                func: f,
                // SAFETY: the trampoline was generated with the `NativeFn`
                // signature in the platform calling convention.
                entry: unsafe { std::mem::transmute::<*const u8, NativeFn>(ptr) },
                direct: module.get_finalized_function(id),
                sig: self.helpers.func_sigs[f as usize],
                code_len,
                stack_maps,
                src_locs,
            });
            self.compiled[f as usize] = true;
        }
        Ok(ready)
    }

    /// Compiles `f`, the rest of function `func`.
    fn compile_rest(&mut self, func: u32, f: mir::Function) -> Result<Compiled, JitError> {
        let module = self.module.as_mut().expect("module");
        let id = module
            .declare_anonymous_function(&signature(self.call_conv, &f))
            .map_err(|e| JitError(format!("declaring `{}`: {e}", f.name)))?;
        let mut done = self.define_batch(&[(func, f)], Some(id))?;
        let (func, tid, code_len, stack_maps, src_locs) = done.remove(0);
        let module = self.module.as_mut().expect("module");
        module
            .finalize_definitions()
            .map_err(|e| JitError(format!("finalizing: {e}")))?;
        let ptr = module.get_finalized_function(tid);
        perf_map(module.get_finalized_function(id), code_len, || {
            let name = place_name(&self.funcs.get(func), &self.source_files);
            format!("{name} (loop)")
        });
        Ok(Compiled {
            func,
            // SAFETY: as in `compile_batch`.
            entry: unsafe { std::mem::transmute::<*const u8, NativeFn>(ptr) },
            direct: module.get_finalized_function(id),
            sig: 0,
            code_len,
            stack_maps,
            src_locs,
        })
    }

    /// Generates the code of `batch`; with `rest`, of the rest of a function,
    /// declared as `rest`.
    fn define_batch(
        &mut self,
        batch: &[(u32, mir::Function)],
        rest: Option<FuncId>,
    ) -> Result<Vec<Defined>, JitError> {
        let ids = &Callable {
            ids: &self.ids,
            callable: &self.callable,
        };
        let module = self.module.as_mut().expect("module");
        let ctx = &mut self.ctx;
        let fctx = &mut self.fctx;
        let mut trampolines = Vec::with_capacity(batch.len());
        for &(i, ref f) in batch {
            // (The rest of a function is not one that code calls.)
            let id = match rest {
                Some(id) => id,
                None => self.ids[i as usize].expect("declared"),
            };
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
                .declare_anonymous_function(&tsig)
                .map_err(|e| JitError(format!("declaring a trampoline: {e}")))?;
            ctx.func.signature = tsig;
            translate::stubs::trampoline(module, &mut ctx.func, fctx, f, id);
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

    fn compile_from(&mut self, func: u32, block: u32, live: &[u32]) -> Option<Compiled> {
        if self.broken || !self.selected[func as usize] {
            return None;
        }
        let live: Vec<mir::Var> = live.iter().map(|v| mir::Var(*v)).collect();
        let f = mir::osr::enter_at(&self.funcs.get(func), block, &live);
        if insts(&f).count() > LARGE_REST {
            return None;
        }
        self.compile_rest(func, f).ok()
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
/// The name of `f` and where it is declared.
fn place_name(f: &mir::Function, files: &[String]) -> String {
    let file = files.get(f.source.file as usize).map_or("?", |s| s);
    let file = file.rsplit(['/', '\\']).next().unwrap_or(file);
    format!("{} {file}:{}", f.name, f.source.line)
}

/// With `TSL_PERF_MAP` set, names the code at `at` for profilers (samply,
/// `perf`): a line of `/tmp/perf-<process id>.map`.
fn perf_map(at: *const u8, len: usize, name: impl FnOnce() -> String) {
    use std::{io::Write, sync::OnceLock};
    static MAP: OnceLock<Option<std::fs::File>> = OnceLock::new();
    let map = MAP.get_or_init(|| {
        std::env::var_os("TSL_PERF_MAP")?;
        let path = format!("/tmp/perf-{}.map", std::process::id());
        std::fs::File::create(path).ok()
    });
    if let Some(mut map) = map.as_ref() {
        // (One write a line: several threads may have machines.)
        let name = name().replace('\n', " ");
        let _ = map.write_all(format!("{:x} {len:x} ts:{name}\n", at as usize).as_bytes());
    }
}
