//! Functions the program cannot call: dropped before the other passes (the
//! checker creates functions it does not use in the end: closures of lambdas
//! checked once more in another context, and the accessors of the object
//! literals among them).

use crate::{
    diagnostics::map::{HashMap, HashSet},
    mir::{
        Block, CastTarget, ClassKind, DynParam, DynRet, DynSig, FuncId, Function, Inst, Intrinsic,
        Program, SourceLoc, Terminator, TypeDesc,
    },
};

/// Drops the functions no call can reach; the others get new indices, and
/// so do `roots`, the functions the host calls (the exported ones). Returns
/// how many. (A function whose code was inlined stays without its body: its
/// name is in stack traces.)
///
/// Calls start at the program's start, `roots`, the functions making values
/// read by name of a property's type, and the methods (vtables and itables)
/// of the classes with objects: those a reached function or the runtime
/// makes. The itables of the other classes go too: an interface left with
/// one implementation, or whose implementations agree on a member, needs no
/// lookup (see `devirtualize_interfaces`).
///
/// The prelude's constants nothing reads are not made, but for those whose
/// keys ([`Program::global_keys`]) are in `made`; they lose their keys.
pub fn drop_unreachable_functions(
    prog: &mut Program,
    roots: &mut [FuncId],
    made: &HashSet<u64>,
) -> usize {
    let (reached, live) = reached(prog, roots, made);
    let init = prog.init.0 as usize;
    if !prog.global_keys.is_empty() {
        let calls = prog.funcs[init].blocks.iter().flat_map(|b| &b.insts);
        let unmade: Vec<u32> = calls
            .filter_map(|i| match i {
                Inst::Call { func, .. } if !reached[func.0 as usize] => constant_made(prog, *func),
                _ => None,
            })
            .collect();
        for global in unmade {
            prog.global_keys[global as usize] = 0;
        }
    }
    for b in 0..prog.funcs[init].blocks.len() {
        let block = &prog.funcs[init].blocks[b];
        let made: Vec<bool> = (block.insts.iter())
            .map(|i| !matches!(i, Inst::Call { func, .. } if !reached[func.0 as usize]))
            .collect();
        let block = &mut prog.funcs[init].blocks[b];
        let mut kept = made.iter();
        block.insts.retain(|_| *kept.next().expect("one each"));
        let mut kept = made.iter();
        block.locs.retain(|_| *kept.next().expect("one each"));
    }
    prog.itables
        .retain(|t| live.get(t.class as usize).is_none_or(|l| *l));
    let mut keep = reached.clone();
    for l in &prog.inline_locs {
        keep[l.func.0 as usize] = true;
    }
    // (What the entries of classes without objects become.)
    let unused = prog.funcs.len() as u32;
    let mut places = vec![unused; prog.funcs.len()];
    let mut kept = 0;
    for (place, _) in places.iter_mut().zip(&keep).filter(|(_, k)| **k) {
        *place = kept;
        kept += 1;
    }
    let dropped = prog.funcs.len() - kept as usize;
    let mut i = 0;
    prog.funcs.retain_mut(|f| {
        if keep[i] && !reached[i] {
            drop_body(f);
        }
        i += 1;
        keep[i - 1]
    });
    // One function without a body stands for all dropped ones.
    let dropped_of = |funcs: &[FuncId]| funcs.iter().any(|f| places[f.0 as usize] == unused);
    let mut named = (prog.classes.iter().any(|c| dropped_of(&c.vtable)))
        || prog.itables.iter().any(|t| dropped_of(&t.methods));
    for t in &mut prog.casts {
        t.each_adapter(&mut |f| named |= places[*f as usize] == unused);
    }
    if named {
        let mut f = Function {
            name: "<unused>".into(),
            params: Vec::new(),
            ret: None,
            vars: Vec::new(),
            blocks: Vec::new(),
            captures: None,
            dyn_sig: DynSig {
                params: Vec::new(),
                ret: DynRet::Void,
                rest: false,
                entry: None,
                types: Vec::new(),
                closure: Default::default(),
            },
            source: SourceLoc::NONE,
            non_null: Vec::new(),
            predicate: false,
        };
        drop_body(&mut f);
        prog.funcs.push(f);
        for p in places.iter_mut().filter(|p| **p == unused) {
            *p = kept;
        }
    }
    let to_new = |f: &mut FuncId| f.0 = places[f.0 as usize];
    to_new(&mut prog.init);
    roots.iter_mut().for_each(to_new);
    for c in &mut prog.classes {
        c.vtable.iter_mut().for_each(to_new);
    }
    for t in &mut prog.itables {
        t.methods.iter_mut().for_each(to_new);
    }
    for i in &mut prog.ifaces {
        let adapters = i.fields.iter_mut().map(|f| &mut f.adapter);
        for a in adapters
            .chain(i.methods.iter_mut().map(|m| &mut m.adapter))
            .flatten()
        {
            *a = places[*a as usize];
        }
    }
    for t in &mut prog.casts {
        t.each_adapter(&mut |f| *f = places[*f as usize]);
    }
    for l in &mut prog.inline_locs {
        to_new(&mut l.func);
    }
    for inst in prog
        .funcs
        .iter_mut()
        .flat_map(|f| &mut f.blocks)
        .flat_map(|b| &mut b.insts)
    {
        if let Inst::Call { func, .. } | Inst::NewClosure { func, .. } = inst {
            to_new(func);
        }
    }
    for f in &mut prog.funcs {
        let sig = &mut f.dyn_sig;
        for f in sig.entry.iter_mut().chain(&mut sig.closure.method) {
            *f = places[*f as usize];
        }
    }
    dropped
}

/// Gives `f` a body of one unreachable block.
fn drop_body(f: &mut Function) {
    f.vars.truncate(f.params.len());
    f.non_null.truncate(f.params.len());
    f.blocks = vec![Block {
        insts: Vec::new(),
        locs: Vec::new(),
        term: Terminator::Unreachable,
        term_loc: SourceLoc::NONE,
        handler: None,
    }];
}

/// The constant `func` makes, where it only does that
/// ([`crate::hir::LAZY_INIT`]).
fn constant_made(prog: &Program, func: FuncId) -> Option<u32> {
    let f = &prog.funcs[func.0 as usize];
    if !f.name.starts_with(crate::hir::LAZY_INIT) {
        return None;
    }
    let insts = || f.blocks.iter().flat_map(|b| &b.insts);
    // (Not the variable telling that it ran, which it reads.)
    let read =
        |g: u32| insts().any(|i| matches!(i, Inst::GlobalGet { global, .. } if *global == g));
    insts().find_map(|i| match i {
        Inst::GlobalSet { global, .. } if !read(*global) => Some(*global),
        _ => None,
    })
}

/// The casts ([`Program::casts`]) that code uses.
struct Casts<'p> {
    prog: &'p Program,
    used: Vec<bool>,
}

impl Casts<'_> {
    /// Cast `i` is used: the functions it makes values with may be called.
    fn reach(&mut self, i: u32, work: &mut Vec<FuncId>) {
        let Some(used) = self.used.get_mut(i as usize) else {
            return;
        };
        if std::mem::replace(used, true) {
            return;
        }
        let mut within = Vec::new();
        self.prog.casts[i as usize].each(&mut |t| match t {
            CastTarget::Rec(i) => within.push(*i),
            CastTarget::Func { adapter, .. } => work.extend(adapter.map(FuncId)),
            _ => {}
        });
        for i in within {
            self.reach(i, work);
        }
    }

    fn reach_of(&mut self, param: &DynParam, work: &mut Vec<FuncId>) {
        if let DynParam::Cast(i) = param {
            self.reach(*i, work);
        }
    }
}

/// By function, whether a call can reach it, and by class, whether it has
/// objects (see [`drop_unreachable_functions`]).
fn reached(prog: &Program, roots: &[FuncId], made: &HashSet<u64>) -> (Vec<bool>, Vec<bool>) {
    let n = prog.funcs.len();
    let n_classes = prog.classes.len();
    let mut itables: Vec<Vec<usize>> = vec![Vec::new(); n_classes];
    let mut reached = vec![false; n];
    let mut live = vec![false; n_classes];
    let mut work: Vec<FuncId> = Vec::new();
    let mut classes: Vec<usize> = Vec::new();
    // The globals read, and what makes the constants not read yet.
    let mut read: HashSet<u32> = HashSet::default();
    let mut constants: HashMap<u32, Vec<FuncId>> = HashMap::default();
    // By interface, the methods of the built-in types, whose values any code
    // may make: reached once some call is of the interface's.
    let mut builtin: HashMap<u32, Vec<FuncId>> = HashMap::default();
    for (i, t) in prog.itables.iter().enumerate() {
        match itables.get_mut(t.class as usize) {
            Some(list) => list.push(i),
            None => builtin.entry(t.iface).or_default().extend(&t.methods),
        }
    }
    work.push(prog.init);
    work.extend(roots);
    for i in &prog.ifaces {
        let adapters = i.fields.iter().map(|f| f.adapter);
        work.extend(
            adapters
                .chain(i.methods.iter().map(|m| m.adapter))
                .flatten()
                .map(FuncId),
        );
    }
    let mut casts = Casts {
        prog,
        used: vec![false; prog.casts.len()],
    };
    for t in &prog.array_types {
        for i in t.index_checks.iter().chain([&t.check]).flatten() {
            casts.reach(*i, &mut work);
        }
    }
    for i in &prog.ifaces {
        let fields = i.fields.iter().map(|f| &f.cast);
        for p in fields.chain(i.methods.iter().filter_map(|m| m.ret.as_ref())) {
            casts.reach_of(p, &mut work);
        }
    }
    for (c, layout) in prog.classes.iter().enumerate() {
        // (The others the runtime makes, too: tuples of arrays, say. Typed
        // arrays only their constructors make.)
        let by_code = matches!(layout.kind, ClassKind::TypedArray(_));
        if !layout.kind.is_plain() && !by_code {
            classes.push(c);
        }
    }
    if let Some(e) = &prog.errors {
        classes.extend([e.error, e.type_error, e.range_error, e.syntax_error].map(|c| c as usize));
    }
    for t in &prog.types {
        if let TypeDesc::Object { class, .. } = t {
            classes.push(*class as usize);
        }
    }
    // (What calls through `any` call for functions, when there are such
    // calls.)
    let (mut dynamic, mut entries) = (false, Vec::new());
    loop {
        while let Some(c) = classes.pop() {
            if c >= n_classes || std::mem::replace(&mut live[c], true) {
                continue;
            }
            work.extend(&prog.classes[c].vtable);
            for p in &prog.classes[c].field_casts {
                casts.reach_of(p, &mut work);
            }
            for &i in &itables[c] {
                work.extend(&prog.itables[i].methods);
            }
        }
        let Some(f) = work.pop() else {
            break;
        };
        match reached.get_mut(f.0 as usize) {
            Some(r) if !*r => *r = true,
            _ => continue,
        }
        for p in &prog.funcs[f.0 as usize].dyn_sig.params {
            casts.reach_of(p, &mut work);
        }
        match prog.funcs[f.0 as usize].dyn_sig.entry {
            Some(entry) if dynamic => work.push(FuncId(entry)),
            Some(entry) => entries.push(FuncId(entry)),
            None => {}
        }
        work.extend(prog.funcs[f.0 as usize].dyn_sig.closure.method.map(FuncId));
        let in_init = f == prog.init;
        for b in &prog.funcs[f.0 as usize].blocks {
            for inst in &b.insts {
                match inst {
                    Inst::Call { func, .. } if in_init => match constant_made(prog, *func) {
                        Some(global)
                            if !read.contains(&global)
                                && !(prog.global_keys.get(global as usize))
                                    .is_some_and(|key| made.contains(key)) =>
                        {
                            constants.entry(global).or_default().push(*func);
                        }
                        _ => work.push(*func),
                    },
                    Inst::GlobalGet { global, .. } => {
                        read.insert(*global);
                        work.extend(constants.remove(global).into_iter().flatten());
                    }
                    Inst::Call { func, .. } | Inst::NewClosure { func, .. } => work.push(*func),
                    Inst::CallIface { iface, .. } => {
                        work.extend(builtin.remove(iface).into_iter().flatten());
                    }
                    Inst::NewObject { class, .. } => classes.push(*class as usize),
                    Inst::CheckedCast { target, .. } => casts.reach(*target, &mut work),
                    // (An object of any class.)
                    Inst::Intrinsic {
                        op: Intrinsic::AnyBlank,
                        ..
                    } => classes.extend(0..n_classes),
                    Inst::DynCall { args, .. } if !args.is_empty() => {
                        dynamic = true;
                        work.append(&mut entries);
                    }
                    _ => {}
                }
            }
        }
    }
    (reached, live)
}
