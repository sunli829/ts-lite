//! Native code generation with Cranelift (design doc 5.3).
//!
//! Functions are compiled ahead of time or on their first call, in batches:
//! a function together with the not yet compiled functions it calls
//! directly, so that direct calls stay direct. Calls to interpreted
//! functions and dynamically dispatched calls go through runtime helpers,
//! which may compile the callee or run the interpreter. Strings, arrays,
//! objects and unions are handled inline or by runtime helpers provided by the
//! interpreter ([`HelperTable`]). Native functions use the platform calling
//! convention with the [`VmCtx`](crate::runtime::native::VmCtx) pointer as their
//! first parameter; errors are reported through
//! [`VmCtx::pending`](crate::runtime::native::VmCtx::pending) and every caller
//! returns as soon as it sees one. A trampoline per function adapts the
//! interpreter's raw-value calling convention.
//!
//! The thread that runs the program only puts machine code in place; making
//! it, nearly all the work, happens on another thread
//! ([`Config::background`]) while the function goes on interpreted.

mod generate;
mod memory;
mod ready;
mod request;
mod translate;
mod worker;

use std::sync::Arc;

use cranelift_codegen::{
    ir::{types, AbiParam, Function, Signature},
    isa::{self, CallConv, TargetIsa},
    settings::{self, Configurable},
};
use cranelift_frontend::FunctionBuilderContext;
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Linkage, Module};
use generate::{Adapter, AdapterKind, Adapters, Body, Code, CodeInfo, Job};
use memory::CodeMemory;
use ready::Ready;
pub use ready::{make_ready, ReadyCode, ReadyConfig};
use request::{Request, Requests};

use crate::{
    diagnostics::map::{HashMap, HashSet},
    mir::{self as mir, Inst, MTy, Packed},
    runtime::native::{Arg, Compiled, Helper, HelperTable, NativeCode, NativeFn},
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
    pub prog: Arc<Packed>,
}

impl Helpers {
    /// In the order of [`NUMBER_FUNCTIONS`].
    fn numbers(&self) -> [FuncId; 5] {
        [
            self.pow,
            self.fmod,
            self.fmodf,
            self.f64_to_i32,
            self.f64_to_i64,
        ]
    }
}

extern "C" fn rt_pow(a: f64, b: f64) -> f64 {
    crate::runtime::num::js_pow(a, b)
}
extern "C" fn rt_fmod(a: f64, b: f64) -> f64 {
    crate::runtime::num::rem(a, b)
}
extern "C" fn rt_fmodf(a: f32, b: f32) -> f32 {
    a % b
}
extern "C" fn rt_f64_to_i32(x: f64) -> i32 {
    crate::runtime::num::f64_to_i32(x)
}
extern "C" fn rt_f64_to_i64(x: f64) -> i64 {
    crate::runtime::num::f64_to_i64(x)
}

/// What generated code calls to compute with numbers, by name
/// ([`Helpers::numbers`]).
const NUMBER_FUNCTIONS: [(&str, *const ()); 5] = [
    ("nshs_pow", rt_pow as *const ()),
    ("nshs_fmod", rt_fmod as *const ()),
    ("nshs_fmodf", rt_fmodf as *const ()),
    ("nshs_f64_to_i32", rt_f64_to_i32 as *const ()),
    ("nshs_f64_to_i64", rt_f64_to_i64 as *const ()),
];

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

/// The function `f` calls when it does nothing else, as one that fills in
/// arguments left out. It runs as often: with its code made first or at the
/// same time, `f` calls that directly.
fn forwards_to(f: &mir::Function) -> Option<u32> {
    let [block] = &f.blocks[..] else {
        return None;
    };
    let mut insts = (block.insts.iter()).filter(|i| !matches!(i, Inst::Const { .. }));
    match (insts.next(), insts.next()) {
        (Some(Inst::Call { func, .. }), None) => Some(func.0),
        _ => None,
    }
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
    /// Whether functions that turn out to be used often are compiled on
    /// another thread, interpreted until they are ready (else at once).
    pub background: bool,
    /// For how long after this nothing is compiled there, unless
    /// [`NativeCode::count_anew`] is called: a program that starts has other
    /// work for the machine.
    pub hold: std::time::Duration,
    /// Called there when code is made, to be put in place by
    /// [`NativeCode::take_finished`].
    pub made: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Where the program's code comes from.
    pub places: &'a mir::Places,
    /// Code made ahead of time ([`make_ready`], encoded), used where it fits
    /// (`lazy`)...
    pub ready: Option<mir::table::Bytes>,
    /// ... for functions called this often.
    pub ready_calls: u32,
}

/// Native code for the functions of `prog`, calling the runtime through
/// `rt`.
pub fn compile(
    prog: &Arc<Packed>,
    rt: &HelperTable,
    config: &Config<'_>,
) -> Result<NativeCode, JitError> {
    let setup = Setup::new(prog, rt, config);
    let usable = config.lazy && config.inline_alloc && setup.selected.is_none();
    let ready = config.ready.clone().filter(|_| usable).map(|code| {
        let names = setup.places.clone().map(|places| (prog.clone(), places));
        Ready::new(code, config.limits, rt.clone(), names)
    });
    let ready_calls = ready.as_ref().map(|_| config.ready_calls);
    let n = prog.funcs.len();
    let (compiler, codes) = if config.lazy {
        // (What is held may never be compiled: whether this machine can is
        // seen then.)
        if !config.background || config.hold.is_zero() {
            native_isa()?;
        }
        (
            Requests::later(
                setup,
                config.background,
                config.made.clone(),
                (!config.hold.is_zero()).then(|| std::time::Instant::now() + config.hold),
                ready,
            ),
            Vec::new(),
        )
    } else {
        let mut jit = Jit::new(setup, native_isa()?)?;
        let made = jit.batch(&(0..n as u32).collect::<Vec<_>>())?;
        let codes = jit.generate_and_place(made)?;
        jit.finish_code();
        (Requests::now(jit), codes)
    };
    Ok(NativeCode::new(
        n,
        Box::new(compiler),
        codes,
        config.lazy,
        config.tier_calls,
        config.loop_rounds,
        ready_calls,
    ))
}

/// The code generator for this machine, to be given flags.
fn native_isa() -> Result<isa::Builder, JitError> {
    cranelift_native::builder().map_err(|e| JitError(format!("unsupported host: {e}")))
}

/// What a [`Jit`] is made of ([`Config`]).
struct Setup {
    prog: Arc<Packed>,
    rt: HelperTable,
    /// Where the functions are declared, for [`perf_map`] (when it is on).
    places: Option<mir::Places>,
    /// The functions that may be compiled (`None`: all).
    selected: Option<Vec<bool>>,
    limits: bool,
    inline_alloc: bool,
    with_callees: bool,
}

impl Setup {
    fn new(prog: &Arc<Packed>, rt: &HelperTable, config: &Config<'_>) -> Self {
        let selected = config.select.map(|select| {
            (prog.funcs.unpack_all().zip(0..))
                .map(|(f, i)| select(i, &f.name))
                .collect()
        });
        Self {
            prog: prog.clone(),
            rt: rt.clone(),
            places: (std::env::var_os("NSHS_PERF_MAP").is_some()).then(|| config.places.clone()),
            selected,
            limits: config.limits,
            inline_alloc: config.inline_alloc,
            with_callees: config.tier_calls == 0,
        }
    }
}

/// Functions are not entered at a loop when more instructions than this
/// follow (the top-level code of a large program is all its modules in one
/// function, whose loops are not worth compiling the rest for).
const LARGE_REST: usize = 5000;

/// The native functions generated code calls directly, by MIR function: the
/// compiled ones, those of the batch being compiled and those that will be
/// in place before it.
#[derive(Default)]
pub(crate) struct Callable(HashMap<u32, Native>);

/// A function of [`Callable`].
pub(crate) struct Native {
    pub id: FuncId,
    /// Its signature code ([`sig_code`]).
    pub sig: u32,
    /// Whether it is a leaf function that can never fail (set
    /// `VmCtx::pending`).
    pub no_fail: bool,
    /// Whether it (and everything it calls directly) can never allocate or
    /// trigger garbage collection.
    pub no_gc: bool,
}

impl Callable {
    pub fn get(&self, func: u32) -> Option<&Native> {
        self.0.get(&func)
    }

    pub fn no_gc(&self, func: u32) -> bool {
        self.get(func).is_some_and(|f| f.no_gc)
    }

    pub fn set_no_gc(&mut self, func: u32, no_gc: bool) {
        self.0.get_mut(&func).expect("declared").no_gc = no_gc;
    }
}

/// The functions of a request in Cranelift's form, to be generated
/// ([`generate`]).
pub(crate) struct Translated {
    work: Work,
    jobs: Vec<Job>,
    adapters: Adapters,
}

/// What is made of the machine code of a [`Translated`].
struct Work {
    functions: Vec<(u32, Symbols)>,
    /// They are the rest of a function, not functions to call.
    rest: bool,
}

impl Translated {
    /// Makes the machine code. It needs nothing of the [`Jit`], and takes
    /// most of the time.
    pub fn generate(self, isa: &dyn TargetIsa) -> Result<Generated, JitError> {
        let codes = (self.jobs.into_iter()).map(|job| self.adapters.make(isa, job));
        Ok(Generated {
            codes: codes.collect::<Result<_, _>>()?,
            work: self.work,
        })
    }
}

/// The machine code of a request, for [`Jit::place`].
pub(crate) struct Generated {
    work: Work,
    codes: Vec<Code>,
}

/// The module's names for a function and its trampoline.
#[derive(Clone, Copy)]
struct Symbols {
    direct: FuncId,
    trampoline: FuncId,
}

/// The code generator of one program.
pub(crate) struct Jit {
    /// Where the functions are declared, for [`perf_map`] (when it is on).
    places: Option<mir::Places>,
    module: Option<JITModule>,
    isa: Arc<dyn TargetIsa>,
    code: CodeMemory,
    /// The functions to generate with the next request: the stubs to the
    /// runtime's helpers with the first, then its own.
    jobs: Vec<Job>,
    adapters: Adapters,
    /// The kinds of adapters among the jobs so far.
    adapter_kinds: HashSet<AdapterKind>,
    call_conv: CallConv,
    helpers: Helpers,
    callable: Callable,
    /// The functions that may be compiled (`None`: all).
    selected: Option<Vec<bool>>,
    /// A batch also compiles the functions its roots call directly
    /// (transitively). Off with tiered compilation: callees are compiled
    /// when they become hot themselves.
    with_callees: bool,
    /// Something failed; nothing more is compiled.
    broken: bool,
}

impl Jit {
    /// Prepares code generation; compiles nothing yet.
    fn new(setup: Setup, machine: isa::Builder) -> Result<Self, JitError> {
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
        let isa = machine
            .finish(settings::Flags::new(flags))
            .map_err(|e| JitError(format!("cranelift: {e}")))?;
        let call_conv = isa.default_call_conv();
        let mut builder = JITBuilder::with_isa(isa.clone(), default_libcall_names());
        for (name, at) in NUMBER_FUNCTIONS {
            builder.symbol(name, at.cast());
        }
        for &h in Helper::ALL {
            builder.symbol(h.symbol(), setup.rt.get(h));
        }
        let code = CodeMemory::default();
        builder.memory_provider(code.provider());
        let mut module = JITModule::new(builder);

        let mut helper = |name: &str, params: &[types::Type], ret: types::Type| {
            let mut sig = Signature::new(call_conv);
            sig.params.extend(params.iter().map(|t| AbiParam::new(*t)));
            sig.returns.push(AbiParam::new(ret));
            module
                .declare_function(name, Linkage::Import, &sig)
                .map_err(|e| JitError(format!("declaring {name}: {e}")))
        };
        let mut helpers = Helpers {
            pow: helper("nshs_pow", &[types::F64, types::F64], types::F64)?,
            fmod: helper("nshs_fmod", &[types::F64, types::F64], types::F64)?,
            fmodf: helper("nshs_fmodf", &[types::F32, types::F32], types::F32)?,
            f64_to_i32: helper("nshs_f64_to_i32", &[types::F64], types::I32)?,
            f64_to_i64: helper("nshs_f64_to_i64", &[types::F64], types::I64)?,
            rt: Vec::new(),
            limits: setup.limits,
            inline_alloc: setup.inline_alloc,
            prog: setup.prog,
        };
        // Generated code calls each helper through a stub that records its
        // frame pointer in `VmCtx::exit_fp`, so that the runtime can find
        // the native frames (stack traces).
        let mut stubs = Vec::new();
        let mut adapter_kinds = HashSet::default();
        let mut fctx = FunctionBuilderContext::new();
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
            let adapter = Adapter {
                kind: AdapterKind::ExitStub(h.params(), h.ret()),
                callee: id,
            };
            stubs.push(if adapter_kinds.insert(adapter.kind.clone()) {
                let mut func = Function::new();
                func.signature = sig;
                translate::stubs::exit_stub(&mut module, &mut func, &mut fctx, id);
                Job::Generate(Box::new(Body {
                    id: stub,
                    func,
                    name: format!("x_{}", h.symbol()),
                    adapter: Some(adapter),
                }))
            } else {
                Job::Copy(stub, adapter)
            });
            helpers.rt.push(stub);
        }

        Ok(Self {
            places: setup.places,
            module: Some(module),
            isa,
            code,
            jobs: stubs,
            adapters: Adapters::default(),
            adapter_kinds,
            call_conv,
            helpers,
            callable: Callable::default(),
            selected: setup.selected,
            with_callees: setup.with_callees,
            broken: false,
        })
    }

    /// What generates code for this machine.
    pub fn isa(&self) -> Arc<dyn TargetIsa> {
        self.isa.clone()
    }

    /// Nothing more is compiled, and nothing put in place: something that it
    /// may call failed.
    pub fn stop(&mut self) {
        self.broken = true;
    }

    fn function(&self, func: u32) -> mir::Function {
        self.helpers.prog.funcs.unpack(func as usize)
    }

    /// Makes sure that all code can run, also after an error.
    fn finish_code(&self) {
        self.code.finish().expect("code can be made executable");
    }

    fn may_compile(&self, func: u32) -> bool {
        (self.selected.as_ref()).is_none_or(|s| s[func as usize])
    }

    fn module(&mut self) -> &mut JITModule {
        self.module.as_mut().expect("module")
    }

    /// Translates what `request` asks for; `None`: it stays interpreted.
    pub fn translate(&mut self, request: &Request) -> Option<Translated> {
        let func = request.func;
        if self.broken || !self.may_compile(func) {
            return None;
        }
        let translated = match &request.rest {
            None => self.batch(&[func]),
            Some((block, live)) => {
                let f = mir::osr::enter_at(&self.function(func), *block, live);
                if insts(&f).count() > LARGE_REST {
                    return None;
                }
                self.rest(func, &f)
            }
        };
        self.or_stop(translated)
    }

    /// The value; after an error, nothing more is compiled.
    pub fn or_stop<T>(&mut self, result: Result<T, JitError>) -> Option<T> {
        self.broken |= result.is_err();
        result.ok()
    }

    /// Makes the code of `translated` now.
    pub fn generate_and_place(
        &mut self,
        translated: Translated,
    ) -> Result<Vec<Compiled>, JitError> {
        let generated = translated.generate(&*self.isa)?;
        self.place(generated)
    }

    /// Puts machine code in place, in the order it was translated: what is
    /// ready to run then, once [`Jit::finish_code`] is called. (On the thread
    /// that runs the program: other code may be on the same page.)
    pub fn place(&mut self, generated: Generated) -> Result<Vec<Compiled>, JitError> {
        if self.broken {
            return Err(JitError("compilation has stopped".into()));
        }
        let module = self.module.as_mut().expect("module");
        let mut infos: HashMap<FuncId, CodeInfo> = HashMap::default();
        for code in generated.codes {
            module
                .define_function_bytes(code.id, code.align, &code.bytes, &code.relocs)
                .map_err(|e| JitError(format!("placing code: {e:?}")))?;
            infos.insert(code.id, code.info);
        }
        module
            .finalize_definitions()
            .map_err(|e| JitError(format!("finalizing: {e}")))?;
        let Work { functions, rest } = generated.work;
        Ok((functions.into_iter())
            .map(|(func, symbols)| self.compiled(func, symbols, &mut infos, rest))
            .collect())
    }

    fn compiled(
        &mut self,
        func: u32,
        symbols: Symbols,
        infos: &mut HashMap<FuncId, CodeInfo>,
        rest: bool,
    ) -> Compiled {
        let info = infos.remove(&symbols.direct).expect("its code");
        let trampoline = infos.remove(&symbols.trampoline).expect("its code");
        let entry = self.module().get_finalized_function(symbols.trampoline);
        let direct = self.module().get_finalized_function(symbols.direct);
        if let Some(places) = &self.places {
            let what = if rest { " (loop)" } else { "" };
            let name = place_name(&self.function(func), places) + what;
            perf_map(direct, info.len, &name);
        }
        Compiled {
            func,
            // SAFETY: the trampoline was generated with the `NativeFn`
            // signature in the platform calling convention.
            entry: unsafe { std::mem::transmute::<*const u8, NativeFn>(entry) },
            entry_len: trampoline.len,
            direct,
            sig: match rest {
                true => 0,
                false => self.callable.get(func).expect("declared").sig,
            },
            code_len: info.len,
            stack_maps: info.stack_maps,
            src_locs: info.src_locs,
        }
    }

    /// Translates `roots` and the not yet compiled functions they call
    /// directly (transitively).
    fn batch(&mut self, roots: &[u32]) -> Result<Translated, JitError> {
        let mut in_batch = HashSet::default();
        let mut batch: Vec<(u32, mir::Function)> = Vec::new();
        let mut stack = roots.to_vec();
        while let Some(f) = stack.pop() {
            let compiled = self.callable.get(f).is_some();
            if compiled || !self.may_compile(f) || !in_batch.insert(f) {
                continue;
            }
            let mut func = self.function(f);
            if mir::asks_interpreted(&func) {
                mir::settle_interpreted(&mut func, false);
            }
            stack.extend(forwards_to(&func));
            let callees = insts(&func).filter(|_| self.with_callees);
            for inst in callees {
                match inst {
                    Inst::Call { func, .. } => stack.push(func.0),
                    Inst::CallIface { iface, method, .. } => {
                        let targets = self.helpers.prog.iface_targets(*iface, *method);
                        stack.extend(targets.iter().map(|[_, func]| *func));
                    }
                    _ => {}
                }
            }
            batch.push((f, func));
        }
        batch.sort_unstable_by_key(|b| b.0);
        // (The batch's functions call each other and the compiled ones
        // directly.)
        for (i, f) in &batch {
            self.declare(*i, f)?;
        }
        if !self.helpers.limits {
            translate::analysis::compute_no_gc(&batch, &mut self.callable);
        }
        let mut functions = Vec::with_capacity(batch.len());
        for (i, f) in &batch {
            let direct = self.callable.get(*i).expect("declared").id;
            functions.push((*i, self.function_body(*i, f, direct)?));
        }
        Ok(self.translated(functions, false))
    }

    /// Makes function `i`, which is `f`, one that others call directly.
    fn declare(&mut self, i: u32, f: &mir::Function) -> Result<(), JitError> {
        let sig = signature(self.call_conv, f);
        let id = self
            .module()
            .declare_function(&format!("f{i}"), Linkage::Local, &sig)
            .map_err(|e| JitError(format!("declaring `{}`: {e}", f.name)))?;
        let native = Native {
            id,
            sig: func_sig(f),
            no_fail: !self.helpers.limits && translate::analysis::is_no_fail(f),
            no_gc: false,
        };
        self.callable.0.insert(i, native);
        Ok(())
    }

    /// Translates `f`, the rest of function `func` from some block on.
    fn rest(&mut self, func: u32, f: &mir::Function) -> Result<Translated, JitError> {
        let sig = signature(self.call_conv, f);
        let direct = self
            .module()
            .declare_anonymous_function(&sig)
            .map_err(|e| JitError(format!("declaring `{}`: {e}", f.name)))?;
        let symbols = self.function_body(func, f, direct)?;
        Ok(self.translated(vec![(func, symbols)], true))
    }

    fn translated(&mut self, functions: Vec<(u32, Symbols)>, rest: bool) -> Translated {
        Translated {
            work: Work { functions, rest },
            jobs: std::mem::take(&mut self.jobs),
            adapters: self.adapters.clone(),
        }
    }

    /// Translates `f` (function `index` or a part of it), declared as
    /// `direct`, and makes its trampoline.
    fn function_body(
        &mut self,
        index: u32,
        f: &mir::Function,
        direct: FuncId,
    ) -> Result<Symbols, JitError> {
        if std::env::var_os("NSHS_MIR_DUMP").is_some() {
            eprintln!("; MIR {}\n{f:#?}", f.name);
        }
        let module = self.module.as_mut().expect("module");
        let fctx = &mut FunctionBuilderContext::new();
        let mut func = Function::new();
        func.signature = signature(self.call_conv, f);
        let (callable, helpers) = (&self.callable, &self.helpers);
        translate::function(module, &mut func, fctx, index, f, callable, helpers);

        let mut sig = Signature::new(self.call_conv);
        sig.params.push(AbiParam::new(types::I64));
        sig.params.push(AbiParam::new(types::I64));
        sig.returns.push(AbiParam::new(types::I64));
        let trampoline = module
            .declare_anonymous_function(&sig)
            .map_err(|e| JitError(format!("declaring a trampoline: {e}")))?;
        self.jobs.push(Job::Generate(Box::new(Body {
            id: direct,
            func,
            name: f.name.to_string(),
            adapter: None,
        })));
        let types = f.params.iter().map(|p| f.vars[p.0 as usize]).collect();
        let adapter = Adapter {
            kind: AdapterKind::Trampoline(types, f.ret),
            callee: direct,
        };
        self.jobs
            .push(if self.adapter_kinds.insert(adapter.kind.clone()) {
                let mut enter = Function::new();
                enter.signature = sig;
                translate::stubs::trampoline(module, &mut enter, fctx, f, direct);
                Job::Generate(Box::new(Body {
                    id: trampoline,
                    func: enter,
                    name: format!("the trampoline of {}", f.name),
                    adapter: Some(adapter),
                }))
            } else {
                Job::Copy(trampoline, adapter)
            });
        Ok(Symbols { direct, trampoline })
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
fn place_name(f: &mir::Function, places: &mir::Places) -> String {
    let Some((file, line, _)) = places.find(f.source) else {
        return f.name.clone();
    };
    let file = file.rsplit(['/', '\\']).next().unwrap_or(file);
    format!("{} {file}:{line}", f.name)
}

/// With `NSHS_PERF_MAP` set, names the code at `at` for profilers (samply,
/// `perf`): a line of `/tmp/perf-<process id>.map`.
fn perf_map(at: *const u8, len: usize, name: &str) {
    use std::{io::Write, sync::OnceLock};
    static MAP: OnceLock<Option<std::fs::File>> = OnceLock::new();
    let map = MAP.get_or_init(|| {
        std::env::var_os("NSHS_PERF_MAP")?;
        let path = format!("/tmp/perf-{}.map", std::process::id());
        std::fs::File::create(path).ok()
    });
    if let Some(mut map) = map.as_ref() {
        // (One write a line: several threads may have machines.)
        let name = name.replace('\n', " ");
        let _ = map.write_all(format!("{:x} {len:x} ts:{name}\n", at as usize).as_bytes());
    }
}
