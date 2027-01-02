//! Goes through the functions until nothing changes.

use std::rc::Rc;

use super::{
    members::{named_field, named_getter},
    narrow::{narrowings, type_test, Narrowed},
    types::boxed,
    Cell, Flow, Origin, Set, Sets, Source,
};
use crate::{
    diagnostics::names::MemberName,
    mir::{
        BlockId, CastTarget, ClassKind, Const, DynParam, ElemKind, Function, Inst, Intrinsic,
        Program, Terminator, TypeOfTag, TypeTest, Var, ABSENT_FIELD, NO_CLASS,
    },
};

impl<'p> Flow<'p> {
    pub(super) fn run(&mut self) {
        while let Some(f) = self.work.pop_front() {
            self.queued[f as usize] = false;
            self.function(f);
        }
    }

    /// Goes through function `f` until nothing changes.
    fn function(&mut self, f: u32) {
        let prog = self.prog;
        let func = &prog.funcs[f as usize];
        let mut vars = std::mem::take(&mut self.vars[f as usize]);
        for (i, p) in func.params.iter().enumerate() {
            if func.vars[p.0 as usize].is_ref() {
                vars[p.0 as usize] = self.read(Cell::Param(f, i as u32), f);
            }
        }
        for b in &func.blocks {
            if let Some((_, caught)) = b.handler {
                let s = self.sets.any(Source::Caught);
                self.define(&mut vars, caught, s);
            }
        }
        let known = match self.known.get(&f) {
            Some(n) => n.clone(),
            None => {
                let n = Rc::new(narrowings(func, &self.tests));
                self.known.insert(f, n.clone());
                n
            }
        };
        let mut narrowed = Narrowed::default();
        // (Not taken: `f` may call itself.)
        let mut live = self.live[f as usize].clone().expect("called");
        loop {
            let mut changed = false;
            let mut back = false;
            let mut next_box = self.first_box[f as usize];
            for (i, b) in func.blocks.iter().enumerate() {
                if !live[i] {
                    next_box += boxes(&b.insts);
                    continue;
                }
                let mut leads = |to: BlockId| {
                    let to = to.0 as usize;
                    back |= !std::mem::replace(&mut live[to], true) && to <= i;
                };
                if let Some((handler, _)) = b.handler {
                    leads(handler);
                }
                let whole = self.enter_block(&mut vars, &known, i, &mut narrowed);
                let Some(whole) = whole else {
                    next_box += boxes(&b.insts);
                    continue;
                };
                let mut ends = false;
                for (k, inst) in b.insts.iter().enumerate() {
                    if self.ends(func, &vars, inst).is_some() {
                        next_box += boxes(&b.insts[k..]);
                        ends = true;
                        break;
                    }
                    if let Inst::BoxNew { dst, .. } = inst {
                        let s = self.sets.one(Origin::Box(next_box));
                        next_box += 1;
                        changed |= self.define(&mut vars, *dst, s);
                        continue;
                    }
                    let s = self.inst(f, func, &vars, inst);
                    if let Some(d) = inst.def() {
                        if func.vars[d.0 as usize].is_ref() {
                            changed |= self.define(&mut vars, d, s);
                        }
                    }
                }
                match b.term {
                    _ if ends => {}
                    Terminator::Return(Some(v)) if func.vars[v.0 as usize].is_ref() => {
                        self.write(Cell::Ret(f), vars[v.0 as usize]);
                    }
                    Terminator::Throw(v) => self.lose(vars[v.0 as usize]),
                    Terminator::Jump(to) => leads(to),
                    Terminator::Branch { cond, then, else_ } => {
                        let (yes, no) = self.branches(func, &vars, b, cond);
                        if yes {
                            leads(then);
                        }
                        if no {
                            leads(else_);
                        }
                    }
                    _ => {}
                }
                self.leave_block(&mut vars, whole);
                if !self.losing.is_empty() || self.reseen {
                    self.settle_lost();
                }
            }
            if !back && (!changed || !self.repeats[f as usize]) {
                break;
            }
        }
        self.live[f as usize] = Some(live);
        self.vars[f as usize] = vars;
    }

    /// Whether what follows `inst` cannot run, as no value but `null` and
    /// `undefined` gets where one is needed (each such use comes after a
    /// check, see [`crate::mir::insert_null_checks`]): from `inst` on
    /// (`Some(true)`), or after it (`Some(false)`: the check, which throws).
    pub(super) fn ends(&self, f: &Function, vars: &[Set], inst: &Inst) -> Option<bool> {
        let none = |v: Var| f.vars[v.0 as usize].is_ref() && vars[v.0 as usize] == Sets::EMPTY;
        match inst {
            // (Reading or calling them throws too.)
            Inst::CheckNonNull { src: v, .. }
            | Inst::DynGet { object: v, .. }
            | Inst::DynIndex { object: v, .. }
            | Inst::DynCall {
                callee: v,
                name: None,
                ..
            } => none(*v).then_some(false),
            // (No function either.)
            Inst::CallClosure { args, .. } => (self.sets.get(vars[args[0].0 as usize]).iter())
                .all(|o| !matches!(o, Origin::Any(_) | Origin::Func(_)))
                .then_some(true),
            _ => {
                let mut any = false;
                crate::mir::nullcheck::derefs(inst, |v| any |= none(v));
                any.then_some(true)
            }
        }
    }

    /// Whether the branch on `cond` at the end of `b` may be taken, and
    /// whether it may not.
    fn branches(
        &self,
        f: &Function,
        vars: &[Set],
        b: &crate::mir::Block,
        cond: Var,
    ) -> (bool, bool) {
        let def = b.insts.iter().rev().find(|i| i.def() == Some(cond));
        if let Some(Inst::Const {
            value: Const::Bool(is),
            ..
        }) = def
        {
            return (*is, !*is);
        }
        let Some((src, test)) = def.and_then(|i| type_test(i, &self.tests)) else {
            return (true, true);
        };
        if !f.vars[src.0 as usize].is_ref() {
            return (true, true);
        }
        let null = !f.is_non_null(src);
        let of = self.sets.get(vars[src.0 as usize]);
        match test {
            TypeTest::Nullish => (null, !of.is_empty()),
            TypeTest::Null | TypeTest::Undefined => (null, null || !of.is_empty()),
            _ => {
                let may = |is: bool| of.iter().any(|&o| self.types.passes(o, test) != Some(!is));
                let object = test == TypeTest::TypeOf(TypeOfTag::Object);
                (may(true) || null && object, may(false) || null)
            }
        }
    }

    /// The origins of `s` whose values may pass `test` (or fail it).
    pub(super) fn passing(&mut self, s: Set, test: TypeTest, passes: bool) -> Set {
        if s == Sets::EMPTY || s == Sets::FULL {
            return s;
        }
        if let Some(&s) = self.passing.get(&(s, test, passes)) {
            return s;
        }
        let all = self.sets.get(s);
        let left: Vec<Origin> = (all.iter().copied())
            .filter(|&o| self.types.passes(o, test) != Some(!passes))
            .collect();
        let left = if left.len() == all.len() {
            s
        } else {
            self.sets.make(left)
        };
        self.passing.insert((s, test, passes), left);
        left
    }

    fn define(&mut self, vars: &mut [Set], v: Var, s: Set) -> bool {
        let old = vars[v.0 as usize];
        let new = self.join(old, s);
        vars[v.0 as usize] = new;
        new != old
    }

    fn lose_all(&mut self, vars: &[Set], args: &[Var]) {
        for a in args {
            self.lose(vars[a.0 as usize]);
        }
    }

    /// Calls `func` with `args` (the first one of origin `this`, when
    /// given); what it returns.
    pub(super) fn call(
        &mut self,
        f: u32,
        func: u32,
        vars: &[Set],
        args: &[Var],
        this: Option<Set>,
    ) -> Set {
        self.reach(func);
        let callee = &self.prog.funcs[func as usize];
        for (i, a) in args.iter().enumerate().take(callee.params.len()) {
            let s = match this {
                Some(this) if i == 0 => this,
                _ => vars[a.0 as usize],
            };
            if s != Sets::EMPTY {
                self.write(Cell::Param(func, i as u32), s);
            }
        }
        if callee.ret.is_some_and(|t| t.is_ref()) {
            self.read(Cell::Ret(func), f)
        } else {
            Sets::EMPTY
        }
    }

    /// What reading a property of `object` (of origin `this`) by its name
    /// gives in `f` when it is accessor `get`: a number or boolean boxed.
    fn got(&mut self, f: u32, get: u32, vars: &[Set], object: Var, this: Set) -> Set {
        let s = self.call(f, get, vars, &[object], Some(this));
        match self.prog.funcs[get as usize].ret.and_then(|t| t.prim()) {
            Some(p) => self.sets.one(boxed(p)),
            None => s,
        }
    }

    /// The join of what `each` gives for every origin of the values of
    /// `s` (nothing for one that no value there can have: the types checked
    /// at compile time and by casts rule it out, as reading a field of a
    /// string); when some are unknown, or `each` cannot tell (`None`), `args`
    /// are lost and the result may be unknown too.
    fn each(
        &mut self,
        s: Set,
        vars: &[Set],
        args: &[Var],
        mut each: impl FnMut(&mut Self, Origin, Set) -> Option<Set>,
    ) -> Set {
        let mut all = Sets::EMPTY;
        let mut known = true;
        for &o in self.sets.get(s).iter() {
            let one = self.sets.one(o);
            // (What an unknown value holds comes from where it does.)
            if let Origin::Any(_) = o {
                known = false;
                all = self.join(all, one);
                continue;
            }
            match each(self, o, one) {
                Some(s) => all = self.join(all, s),
                None => {
                    self.lose(one);
                    known = false;
                    let other = self.sets.any(Source::Other);
                    all = self.join(all, other);
                }
            }
        }
        if !known {
            self.lose_all(vars, args);
        }
        all
    }

    /// What a cast to `to` gives for values of origin `o` (`this`).
    pub(super) fn cast(&mut self, o: Origin, this: Set, to: Option<&CastTarget>) -> Set {
        let (same, made) = to.map_or((true, true), |to| self.types.cast(o, to));
        let mut s = if same { this } else { Sets::EMPTY };
        if made && matches!(o, Origin::Num | Origin::Int) {
            for number in [Origin::Num, Origin::Int] {
                let number = self.sets.one(number);
                s = self.join(s, number);
            }
        } else if made {
            self.lose(this);
            let made = self.sets.any(Source::Cast);
            s = self.join(s, made);
        }
        s
    }

    /// What function `f` gets for property `name` of `object`, for its
    /// values of origin `o` (`this`), which have it, read by its name as an
    /// interface's: `to` says how it becomes the interface's type, and for
    /// a function type the classes whose properties have it already.
    pub(super) fn named(
        &mut self,
        f: u32,
        vars: &[Set],
        object: Var,
        (o, this): (Origin, Set),
        name: &str,
        (to, classes): (&DynParam, Option<&[u32]>),
    ) -> Option<Set> {
        let Origin::Class(k) = o else { return None };
        if !self.types.plain(k) || classes.is_some_and(|c| !c.contains(&k)) {
            return None;
        }
        let v = match named_getter(self.prog, k, name) {
            Some(get) => self.got(f, get, vars, object, this),
            None => match named_field(self.prog, k, name)? {
                (off, elem) if elem.is_ref() => self.read(Cell::Field(k, off), f),
                (_, elem) => self.sets.one(boxed(elem.prim().expect("a primitive"))),
            },
        };
        let DynParam::Cast(to) = to else {
            return Some(v);
        };
        if classes.is_some() {
            return Some(v);
        }
        let to = self.prog.casts.get(*to as usize);
        let mut all = Sets::EMPTY;
        for &o in self.sets.get(v).iter() {
            let one = self.sets.one(o);
            let s = self.cast(o, one, to);
            all = self.join(all, s);
        }
        Some(all)
    }

    /// The effects of `inst` of function `f`; what its result holds.
    fn inst(&mut self, f: u32, func: &Function, vars: &[Set], inst: &Inst) -> Set {
        let prog = self.prog;
        let at = |v: &Var| vars[v.0 as usize];
        let is_ref = |v: &Var| func.vars[v.0 as usize].is_ref();
        match inst {
            Inst::Const { value, .. } => match value {
                Const::Null | Const::Undefined => Sets::EMPTY,
                Const::Str(_) => self.sets.one(Origin::Str),
                Const::Bool(_) => self.sets.one(Origin::Bool),
                Const::F64(_) => self.sets.one(Origin::Num),
                Const::I32(_) | Const::I64(_) | Const::F32(_) => self.sets.one(Origin::Int),
            },
            Inst::Copy { src, .. } => at(src),
            Inst::NewObject { class, .. } => self.sets.one(Origin::Class(*class)),
            Inst::NewClosure {
                func: of, captures, ..
            } => {
                for (i, c) in captures.iter().enumerate() {
                    if is_ref(c) {
                        self.write(Cell::Capture(of.0, i as u32), at(c));
                    }
                }
                self.sets.one(Origin::Func(of.0))
            }
            Inst::CaptureGet { env, index, dst } if is_ref(dst) => {
                self.each(at(env), vars, &[], |c, o, _| match o {
                    Origin::Func(of) => Some(c.read(Cell::Capture(of, *index), f)),
                    _ => Some(Sets::EMPTY),
                })
            }
            Inst::CaptureSet { env, index, value } if is_ref(value) => {
                let v = at(value);
                self.each(at(env), vars, &[*value], |c, o, _| match o {
                    Origin::Func(of) => {
                        c.write(Cell::Capture(of, *index), v);
                        Some(Sets::EMPTY)
                    }
                    _ => Some(Sets::EMPTY),
                })
            }
            Inst::BoxGet { dst, boxed } if is_ref(dst) => {
                self.each(at(boxed), vars, &[], |c, o, _| match o {
                    Origin::Box(b) => Some(c.read(Cell::Boxed(b), f)),
                    _ => Some(Sets::EMPTY),
                })
            }
            Inst::BoxSet { boxed, value } if is_ref(value) => {
                let v = at(value);
                self.each(at(boxed), vars, &[*value], |c, o, _| match o {
                    Origin::Box(b) => {
                        c.write(Cell::Boxed(b), v);
                        Some(Sets::EMPTY)
                    }
                    _ => Some(Sets::EMPTY),
                })
            }
            Inst::GlobalGet { global, dst } if is_ref(dst) => self.read(Cell::Global(*global), f),
            Inst::GlobalSet { global, src } if is_ref(src) => {
                self.write(Cell::Global(*global), at(src));
                Sets::EMPTY
            }
            Inst::Call { func, args, .. } => self.call(f, func.0, vars, args, None),
            Inst::CallClosure { args, .. } => {
                self.each(at(&args[0]), vars, args, |c, o, this| match o {
                    Origin::Func(of) => Some(c.call(f, of, vars, args, Some(this))),
                    _ => Some(Sets::EMPTY),
                })
            }
            Inst::CallVirtual { slot, args, .. } => {
                self.each(at(&args[0]), vars, args, |c, o, this| {
                    let Origin::Class(k) = o else {
                        return Some(Sets::EMPTY);
                    };
                    Some(match prog.classes[k as usize].vtable.get(*slot as usize) {
                        Some(m) => c.call(f, m.0, vars, args, Some(this)),
                        None => Sets::EMPTY,
                    })
                })
            }
            Inst::CallIface {
                iface,
                method,
                args,
                ..
            } => {
                let meta = &prog.ifaces[*iface as usize];
                let name = meta.methods.get(*method as usize);
                if let Some(ret) = name.and_then(|m| m.ret.as_ref()) {
                    if self.by_name(at(&args[0]), *iface) {
                        self.run_cast(ret);
                    }
                }
                let name = name.map_or("", |m| m.name.as_str());
                let sets = name.is_setter();
                if let Some(property) = name.setter_of() {
                    if meta.open && self.sets.unknown(at(&args[0])) {
                        self.write_named(property);
                    }
                }
                self.each(at(&args[0]), vars, args, |c, o, this| {
                    let Origin::Class(k) = o else { return None };
                    // (By its name.)
                    let Some(&t) = c.itables.get(&(k, *iface)) else {
                        if sets {
                            c.rewrite(this);
                        }
                        let name = name.getter_of()?;
                        let Some(k) = c.lacking(o, name) else {
                            let m = meta.methods.get(*method as usize)?;
                            let to = (m.ret.as_ref()?, m.classes.as_deref());
                            return c.named(f, vars, args[0], (o, this), name, to);
                        };
                        let name = c.name(name);
                        return Some(c.read(Cell::Absent(k, name), f));
                    };
                    let m = *prog.itables[t].methods.get(*method as usize)?;
                    Some(c.call(f, m.0, vars, args, Some(this)))
                })
            }
            Inst::FieldGet {
                dst,
                object,
                offset,
                class,
                ..
            } if is_ref(dst) => {
                let mut all = Sets::EMPTY;
                let mut unknown = false;
                for &o in self.sets.get(at(object)).iter() {
                    let s = match o {
                        // (One of the lost objects.)
                        Origin::Any(_) if std::mem::replace(&mut unknown, true) => continue,
                        Origin::Any(_) if *class == NO_CLASS => self.sets.one(o),
                        Origin::Any(_) => self.read_lost(*class, *offset, f),
                        Origin::Class(k) if self.same_field(*class, k, *offset) => {
                            self.read(Cell::Field(k, *offset), f)
                        }
                        _ => continue,
                    };
                    all = self.join(all, s);
                }
                all
            }
            Inst::FieldSet {
                object,
                offset,
                value,
                class,
                ..
            } if is_ref(value) => {
                let v = self.held(at(value), self.field_cast(*class, *offset));
                if self.sets.unknown(at(object)) {
                    self.stray((*class, *offset), v, func.name.ends_with(".constructor"));
                }
                self.each(at(object), vars, &[*value], |c, o, _| match o {
                    Origin::Class(k) if c.same_field(*class, k, *offset) => {
                        c.write(Cell::Field(k, *offset), v);
                        Some(Sets::EMPTY)
                    }
                    _ => Some(Sets::EMPTY),
                })
            }
            Inst::IfaceGet {
                object,
                iface,
                member,
                dst,
                ..
            } => {
                let get = is_ref(dst);
                if self.by_name(at(object), *iface) {
                    if let Some(m) = prog.ifaces[*iface as usize].fields.get(*member as usize) {
                        self.run_cast(&m.cast);
                    }
                }
                self.each(at(object), vars, &[], |c, o, this| {
                    let cell = match c.member(o, *iface, *member) {
                        Some((k, off, _)) if off != ABSENT_FIELD => Cell::Field(k, off),
                        // (By its name.)
                        _ => {
                            let meta = &prog.ifaces[*iface as usize];
                            let m = meta.fields.get(*member as usize)?;
                            let Some(k) = c.lacking(o, &m.name) else {
                                let to = (&m.cast, m.classes.as_deref());
                                return c.named(f, vars, *object, (o, this), &m.name, to);
                            };
                            Cell::Absent(k, c.name(&m.name))
                        }
                    };
                    Some(if get { c.read(cell, f) } else { Sets::EMPTY })
                })
            }
            Inst::IfaceSet {
                object,
                iface,
                member,
                value,
                ..
            } => {
                let v = if is_ref(value) {
                    at(value)
                } else {
                    Sets::EMPTY
                };
                if self.sets.unknown(at(object)) {
                    self.iface_stray(*iface, *member, v);
                }
                self.each(at(object), vars, &[*value], |c, o, this| {
                    match c.member(o, *iface, *member) {
                        Some((k, off, _)) if off != ABSENT_FIELD => {
                            c.write(Cell::Field(k, off), v);
                            Some(Sets::EMPTY)
                        }
                        // (By its name.)
                        _ => {
                            c.rewrite(this);
                            None
                        }
                    }
                })
            }
            Inst::DynGet { object, name, .. } => {
                let name = prog.strings[name.0 as usize].as_str();
                self.each(at(object), vars, &[], |c, o, this| {
                    let Origin::Class(k) = o else { return None };
                    if let Some(k) = c.lacking(o, name) {
                        let name = c.name(name);
                        return Some(c.read(Cell::Absent(k, name), f));
                    }
                    if let Some(get) = named_getter(prog, k, name) {
                        return Some(c.got(f, get, vars, *object, this));
                    }
                    let (off, elem) = named_field(prog, k, name)?;
                    Some(match elem {
                        _ if elem.is_ref() => c.read(Cell::Field(k, off), f),
                        _ => c.sets.one(boxed(elem.prim().expect("a primitive"))),
                    })
                })
            }
            Inst::ArrayNew { items, ty, .. } => {
                for v in items {
                    if is_ref(v) {
                        self.write(Cell::Elem(*ty), at(v));
                    }
                }
                self.sets.one(Origin::Array(*ty))
            }
            Inst::ArrayGet { dst, array, .. } | Inst::ArrayPop { dst, array, .. }
                if is_ref(dst) =>
            {
                self.each(at(array), vars, &[], |c, o, _| match o {
                    Origin::Array(t) => Some(c.read(Cell::Elem(t), f)),
                    _ => Some(Sets::EMPTY),
                })
            }
            Inst::ArraySet {
                array, value, ty, ..
            }
            | Inst::ArrayPush {
                array, value, ty, ..
            } if is_ref(value) => {
                let v = self.held(at(value), prog.array_types[*ty as usize].check);
                if self.sets.unknown(at(array)) {
                    self.stray_elem(*ty, v);
                }
                self.each(at(array), vars, &[*value], |c, o, _| match o {
                    Origin::Array(t) => {
                        let v = c.stored(v, t);
                        c.write(Cell::Elem(t), v);
                        Some(Sets::EMPTY)
                    }
                    _ => Some(Sets::EMPTY),
                })
            }
            // (An adapter for it is seen where it is written.)
            Inst::ArrayStoreCheck { value, .. } if is_ref(value) => at(value),
            // (The value itself, or a new one made of what is in it.)
            Inst::CheckedCast { src, dst, target } if is_ref(dst) => {
                let to = prog.casts.get(*target as usize);
                if self.sets.unknown(at(src)) {
                    self.run_cast(&DynParam::Cast(*target));
                }
                self.each(at(src), vars, &[], |c, o, this| Some(c.cast(o, this, to)))
            }
            Inst::Concat { .. }
            | Inst::StrIndex { .. }
            | Inst::StrCodePointStr { .. }
            | Inst::TypeOf { .. } => self.sets.one(Origin::Str),
            Inst::BoxPrim { kind, .. } => self.sets.one(boxed(*kind)),
            Inst::Convert { src, dst, .. } => {
                // (Text of an object: its `toString`.)
                if is_ref(src) && is_ref(dst) {
                    self.lose(at(src));
                }
                self.sets.one(Origin::Str)
            }
            Inst::Intrinsic {
                op:
                    op @ (Intrinsic::AnyDefine
                    | Intrinsic::AnyDelete
                    | Intrinsic::AnyArrange
                    | Intrinsic::AnyArrangeAs),
                args,
                ..
            } => {
                // (A declared property deleted is `undefined`.)
                if *op == Intrinsic::AnyDefine {
                    self.extend(at(&args[0]));
                } else {
                    self.rewrite(at(&args[0]));
                }
                self.lose_all(vars, &args[1..]);
                Sets::EMPTY
            }
            // (An object of a class no code may make otherwise, whose
            // properties are written by name.)
            Inst::Intrinsic {
                op: Intrinsic::AnyBlank,
                ..
            } => {
                let mut made = self.sets.any(Source::Runtime);
                for (c, class) in self.prog.classes.iter().enumerate() {
                    if class.kind == ClassKind::Plain {
                        let one = self.sets.one(Origin::Class(c as u32));
                        self.rewrite(one);
                        self.lose(one);
                        made = self.join(made, one);
                    }
                }
                made
            }
            Inst::Intrinsic { op, args, .. } => match intrinsic(*op) {
                Keeps::Nothing if op.returns_ref() => self.sets.one(Origin::Str),
                Keeps::Nothing => Sets::EMPTY,
                Keeps::Names => self.sets.any(Source::Runtime),
                Keeps::All => {
                    self.lose_all(vars, args);
                    self.sets.any(Source::Runtime)
                }
            },
            Inst::DictNew { values, .. } => {
                self.lose_all(vars, values);
                self.sets.any(Source::Dict)
            }
            Inst::DictSet { dict, value, .. } => {
                self.lose_all(vars, &[*dict, *value]);
                Sets::EMPTY
            }
            Inst::DictGet { dict, .. } | Inst::DictKeys { dict, .. } => {
                self.lose(at(dict));
                self.sets.any(Source::Dict)
            }
            Inst::CallHost { args, .. } => {
                for a in args {
                    self.hand(at(a));
                }
                self.sets.any(Source::Host)
            }
            Inst::DynCall {
                callee, args, name, ..
            } => {
                if name.is_some_and(|n| prog.strings[n.0 as usize] == crate::mir::DYN_SET_NAME) {
                    self.rewrite(at(callee));
                    self.rewrite_elems(at(callee), at(args.last().expect("the value")));
                }
                self.lose(at(callee));
                self.lose_all(vars, args);
                self.sets.any(Source::Dynamic)
            }
            Inst::DynIndex { object, .. } => {
                self.lose(at(object));
                self.sets.any(Source::Dynamic)
            }
            // (Primitives, and what neither stores nor makes references.)
            Inst::CaptureGet { .. }
            | Inst::CaptureSet { .. }
            | Inst::BoxNew { .. }
            | Inst::BoxGet { .. }
            | Inst::BoxSet { .. }
            | Inst::GlobalGet { .. }
            | Inst::GlobalSet { .. }
            | Inst::FieldGet { .. }
            | Inst::FieldSet { .. }
            | Inst::FieldsInit { .. }
            | Inst::FieldsCopy { .. }
            | Inst::ArrayGet { .. }
            | Inst::ArrayPop { .. }
            | Inst::ArraySet { .. }
            | Inst::ArrayPush { .. }
            | Inst::CheckedCast { .. }
            | Inst::Unary { .. }
            | Inst::Math { .. }
            | Inst::Binary { .. }
            | Inst::Compare { .. }
            | Inst::StrLen { .. }
            | Inst::StrCodeUnit { .. }
            | Inst::StrCharLen { .. }
            | Inst::ToIndex { .. }
            | Inst::ArrayTag { .. }
            | Inst::ArrayStoreCheck { .. }
            | Inst::ArrayLen { .. }
            | Inst::InstanceOf { .. }
            | Inst::UnboxPrim { .. }
            | Inst::TypeTest { .. }
            | Inst::ValueEq { .. }
            | Inst::CheckNonNull { .. }
            | Inst::DictDelete { .. }
            | Inst::DictHas { .. } => Sets::EMPTY,
        }
    }
}

/// The code of a function without a branch.
pub(super) fn straight(f: &Function) -> Option<&crate::mir::Block> {
    let (first, rest) = f.blocks.split_first()?;
    // (What follows a `return`.)
    let dead = |b: &crate::mir::Block| b.insts.is_empty() && b.term == Terminator::Unreachable;
    (matches!(first.term, Terminator::Return(_))
        && first.handler.is_none()
        && rest.iter().all(dead))
    .then_some(first)
}

/// By function, the field of its first argument it gives, when that is all
/// it does.
pub(super) fn gets(prog: &Program) -> Vec<Option<(u32, ElemKind)>> {
    (prog.funcs.iter())
        .map(|f| match (&straight(f)?.insts[..], &straight(f)?.term) {
            (
                [Inst::FieldGet {
                    dst,
                    object,
                    offset,
                    elem,
                    ..
                }],
                Terminator::Return(Some(v)),
            ) if v == dst && f.params.first() == Some(object) => Some((*offset, *elem)),
            _ => None,
        })
        .collect()
}

/// How many boxes `insts` make.
pub(super) fn boxes(insts: &[Inst]) -> u32 {
    (insts.iter())
        .filter(|i| matches!(i, Inst::BoxNew { .. }))
        .count() as u32
}

/// Whether a variable of `f` is read before a definition of it, in the order
/// of the code.
pub(super) fn reads_ahead(f: &Function) -> bool {
    let mut read = vec![false; f.vars.len()];
    f.blocks.iter().any(|b| {
        b.insts.iter().any(|inst| {
            inst.uses(|v| read[v.0 as usize] = true);
            (inst.def()).is_some_and(|d| f.vars[d.0 as usize].is_ref() && read[d.0 as usize])
        }) || {
            b.term.uses(|v| read[v.0 as usize] = true);
            false
        }
    })
}

/// What a function of the runtime library does with the references it
/// gets.
enum Keeps {
    /// Reads them only; the result, if a reference, is a string.
    Nothing,
    /// The same, with an array of strings as the result.
    Names,
    /// Anything.
    All,
}

fn intrinsic(op: Intrinsic) -> Keeps {
    use Intrinsic as I;
    match op {
        I::StrCharAt
        | I::StrCodePointAt
        | I::StrAt
        | I::StrIndexOf
        | I::StrLastIndexOf
        | I::StrIncludes
        | I::StrStartsWith
        | I::StrEndsWith
        | I::StrSlice
        | I::StrSubstring
        | I::StrUpper
        | I::StrLower
        | I::StrTrim
        | I::StrTrimStart
        | I::StrTrimEnd
        | I::StrPadStart
        | I::StrPadEnd
        | I::StrRepeat
        | I::StrNormalize
        | I::StrReplace
        | I::StrReplaceAll
        | I::StrCompare
        | I::StrFromCharCode
        | I::StrFromCodePoint
        | I::NumToString
        | I::NumToFixed
        | I::NumToExponential
        | I::ParseInt
        | I::ParseFloat
        | I::ConsoleLog
        | I::ConsoleError
        | I::HashNum
        | I::HashStr
        | I::HashRef
        | I::HashValue
        | I::HashFind
        | I::HashFindNum
        | I::HashFindWeak
        | I::HashFill
        | I::FnName
        | I::FnLength
        | I::DateNow
        | I::PerfNow
        | I::DateLocalOffset
        | I::Intl
        | I::ArrayReserve
        | I::ArrayVacate
        // (The library's functions also have the loop that does the same.)
        | I::ArrayMove
        | I::ArrayAppend
        | I::ArrayAppendAny
        | I::ArrayLenAny
        | I::ArraySortText
        | I::ArrayFind
        | I::ArrayFindNumber
        | I::ArrayFindBoolean
        | I::Interpreted
        | I::DateIso
        | I::DatePart
        | I::DateIsoText
        | I::BigBinary
        | I::BigCompare
        | I::BigText
        | I::BigNumber
        | I::BigFrom
        | I::BigParse
        | I::UriEncode
        | I::UriDecode
        | I::BytesCopy
        | I::BytesRepeat
        | I::BytesGrow
        | I::ArrayJoined
        | I::SetLength
        | I::RegexCompile
        | I::RegexReplace => Keeps::Nothing,
        I::BytesGetI8
        | I::BytesGetU8
        | I::BytesGetI16
        | I::BytesGetU16
        | I::BytesGetI32
        | I::BytesGetU32
        | I::BytesGetF32
        | I::BytesGetF64
        | I::BytesGetI64
        | I::BytesSet8
        | I::BytesSet16
        | I::BytesSet32
        | I::BytesSetF32
        | I::BytesSetF64
        | I::BytesSetI64
        | I::BytesElemIndex
        | I::BytesElemSlot
        | I::AnyOwnAre
        | I::OwnWritten => Keeps::Nothing,
        I::AnyKeys
        | I::AnySymbols
        | I::AnyNames
        | I::ClassNames
        | I::ClassMethods
        | I::StrSplit
        | I::RegexExec
        | I::RegexExecParts
        | I::RegexNames => Keeps::Names,
        _ => Keeps::All,
    }
}
