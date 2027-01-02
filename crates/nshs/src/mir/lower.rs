//! Lowering from typed HIR to MIR.

use crate::diagnostics::names::MemberName;

mod casts;
mod expr;
mod layout;
mod ops;
mod place;
mod stmt;
mod tables;

use std::rc::Rc;

use casts::{cast_target_of, dyn_param, iface_meta, type_desc};
use layout::{layouts, mty, prim_kind, untyped_array_rows, ClassIndex};
use tables::Tables;

use crate::{
    diagnostics::{map::HashMap, shown_name, FileId, SourceMap, Span},
    hir,
    hir::{ExprKind, LabelId, Ty},
    mir::*,
};

/// Lowers a type-checked program. The program must not contain errors.
pub fn lower_program(prog: &hir::Program) -> Program {
    lower_program_with_sources(prog, None)
}

/// Lowers a type-checked program, resolving spans against `sources` to
/// populate per-instruction source locations for runtime stack traces.
pub fn lower_program_with_sources(prog: &hir::Program, sources: Option<&SourceMap>) -> Program {
    use crate::diagnostics::timing::part;
    let index = Rc::new(ClassIndex::new(prog));
    let mut tables = Tables::new(index.clone());
    let literal = |c: &hir::Class| c.parent.is_some() && c.kind == hir::ClassKind::ObjectLiteral;
    let classes = (0..).map(hir::ClassId).zip(&prog.classes);
    tables.literal_classes = (classes.filter(|(_, c)| literal(c)))
        .map(|(i, _)| i)
        .collect();
    let mut classes = part("lower: layouts", || layouts(prog));
    part("lower: field casts", || {
        for (c, l) in classes.iter_mut().enumerate() {
            l.field_casts = prog.classes[c]
                .fields
                .iter()
                .map(|f| dyn_param(prog, f.tag.unwrap_or(f.ty), &mut tables.casts))
                .collect();
            l.tags = (prog.classes[c].fields.iter().zip(&l.fields))
                .filter(|(f, _)| f.tag.is_some())
                .map(|(_, (offset, _))| *offset)
                .collect();
        }
    });
    let mut funcs: Vec<Function> = part("lower: functions", || {
        prog.funcs
            .iter()
            .map(|f| FnBuilder::new(prog, &classes, &index, &mut tables, sources, f).build(f))
            .collect()
    });
    for f in &prog.predicates {
        funcs[f.0 as usize].predicate = true;
    }
    for c in 0..classes.len() {
        let mut of = Some(c as u32);
        while let Some(k) = of {
            for i in 0..classes[c].assigned.len() {
                classes[c].assigned[i] |= tables.assigned.contains(&(k, i as u32));
            }
            of = classes[k as usize].parent;
        }
    }
    // (Closures of functions with a rest parameter: reflective calls pass
    // the arguments from its position on as its array.)
    tables
        .rest_funcs
        .extend(prog.rest_methods.iter().map(|f| f.0));
    for f in std::mem::take(&mut tables.rest_funcs) {
        if let Some(func) = funcs.get_mut(f as usize) {
            func.dyn_sig.rest = true;
        }
    }
    for (f, entry) in &prog.any_entries {
        if let Some(func) = funcs.get_mut(f.0 as usize) {
            func.dyn_sig.entry = Some(entry.0);
        }
    }
    for (f, info) in &prog.closures {
        if let Some(func) = funcs.get_mut(f.0 as usize) {
            func.dyn_sig.closure = info.clone();
        }
    }
    for (f, key) in &prog.closure_keys {
        if let Some(func) = funcs.get_mut(f.0 as usize) {
            func.dyn_sig.closure.key = *key;
        }
    }
    for (f, t) in std::mem::take(&mut tables.closure_types) {
        if let Some(func) = funcs.get_mut(f as usize) {
            if !func.dyn_sig.types.contains(&t) {
                func.dyn_sig.types.push(t);
            }
        }
    }
    let source_files = match sources {
        Some(sm) => (0..sm.len())
            .map(|i| shown_name(&sm.file(FileId(i as u32)).name).into_owned())
            .collect(),
        None => Vec::new(),
    };
    let itables = prog
        .itables
        .iter()
        .map(|t| match t.class {
            hir::Implementor::Class(class) => ITable {
                class: class.0,
                iface: t.iface.0,
                fields: t
                    .fields
                    .iter()
                    .map(|&f| match f {
                        hir::ABSENT_FIELD => (crate::mir::ABSENT_FIELD, ElemKind::F64),
                        f => classes[class.0 as usize].fields[f as usize],
                    })
                    .collect(),
                methods: t.methods.iter().map(|f| FuncId(f.0)).collect(),
            },
            hir::Implementor::Builtin(ty) => ITable {
                class: classes.len() as u32
                    + match ty.elem() {
                        Some(_) => crate::mir::BUILTIN_ROWS + tables.array_type_of(ty),
                        None => crate::mir::STR_ROW,
                    },
                iface: t.iface.0,
                fields: Vec::new(),
                methods: t.methods.iter().map(|f| FuncId(f.0)).collect(),
            },
        })
        .collect();
    let types = (prog.types.iter())
        .map(|t| type_desc(t, &mut tables))
        .collect();
    let itables = part("lower: untyped array rows", || {
        let array_type = |i: &hir::Iface| tables.casts.arrays.known(i.array?);
        let own: Vec<Option<u32>> = prog.ifaces.iter().map(array_type).collect();
        untyped_array_rows(
            itables,
            classes.len() as u32,
            &tables.casts.arrays.types,
            &own,
        )
    });
    let ifaces = part("lower: interfaces", || {
        prog.ifaces
            .iter()
            .map(|i| iface_meta(prog, i, &mut tables.casts))
            .collect()
    });
    // (Last: the casts of all the above are of array types too.)
    part("lower: array checks", || tables.array_checks(prog));
    tables.array_keys(prog);
    let errors = prog.errors.and_then(|e| {
        let base = &prog.classes[e.error.0 as usize];
        let offset = |name: &str| {
            let i = base.fields.iter().position(|f| f.name == name)?;
            Some(classes[e.error.0 as usize].fields[i].0)
        };
        Some(ErrorInfo {
            error: e.error.0,
            type_error: e.type_error.0,
            range_error: e.range_error.0,
            syntax_error: e.syntax_error.0,
            name_offset: offset("name")?,
            message_offset: offset("message")?,
            stack_offset: offset("stack")?,
        })
    });
    Program {
        funcs,
        errors,
        classes,
        n_ifaces: prog.ifaces.len() as u32,
        itables,
        ifaces,
        array_types: std::mem::take(&mut tables.casts.arrays.types),
        globals: prog
            .globals
            .iter()
            .map(|g| mty(g.ty).unwrap_or(MTy::I32))
            .collect(),
        constants: prog.globals.iter().map(|g| g.constant).collect(),
        global_keys: match prog.type_keys.is_empty() {
            true => Vec::new(),
            false => prog.globals.iter().map(|g| g.key).collect(),
        },
        casts: tables.casts.list,
        types,
        n_ics: tables.n_ics,
        key_lists: std::mem::take(&mut tables.key_lists),
        own_lists: std::mem::take(&mut tables.own_lists),
        source_files,
        positions: std::mem::take(&mut tables.positions),
        inline_locs: Vec::new(),
        strings: tables.strings,
        init: FuncId(prog.init.0),
        hosts: prog
            .hosts
            .iter()
            .map(|h| {
                let mut params: Vec<MTy> = h.params.iter().filter_map(|&t| mty(t)).collect();
                let mut ret = mty(h.ret);
                // An async host function is called with the callbacks that
                // settle its promise, and returns nothing.
                if h.kind == hir::HostKind::AsyncFunction {
                    params.extend([MTy::Ref, MTy::Ref]);
                    ret = None;
                }
                HostSig {
                    name: h.name.clone(),
                    params,
                    ret,
                }
            })
            .collect(),
    }
}

struct PartialBlock {
    insts: Vec<Inst>,
    locs: Vec<SourceLoc>,
    term: Option<Terminator>,
    term_loc: SourceLoc,
    handler: Option<(BlockId, Var)>,
}

/// An enclosing `finally` block: its statements and the depth of the
/// handler stack outside its `try`.
#[derive(Clone)]
struct Finally {
    stmts: Vec<hir::Stmt>,
    handler_depth: usize,
}

struct FnBuilder<'a> {
    classes: &'a [ClassLayout],
    index: &'a ClassIndex,
    tables: &'a mut Tables,
    vars: Vec<MTy>,
    blocks: Vec<PartialBlock>,
    cur: BlockId,
    locals: Vec<Var>,
    /// See [`Function::non_null`].
    non_null: Vec<bool>,
    /// Whether the function is a class's constructor.
    ctor: bool,
    /// Whether it returns a value.
    returns: bool,
    /// Which locals live in a box (`locals[i]` is then the box).
    boxed: Vec<bool>,
    /// Boxed parameters: (value variable, box variable).
    boxed_params: Vec<(Var, Var, bool)>,
    /// `label -> (break target, continue target, finally depth)`.
    jumps: HashMap<LabelId, (BlockId, Option<BlockId>, usize)>,
    /// Active exception handlers, innermost last.
    handlers: Vec<(BlockId, Var)>,
    /// Active `finally` blocks, innermost last.
    finallies: Vec<Finally>,
    sources: Option<&'a SourceMap>,
    func_loc: SourceLoc,
    cur_loc: SourceLoc,
    prog: &'a hir::Program,
}

impl<'a> FnBuilder<'a> {
    /// Fails with JavaScript's `TypeError` when `v` is `null` or
    /// `undefined`, naming property `name`.
    fn deref_named(&mut self, v: Var, op: NullOp, name: &str) {
        // (An accessor's property.)
        let name = name.getter_of().unwrap_or(name);
        let key = NullKey::Name(self.tables.intern(name));
        self.emit(Inst::CheckNonNull { src: v, op, key });
    }

    /// Branches on condition `cond`: `&&`, `||` and `!` become control flow
    /// instead of computing a boolean.
    fn branch_on(&mut self, cond: &hir::Expr, then: BlockId, else_: BlockId) {
        match &cond.kind {
            ExprKind::Logical { and, lhs, rhs } => {
                let mid = self.new_block();
                if *and {
                    self.branch_on(lhs, mid, else_);
                } else {
                    self.branch_on(lhs, then, mid);
                }
                self.switch_to(mid);
                self.branch_on(rhs, then, else_);
            }
            ExprKind::Unary {
                op: hir::UnOp::Not,
                expr,
            } if expr.ty.repr() == Ty::Bool => self.branch_on(expr, else_, then),
            _ => {
                let c = self.expr(cond).expect("condition value");
                self.terminate(Terminator::Branch {
                    cond: c,
                    then,
                    else_,
                });
            }
        }
    }

    fn cast_target(&mut self, t: Ty) -> CastTarget {
        cast_target_of(self.prog, t, &mut self.tables.casts)
            .unwrap_or_else(|| panic!("a castable type: {t}"))
    }

    fn new(
        prog: &'a hir::Program,
        classes: &'a [ClassLayout],
        index: &'a ClassIndex,
        tables: &'a mut Tables,
        sources: Option<&'a SourceMap>,
        f: &hir::Function,
    ) -> Self {
        let func_loc = tables.loc(sources, f.span);
        let mut b = Self {
            classes,
            index,
            tables,
            vars: Vec::new(),
            ctor: f.name.ends_with(".constructor"),
            returns: mty(f.ret).is_some(),
            blocks: Vec::new(),
            cur: BlockId(0),
            locals: Vec::new(),
            non_null: Vec::new(),
            boxed: f.locals.iter().map(|l| l.boxed).collect(),
            boxed_params: Vec::new(),
            jumps: HashMap::default(),
            handlers: Vec::new(),
            finallies: Vec::new(),
            sources,
            func_loc,
            cur_loc: func_loc,
            prog,
        };
        // Parameters come first so that they are `Var(0)..Var(n)`.
        for &p in &f.params {
            let ty = mty(f.locals[p.0 as usize].ty).unwrap_or(MTy::Ref);
            let v = b.new_var(ty);
            debug_assert_eq!(v.0, p.0);
        }
        for (i, l) in f.locals.iter().enumerate() {
            let value_ty = mty(l.ty).unwrap_or(MTy::Ref);
            if l.boxed {
                let boxv = b.new_var(MTy::Ref);
                if i < f.params.len() {
                    b.boxed_params
                        .push((Var(i as u32), boxv, value_ty.is_ref()));
                }
                b.locals.push(boxv);
            } else if i < f.params.len() {
                b.locals.push(Var(i as u32));
            } else {
                let v = b.new_var(value_ty);
                b.locals.push(v);
            }
        }
        // (A method's receiver: calls check it.)
        if f.captures.is_none()
            && f.params.first().is_some_and(|p| {
                let l = &f.locals[p.0 as usize];
                l.name == "this" && !l.boxed && l.ty.is_reference()
            })
        {
            b.non_null = vec![true];
        }
        b.cur = b.new_block();
        b
    }

    /// Whether block `b` may be reached: the entry, or the target of a jump
    /// or a handler (unreached blocks end in `Unreachable`).
    fn may_reach(&self, b: BlockId) -> bool {
        b == BlockId(0)
            || self.blocks.iter().any(|pb| {
                pb.handler.is_some_and(|(h, _)| h == b)
                    || match pb.term {
                        Some(Terminator::Jump(t)) => t == b,
                        Some(Terminator::Branch { then, else_, .. }) => then == b || else_ == b,
                        _ => false,
                    }
            })
    }

    fn build(mut self, f: &hir::Function) -> Function {
        for (value, boxv, is_ref) in std::mem::take(&mut self.boxed_params) {
            self.emit(Inst::BoxNew { dst: boxv, is_ref });
            self.emit(Inst::BoxSet { boxed: boxv, value });
        }
        self.stmts(&f.body);
        if self.blocks[self.cur.0 as usize].term.is_none() && self.may_reach(self.cur) {
            // Falling off the end returns `undefined` (reached by a value
            // outside its type, e.g. past an exhaustive `switch`).
            let term = match mty(f.ret) {
                None => Terminator::Return(None),
                Some(t) => Terminator::Return(Some(self.missing(t))),
            };
            self.terminate(term);
        }
        let dyn_sig = DynSig {
            params: f
                .params
                .iter()
                .map(|p| {
                    let t = f.locals[p.0 as usize].ty;
                    dyn_param(self.prog, t, &mut self.tables.casts)
                })
                .collect(),
            ret: match f.ret {
                t if t.is_numeric() || t.repr() == Ty::Bool => DynRet::Prim(prim_kind(t)),
                t if !t.is_reference() => DynRet::Void,
                _ => DynRet::Ref,
            },
            rest: false,
            entry: None,
            types: Vec::new(),
            closure: Default::default(),
        };
        Function {
            dyn_sig,
            name: f.name.clone(),
            params: (0..f.params.len() as u32).map(Var).collect(),
            ret: mty(f.ret),
            vars: self.vars,
            blocks: self
                .blocks
                .into_iter()
                .map(|b| Block {
                    insts: b.insts,
                    locs: b.locs,
                    term: b.term.unwrap_or(Terminator::Unreachable),
                    term_loc: b.term_loc,
                    handler: b.handler,
                })
                .collect(),
            captures: f.captures.as_ref().map(|cs| {
                cs.iter()
                    .map(|c| c.boxed || mty(c.ty).is_some_and(|m| m.is_ref()))
                    .collect()
            }),
            source: self.func_loc,
            non_null: self.non_null,
            predicate: false,
        }
    }

    fn with_span<R>(&mut self, span: Span, f: impl FnOnce(&mut Self) -> R) -> R {
        let loc = self.tables.loc(self.sources, span);
        if loc.is_valid() {
            let prev = std::mem::replace(&mut self.cur_loc, loc);
            let out = f(self);
            self.cur_loc = prev;
            out
        } else {
            f(self)
        }
    }

    fn new_var(&mut self, ty: MTy) -> Var {
        self.vars.push(ty);
        Var(self.vars.len() as u32 - 1)
    }

    fn new_block(&mut self) -> BlockId {
        self.blocks.push(PartialBlock {
            insts: Vec::new(),
            locs: Vec::new(),
            term: None,
            term_loc: SourceLoc::NONE,
            handler: self.handlers.last().copied(),
        });
        BlockId(self.blocks.len() as u32 - 1)
    }

    fn emit(&mut self, inst: Inst) {
        let b = &mut self.blocks[self.cur.0 as usize];
        b.insts.push(inst);
        b.locs.push(self.cur_loc);
    }

    /// Ends the current block and continues in a fresh (unreachable) one.
    fn terminate(&mut self, term: Terminator) {
        let b = &mut self.blocks[self.cur.0 as usize];
        if b.term.is_none() {
            b.term = Some(term);
            b.term_loc = self.cur_loc;
        }
    }

    fn switch_to(&mut self, block: BlockId) {
        self.cur = block;
    }

    fn jump(&mut self, target: BlockId) {
        self.terminate(Terminator::Jump(target));
    }

    fn after_jump(&mut self) {
        let dead = self.new_block();
        self.switch_to(dead);
    }
}
