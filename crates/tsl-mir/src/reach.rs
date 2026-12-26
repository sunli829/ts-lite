//! Functions the program cannot call: dropped before the other passes (the
//! checker creates functions it does not use in the end: closures of lambdas
//! checked once more in another context, and the accessors of the object
//! literals among them).

use crate::{
    Block, ClassKind, DynRet, DynSig, FuncId, Function, Inst, Program, SourceLoc, Terminator,
    TypeDesc,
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
pub fn drop_unreachable_functions(prog: &mut Program, roots: &mut [FuncId]) -> usize {
    let (reached, live) = reached(prog, roots);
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
    if prog
        .classes
        .iter()
        .any(|c| has_dropped(&c.vtable, &places, unused))
        || prog
            .itables
            .iter()
            .any(|t| has_dropped(&t.methods, &places, unused))
    {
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
                types: Vec::new(),
            },
            source: SourceLoc::NONE,
            non_null: Vec::new(),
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
    dropped
}

fn has_dropped(funcs: &[FuncId], places: &[u32], unused: u32) -> bool {
    funcs.iter().any(|f| places[f.0 as usize] == unused)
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

/// By function, whether a call can reach it, and by class, whether it has
/// objects (see [`drop_unreachable_functions`]).
fn reached(prog: &Program, roots: &[FuncId]) -> (Vec<bool>, Vec<bool>) {
    let n = prog.funcs.len();
    let n_classes = prog.classes.len();
    let mut itables: Vec<Vec<usize>> = vec![Vec::new(); n_classes];
    let mut reached = vec![false; n];
    let mut live = vec![false; n_classes];
    let mut work: Vec<FuncId> = Vec::new();
    let mut classes: Vec<usize> = Vec::new();
    for (i, t) in prog.itables.iter().enumerate() {
        match itables.get_mut(t.class as usize) {
            Some(list) => list.push(i),
            // (A built-in type's.)
            None => work.extend(&t.methods),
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
    for (c, layout) in prog.classes.iter().enumerate() {
        // (The others the runtime makes, too: tuples of arrays, say.)
        if !matches!(layout.kind, ClassKind::ObjectLiteral | ClassKind::Plain) {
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
    loop {
        while let Some(c) = classes.pop() {
            if c >= n_classes || std::mem::replace(&mut live[c], true) {
                continue;
            }
            work.extend(&prog.classes[c].vtable);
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
        for b in &prog.funcs[f.0 as usize].blocks {
            for inst in &b.insts {
                match inst {
                    Inst::Call { func, .. } | Inst::NewClosure { func, .. } => work.push(*func),
                    Inst::NewObject { class, .. } => classes.push(*class as usize),
                    _ => {}
                }
            }
        }
    }
    (reached, live)
}
