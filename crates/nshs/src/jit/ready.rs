//! Machine code made ahead of time, with a program that is written to a
//! file: what runs it only puts it in place ([`Placer`]), without the code
//! generator.
//!
//! It calls the runtime and other functions by name; everything else it
//! needs is in the context. So it runs wherever the same build of the
//! generator and the runtime do ([`ReadyCode::fits`]).

use std::sync::{Arc, Mutex};

use cranelift_codegen::{
    binemit::Reloc,
    isa::{self, TargetIsa},
};
use cranelift_module::{FuncId, ModuleRelocTarget};
use serde::{Deserialize, Serialize};

use crate::{
    diagnostics::map::HashMap,
    jit::{
        generate::{generate, AdapterKind, Body, Code, Job},
        insts,
        memory::CodeMemory,
        native_isa, perf_map, place_name, Jit, JitError, Setup, Symbols, NUMBER_FUNCTIONS,
    },
    mir::{
        self as mir,
        table::{decode_shared, Bytes, Table, Words},
        Packed,
    },
    runtime::native::{Compiled, Helper, HelperTable, NativeFn, StackMap},
};

/// See `build.rs`.
const CODE_HASH: &str = env!("CODE_HASH");

/// Functions with more instructions are not made ahead of time: the code
/// that sets up a module, which runs once.
const LARGE: usize = 2000;

/// About how many bytes a function and each of its instructions take.
const FUNCTION_BYTES: usize = 300;
const INST_BYTES: usize = 40;

/// How code is made ahead of time ([`make_ready`]).
#[derive(Clone, Copy)]
pub struct ReadyConfig<'a> {
    /// See [`crate::jit::Config::limits`].
    pub limits: bool,
    /// About how many bytes of code to make at most.
    pub max_bytes: usize,
    /// By file, whose functions come first when there is no room for all: the
    /// least.
    pub order: &'a dyn Fn(&str) -> u32,
    /// Where the program's code comes from.
    pub places: &'a mir::Places,
}

/// The machine code of a program's functions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadyCode {
    made_by: String,
    /// What the processor must have.
    machine: Machine,
    limits: bool,
    /// By function of the program, twice its number in `functions` (the first
    /// is 1), plus 1 when it [`loops`]; 0 for those without code.
    places: Words,
    functions: Table<Function>,
    /// What calls functions from outside, by their parameters and result.
    trampolines: Vec<Piece>,
    /// What calls the runtime's helpers, by their parameters and result.
    stubs: Vec<Piece>,
    /// By [`Helper`], which of the `stubs` is its own, plus 1.
    stub_of: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Machine {
    triple: String,
    features: Vec<String>,
}

impl Machine {
    fn of(isa: &dyn TargetIsa) -> Self {
        let on = |f: &cranelift_codegen::settings::Value| f.as_bool() == Some(true);
        let flags = isa.isa_flags().into_iter();
        Self {
            triple: isa.triple().to_string(),
            features: flags.filter(on).map(|f| f.name.to_string()).collect(),
        }
    }

    /// Whether this one runs the code of `other`.
    fn runs(&self, other: &Machine) -> bool {
        self.triple == other.triple && other.features.iter().all(|f| self.features.contains(f))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Function {
    code: Piece,
    /// See [`Compiled::sig`].
    sig: u32,
    /// Which of the `trampolines` is for it.
    trampoline: u32,
    /// See [`Compiled::stack_maps`]: `ret`, `span`, `offsets`.
    stack_maps: Vec<(u32, u32, Vec<u32>)>,
    /// See [`Compiled::src_locs`]: each less the one before (which takes a
    /// few bits).
    src_locs: Vec<(u32, i32)>,
}

/// Machine code with what it calls left open.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Piece {
    align: u32,
    len: u32,
    bytes: Bytes,
    calls: Vec<Call>,
}

/// An address to be put into a [`Piece`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Call {
    at: u32,
    form: Form,
    to: To,
    addend: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
enum Form {
    /// The address, 8 bytes.
    Address,
    /// The distance in instructions, 26 bits of an `aarch64` branch.
    Branch,
    /// The distance in bytes, 4 bytes.
    Distance,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
enum To {
    /// A function of the program.
    Function(u32),
    /// A helper, through its stub if it has one.
    Helper(u32),
    /// One of [`NUMBER_FUNCTIONS`].
    Number(u32),
    /// Whom an adapter is for.
    Callee,
}

/// What the machines a program is made for have, those of this kind: not
/// all that the one it is made on does.
fn portable_isa() -> Result<isa::Builder, JitError> {
    let native = native_isa()?;
    // (All of Apple's have what the first had.)
    if cfg!(all(target_arch = "aarch64", target_vendor = "apple")) {
        return Ok(native);
    }
    let builder = isa::lookup(native.triple().clone());
    #[allow(unused_mut)]
    let mut builder = builder.map_err(|e| JitError(format!("unsupported host: {e}")))?;
    // (Those of the last fifteen years. A machine without them makes its
    // own code.)
    #[cfg(target_arch = "x86_64")]
    for feature in ["sse3", "ssse3", "sse41", "sse42", "popcnt"] {
        use cranelift_codegen::settings::Configurable;
        let set = builder.enable(&format!("has_{feature}"));
        set.map_err(|e| JitError(format!("cranelift setting {feature}: {e}")))?;
    }
    Ok(builder)
}

/// Makes the machine code of `prog`'s functions, for machines like this
/// one.
pub fn make_ready(prog: &Arc<Packed>, config: ReadyConfig<'_>) -> Result<ReadyCode, JitError> {
    // (Nothing of it is run: the helpers need no addresses.)
    let rt = HelperTable(vec![std::ptr::null(); Helper::ALL.len()]);
    let mut jit = Jit::new(
        Setup {
            prog: prog.clone(),
            rt,
            places: None,
            selected: None,
            limits: config.limits,
            inline_alloc: true,
            with_callees: false,
        },
        portable_isa()?,
    )?;
    let isa = jit.isa();

    let chosen = choose(prog, &config);
    // What a function calls directly is put in place with it: only those
    // that call nothing further are.
    let mut leaves = Vec::new();
    for (i, f) in &chosen {
        if calls_nothing(f) {
            jit.declare(*i, f)?;
            leaves.push(*i);
        }
    }
    let mut symbols: Vec<Symbols> = Vec::with_capacity(chosen.len());
    for (i, f) in &chosen {
        let leaf = jit.callable.get(*i).is_some();
        if !leaf {
            jit.declare(*i, f)?;
        }
        let direct = jit.callable.get(*i).expect("declared").id;
        symbols.push(jit.function_body(*i, f, direct)?);
        if !leaf {
            jit.callable.0.remove(i);
        }
    }

    // What the code calls.
    let mut names: HashMap<FuncId, To> = HashMap::default();
    for (h, id) in jit.helpers.rt.iter().enumerate() {
        names.insert(*id, To::Helper(h as u32));
    }
    for (n, id) in jit.helpers.numbers().into_iter().enumerate() {
        names.insert(id, To::Number(n as u32));
    }
    for ((i, _), s) in chosen.iter().zip(&symbols) {
        names.insert(s.direct, To::Function(*i));
    }

    let mut kinds: HashMap<FuncId, AdapterKind> = HashMap::default();
    let mut bodies: Vec<Mutex<Option<Body>>> = Vec::new();
    let mut callees: Vec<(FuncId, FuncId)> = Vec::new();
    for job in std::mem::take(&mut jit.jobs) {
        let (id, adapter) = match job {
            Job::Generate(mut body) => {
                let (id, adapter) = (body.id, body.adapter.take());
                if let Some(a) = &adapter {
                    callees.push((id, a.callee));
                }
                bodies.push(Mutex::new(Some(*body)));
                (id, adapter)
            }
            Job::Copy(id, adapter) => (id, Some(adapter)),
        };
        kinds.extend(adapter.map(|a| (id, a.kind)));
    }
    let made = mir::par::map_large(&bodies, |body| {
        let body = body.lock().expect("taken once").take().expect("a body");
        generate(&*isa, body)
    });
    let mut codes: HashMap<FuncId, Code> = HashMap::default();
    for code in made {
        let code = code?;
        codes.insert(code.id, code);
    }

    // The adapters, each kind once.
    let mut adapters: HashMap<&AdapterKind, u32> = HashMap::default();
    let (mut trampolines, mut stubs) = (Vec::new(), Vec::new());
    for (id, callee) in &callees {
        let name = |to: FuncId| (to == *callee).then_some(To::Callee);
        let piece = Piece::new(&codes[id], name)?;
        let kind = &kinds[id];
        let list = match kind {
            AdapterKind::Trampoline(..) => &mut trampolines,
            AdapterKind::ExitStub(..) => &mut stubs,
        };
        adapters.insert(kind, list.len() as u32);
        list.push(piece);
    }
    let stub_of = (jit.helpers.rt.iter())
        .map(|id| kinds.get(id).map_or(0, |kind| adapters[kind] + 1))
        .collect();

    let mut places = vec![0; prog.funcs.len()];
    let mut functions = Vec::with_capacity(chosen.len());
    for ((i, f), s) in chosen.iter().zip(&symbols) {
        let code = &codes[&s.direct];
        let name = |to: FuncId| names.get(&to).copied();
        let maps = code.info.stack_maps.iter();
        functions.push(Function {
            code: Piece::new(code, name)?,
            sig: crate::jit::func_sig(f),
            trampoline: adapters[&kinds[&s.trampoline]],
            stack_maps: maps.map(|m| (m.ret, m.span, m.offsets.clone())).collect(),
            src_locs: differences(&code.info.src_locs),
        });
        places[*i as usize] = 2 * functions.len() as u32 + u32::from(loops(f));
    }
    if crate::diagnostics::timing::enabled() {
        let sum = |of: &dyn Fn(&Function) -> usize| functions.iter().map(of).sum::<usize>();
        eprintln!(
            "timing native code of {} functions ({} instructions): {} bytes, {} calls, {} stack maps, {} places",
            functions.len(),
            chosen.iter().map(|(_, f)| insts(f).count()).sum::<usize>(),
            sum(&|f| f.code.bytes.len()),
            sum(&|f| f.code.calls.len()),
            sum(&|f| f.stack_maps.len()),
            sum(&|f| f.src_locs.len()),
        );
    }
    let functions = Table::new(&functions);
    Ok(ReadyCode {
        made_by: CODE_HASH.into(),
        machine: Machine::of(&*isa),
        limits: config.limits,
        places: Words::new(places),
        functions,
        trampolines,
        stubs,
        stub_of,
    })
}

/// The functions to make code of: file by file in the order wanted, of those
/// that are alike in it the smaller functions first.
fn choose(prog: &Packed, config: &ReadyConfig<'_>) -> Vec<(u32, mir::Function)> {
    let order = |f: &mir::Function| {
        let place = config.places.find(f.source);
        place.map_or(u32::MAX, |(file, ..)| (config.order)(file))
    };
    let mut all: Vec<((u32, usize, u32), mir::Function)> = (prog.funcs.unpack_all().zip(0..))
        .map(|(mut f, i)| {
            if mir::asks_interpreted(&f) {
                mir::settle_interpreted(&mut f, false);
            }
            ((order(&f), insts(&f).count(), i), f)
        })
        .filter(|((_, n, _), f)| *n <= LARGE && !f.blocks.is_empty())
        .collect();
    all.sort_by_key(|(key, _)| *key);
    let mut sum = 0;
    let fits = all.iter().take_while(|((_, n, _), _)| {
        sum += FUNCTION_BYTES + n * INST_BYTES;
        sum <= config.max_bytes
    });
    let n = fits.count();
    all.truncate(n);
    let mut chosen: Vec<_> = all.into_iter().map(|((_, _, i), f)| (i, f)).collect();
    chosen.sort_by_key(|(i, _)| *i);
    chosen
}

fn differences(locs: &[(u32, u32)]) -> Vec<(u32, i32)> {
    let before = std::iter::once(&(0, 0)).chain(locs);
    (locs.iter().zip(before))
        .map(|((at, loc), (at0, loc0))| (at - at0, loc.wrapping_sub(*loc0) as i32))
        .collect()
}

/// What `differences` is of.
fn sums(differences: &[(u32, i32)]) -> Vec<(u32, u32)> {
    let mut sum = (0, 0u32);
    (differences.iter())
        .map(|(at, loc)| {
            sum = (sum.0 + at, sum.1.wrapping_add(*loc as u32));
            sum
        })
        .collect()
}

/// Whether `f` may run long in one call: it jumps back.
fn loops(f: &mir::Function) -> bool {
    let mut blocks = f.blocks.iter().enumerate();
    blocks.any(|(i, b)| b.term.successors().any(|to| to <= i))
}

/// Whether `f` calls no function of the program directly.
fn calls_nothing(f: &mir::Function) -> bool {
    !insts(f).any(|i| matches!(i, mir::Inst::Call { .. } | mir::Inst::CallIface { .. }))
}

impl Piece {
    /// `code`, in which `name` says who is called.
    fn new(code: &Code, name: impl Fn(FuncId) -> Option<To>) -> Result<Self, JitError> {
        let unknown = |what: &dyn std::fmt::Debug| JitError(format!("code refers to {what:?}"));
        let calls = code.relocs.iter().map(|r| {
            let form = match r.kind {
                Reloc::Abs8 => Form::Address,
                Reloc::Arm64Call => Form::Branch,
                Reloc::X86PCRel4 | Reloc::X86CallPCRel4 => Form::Distance,
                kind => return Err(unknown(&kind)),
            };
            let to = match r.name {
                ModuleRelocTarget::User {
                    namespace: 0,
                    index,
                } => name(FuncId::from_u32(index)),
                _ => None,
            };
            Ok(Call {
                at: r.offset,
                form,
                to: to.ok_or_else(|| unknown(&r.name))?,
                addend: r.addend,
            })
        });
        Ok(Self {
            align: code.align as u32,
            len: code.info.len as u32,
            calls: calls.collect::<Result<_, _>>()?,
            bytes: code.bytes.clone().into(),
        })
    }
}

impl ReadyCode {
    /// Whether this build runs it, on this machine and with these `limits`.
    pub fn fits(&self, limits: bool) -> bool {
        let runs = || {
            let flags =
                cranelift_codegen::settings::Flags::new(cranelift_codegen::settings::builder());
            let isa = native_isa().ok()?.finish(flags).ok()?;
            Some(Machine::of(&*isa).runs(&self.machine))
        };
        self.made_by == CODE_HASH && self.limits == limits && runs() == Some(true)
    }

    fn place_of(&self, func: u32) -> Option<usize> {
        let place = *self.places.get(func as usize)?;
        (place as usize / 2).checked_sub(1)
    }

    fn loops(&self, func: u32) -> bool {
        self.places.get(func as usize).is_some_and(|p| p % 2 == 1)
    }
}

/// The code made ahead of time for a program ([`crate::jit::Config::ready`]),
/// read when it is first asked for: a program that only starts does without it.
pub(crate) struct Ready {
    /// Until it is read.
    unread: Option<Unread>,
    /// `None` too when it is not for this build, machine or limits.
    placer: Option<Placer>,
}

struct Unread {
    code: Bytes,
    limits: bool,
    rt: HelperTable,
    names: Option<(Arc<Packed>, mir::Places)>,
}

impl Ready {
    pub fn new(
        code: Bytes,
        limits: bool,
        rt: HelperTable,
        names: Option<(Arc<Packed>, mir::Places)>,
    ) -> Self {
        Self {
            unread: Some(Unread {
                code,
                limits,
                rt,
                names,
            }),
            placer: None,
        }
    }

    pub fn placer(&mut self) -> Option<&mut Placer> {
        if let Some(unread) = self.unread.take() {
            let code = decode_shared::<ReadyCode>(&unread.code).ok();
            self.placer = (code.map(|(code, _)| code))
                .filter(|code| code.fits(unread.limits))
                .map(|code| Placer::new(Arc::new(code), unread.rt, unread.names));
        }
        self.placer.as_mut()
    }
}

/// Puts the functions of a [`ReadyCode`] in place, when they are asked for.
pub(crate) struct Placer {
    code: Arc<ReadyCode>,
    memory: CodeMemory,
    rt: HelperTable,
    /// The stubs in place, by [`Helper`].
    stubs: Vec<Option<usize>>,
    /// The functions in place.
    functions: HashMap<u32, usize>,
    /// For [`perf_map`] (when it is on).
    names: Option<(Arc<Packed>, mir::Places)>,
}

impl Placer {
    pub fn new(
        code: Arc<ReadyCode>,
        rt: HelperTable,
        names: Option<(Arc<Packed>, mir::Places)>,
    ) -> Self {
        Self {
            code,
            memory: CodeMemory::default(),
            rt,
            stubs: vec![None; Helper::ALL.len()],
            functions: HashMap::default(),
            names,
        }
    }

    pub fn has(&self, func: u32) -> bool {
        self.code.place_of(func).is_some()
    }

    /// Whether there is code of `func`, and it may run long in one call.
    pub fn loops(&self, func: u32) -> bool {
        self.code.loops(func)
    }

    /// Puts `func` in place, with what it calls directly: what is to run
    /// from now on. `None`: there is no code of it (or no room).
    pub fn place(&mut self, func: u32) -> Option<Vec<Compiled>> {
        let mut placed = Vec::new();
        let done = self.function(func, &mut placed);
        // (Also when that failed: other code may be on the same page.)
        self.memory.finish().expect("code can be made executable");
        done.map(|_| placed)
    }

    /// The address of `func`.
    fn function(&mut self, func: u32, placed: &mut Vec<Compiled>) -> Option<usize> {
        if let Some(at) = self.functions.get(&func) {
            return Some(*at);
        }
        let ready = self.code.clone();
        let f = ready.functions.unpack(ready.place_of(func)?);
        let direct = self.piece(&f.code, |placer, to, own| match to {
            To::Function(other) if other == func => Some(own),
            To::Function(other) => placer.function(other, placed),
            To::Helper(h) => placer.helper(h as usize),
            To::Number(n) => Some(NUMBER_FUNCTIONS.get(n as usize)?.1 as usize),
            To::Callee => None,
        })?;
        let trampoline = ready.trampolines.get(f.trampoline as usize)?;
        let entry = self.piece(trampoline, |_, _, _| Some(direct))?;
        self.functions.insert(func, direct);
        if let Some((prog, places)) = &self.names {
            let name = place_name(&prog.funcs.unpack(func as usize), places);
            perf_map(direct as *const u8, f.code.len as usize, &name);
        }
        let stack_maps = f.stack_maps.into_iter();
        placed.push(Compiled {
            func,
            // SAFETY: the trampoline was generated with the `NativeFn`
            // signature in the platform calling convention.
            entry: unsafe { std::mem::transmute::<usize, NativeFn>(entry) },
            entry_len: trampoline.len as usize,
            direct: direct as *const u8,
            sig: f.sig,
            code_len: f.code.len as usize,
            stack_maps: stack_maps
                .map(|(ret, span, offsets)| StackMap { ret, span, offsets })
                .collect(),
            src_locs: sums(&f.src_locs),
        });
        Some(direct)
    }

    /// The address to call helper `h` at.
    fn helper(&mut self, h: usize) -> Option<usize> {
        let own = *self.rt.0.get(h)? as usize;
        if let Some(at) = self.stubs[h] {
            return Some(at);
        }
        let ready = self.code.clone();
        let at = match ready.stub_of[h] {
            0 => own,
            stub => self.piece(&ready.stubs[stub as usize - 1], |_, _, _| Some(own))?,
        };
        self.stubs[h] = Some(at);
        Some(at)
    }

    /// Puts `piece` in place, calling what `address` gives (told its own
    /// address too); its address.
    fn piece(
        &mut self,
        piece: &Piece,
        mut address: impl FnMut(&mut Self, To, usize) -> Option<usize>,
    ) -> Option<usize> {
        let (bytes, align) = (&piece.bytes, piece.align as usize);
        let place = self.memory.reserve(bytes.len(), align)?;
        let own = place as usize;
        let mut code = bytes.to_vec();
        for call in &piece.calls {
            let to = address(self, call.to, own)?;
            let to = (to as i64).wrapping_add(call.addend);
            let at = call.at as usize;
            let distance = to.wrapping_sub((own + at) as i64);
            match call.form {
                Form::Address => code.get_mut(at..at + 8)?.copy_from_slice(&to.to_le_bytes()),
                Form::Distance => {
                    let distance = i32::try_from(distance).ok()?;
                    (code.get_mut(at..at + 4)?).copy_from_slice(&distance.to_le_bytes());
                }
                Form::Branch => {
                    let distance = i32::try_from(distance >> 2).ok()?;
                    if !(-(1 << 25)..1 << 25).contains(&distance) {
                        return None;
                    }
                    let word = code.get_mut(at..at + 4)?;
                    let op = u32::from_le_bytes(word.try_into().expect("4 bytes"));
                    let op = op & 0xfc00_0000 | distance as u32 & 0x03ff_ffff;
                    word.copy_from_slice(&op.to_le_bytes());
                }
            }
        }
        // SAFETY: the memory was reserved for as many bytes, and nothing
        // else refers to it yet.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), place, code.len()) };
        Some(own)
    }
}
