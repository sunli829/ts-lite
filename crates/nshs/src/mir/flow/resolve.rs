//! What the analysis settles: the instructions that become others, and
//! where code ends as what follows cannot run.

use super::{
    members::{named_field, named_getter, FUNCTION_MEMBERS, OBJECT_MEMBERS},
    narrow::Narrowed,
    solve::straight,
    types::{boxed, fits, inner_cast},
    Cell, Flow, Origin, Set,
};
use crate::{
    diagnostics::{
        map::HashMap,
        names::{MemberName, CALL_MEMBER},
    },
    mir::{
        devirt::elem_matches_mty, CastTarget, Const, ConvOp, DynParam, DynRet, ElemKind, FuncId,
        Function, Inst, MTy, NullKey, NullOp, PrimKind, Program, Terminator, TypeOfTag, TypeTest,
        Var, ABSENT_FIELD, BUILTIN_ROWS, NO_CLASS, STR_ROW,
    },
};

/// What becomes of the code of a function.
#[derive(Default)]
pub(super) struct Resolved {
    /// The instructions that become others: their blocks, their positions
    /// there, and the others.
    pub(super) changes: Vec<(u32, u32, New)>,
    /// The blocks that end early, and where.
    pub(super) cuts: Vec<(u32, u32)>,
}

/// What reading or calling a member of an object does.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum How {
    /// Reads the field at an offset.
    Field(u32, ElemKind),
    Call(u32),
    /// Calls the function the field at an offset holds, which is this one.
    Held(u32, ElemKind, u32),
    /// Calls this function with what the field at an offset holds.
    Adapted(u32, ElemKind, u32),
}

/// What the result of a member is taken as, from the least to do to the
/// most.
#[derive(Clone, Copy, PartialEq)]
enum Gives {
    /// The type it has.
    Typed,
    /// `any`.
    Any,
    /// `any`, then cast ([`Program::casts`]).
    Cast(u32),
}

/// The way to a member that objects have.
#[derive(Clone, Copy)]
struct Access {
    how: How,
    gives: Gives,
    /// The arguments are converted as a call through `any` does.
    converts: bool,
}

impl Access {
    fn typed(how: How) -> Self {
        Self {
            how,
            gives: Gives::Typed,
            converts: false,
        }
    }
}

/// The instructions one becomes. They may use new variables, numbered down
/// from [`u32::MAX`], of the types `vars`.
#[derive(Default)]
pub(super) struct New {
    pub(super) insts: Vec<Inst>,
    pub(super) vars: Vec<MTy>,
}

impl From<Inst> for New {
    fn from(inst: Inst) -> Self {
        Self {
            insts: vec![inst],
            vars: Vec::new(),
        }
    }
}

impl New {
    pub(super) fn var(&mut self, ty: MTy) -> Var {
        self.vars.push(ty);
        Var(u32::MAX - (self.vars.len() as u32 - 1))
    }

    /// The type of `v`, a new variable or one of `f`.
    pub(super) fn type_of(&self, f: &Function, v: Var) -> MTy {
        match f.vars.get(v.0 as usize) {
            Some(&t) => t,
            None => self.vars[(u32::MAX - v.0) as usize],
        }
    }

    /// `v` as `any`: boxed, when it is a primitive.
    fn boxed(&mut self, v: Var, prim: Option<PrimKind>) -> Var {
        let Some(kind) = prim else { return v };
        let dst = self.var(MTy::Ref);
        self.insts.push(Inst::BoxPrim { dst, kind, src: v });
        dst
    }

    /// `v` cast to `target`, whose values are of type `ty`.
    pub(super) fn cast(&mut self, v: Var, target: u32, ty: MTy) -> Var {
        let dst = self.var(ty);
        self.insts.push(Inst::CheckedCast {
            dst,
            src: v,
            target,
        });
        dst
    }

    /// The instructions, the new variables among those of `f`.
    pub(super) fn put(self, f: &mut Function) -> Vec<Inst> {
        let first = f.vars.len() as u32;
        if !f.non_null.is_empty() {
            f.non_null.resize(f.vars.len() + self.vars.len(), false);
        }
        f.vars.extend(self.vars);
        let name = |v: Var| match u32::MAX - v.0 {
            n if v.0 >= first => Var(first + n),
            _ => v,
        };
        (self.insts.iter())
            .map(|i| crate::mir::inline::rename(i, name))
            .collect()
    }
}

/// `dst = undefined`.
pub(super) fn undefined(dst: Var) -> Inst {
    let value = Const::Undefined;
    Inst::Const { dst, value }
}

/// The check that throws as operation `inst` on an `any` value does when it
/// is `null` or `undefined`.
fn null_check(inst: &Inst) -> Option<Inst> {
    let (src, op, key) = match *inst {
        Inst::DynGet { object, name, .. } => (object, NullOp::Read, NullKey::Name(name)),
        Inst::DynCall {
            callee,
            name: Some(name),
            ..
        } => (callee, NullOp::Read, NullKey::Name(name)),
        Inst::DynCall { callee, .. } => (callee, NullOp::Call, NullKey::None),
        _ => return None,
    };
    Some(Inst::CheckNonNull { src, op, key })
}

impl Flow<'_> {
    /// What becomes of the code of function `i`.
    pub(super) fn resolve(&mut self, i: u32) -> Resolved {
        let f = &self.prog.funcs[i as usize];
        let mut changes = Vec::new();
        let mut cuts = Vec::new();
        let Some(live) = self.live[i as usize].clone() else {
            let cuts = (0..f.blocks.len() as u32).map(|b| (b, 0)).collect();
            return Resolved { changes, cuts };
        };
        let mut vars = self.vars[i as usize].clone();
        let known = self.known.get(&i).cloned().unwrap_or_default();
        let mut narrowed = Narrowed::default();
        let once = |v: Var| {
            let defs = f.blocks.iter().flat_map(|b| &b.insts);
            defs.filter(|i| i.def() == Some(v)).count() == 1
        };
        // The variables `undefined` was assigned to.
        let mut undefined: Vec<Var> = Vec::new();
        for (b, block) in f.blocks.iter().enumerate() {
            if !live[b] {
                cuts.push((b as u32, 0));
                continue;
            }
            let Some(whole) = self.enter_block(&mut vars, &known, b, &mut narrowed) else {
                cuts.push((b as u32, 0));
                continue;
            };
            for (k, inst) in block.insts.iter().enumerate() {
                if let Some(before) = self.ends(f, &vars, inst) {
                    cuts.push((b as u32, k as u32 + u32::from(!before)));
                    if let Some(check) = null_check(inst) {
                        changes.push((b as u32, k as u32, check.into()));
                    }
                    break;
                }
                let new = match *inst {
                    Inst::CheckedCast { dst, src, target }
                        if undefined.contains(&src) && once(src) =>
                    {
                        self.cast_undefined(f, dst, src, target)
                    }
                    Inst::Call {
                        dst,
                        func,
                        ref args,
                    } if !args.is_empty() => {
                        let case = self.case(func, vars[args[0].0 as usize]);
                        case.map(|func| {
                            let args = args.clone();
                            Inst::Call { dst, func, args }.into()
                        })
                    }
                    _ => Site {
                        flow: self,
                        f,
                        vars: &vars,
                    }
                    .resolved(inst),
                };
                let last = new.as_ref().map_or(Some(inst), |new| new.insts.last());
                if let Some(&Inst::Const {
                    dst,
                    value: Const::Undefined,
                }) = last
                {
                    undefined.push(dst);
                }
                if let Some(new) = new {
                    changes.push((b as u32, k as u32, new));
                } else if self.throws(i, block, k) {
                    cuts.push((b as u32, k as u32 + 1));
                    break;
                }
            }
            self.leave_block(&mut vars, whole);
        }
        Resolved { changes, cuts }
    }

    /// The cast of `src`, which is `undefined`, to `target`, if it takes it.
    fn cast_undefined(&self, f: &Function, dst: Var, src: Var, target: u32) -> Option<New> {
        let mut to = self.prog.casts.get(target as usize)?;
        while let CastTarget::Rec(i) = to {
            to = &self.prog.casts[*i as usize];
        }
        let takes = match to {
            CastTarget::Undefined
            | CastTarget::OrNullish {
                undefined: true, ..
            } => true,
            CastTarget::Prim(PrimKind::F64 | PrimKind::Bool) => {
                return Some(Inst::UnboxPrim { dst, src }.into());
            }
            to => inner_cast(to).1,
        };
        (takes && f.vars[dst.0 as usize].is_ref()).then(|| Inst::Copy { dst, src }.into())
    }

    /// The class of an object of origin `o` when it has no member `name`:
    /// neither a field nor an accessor or a method. (Such a property is
    /// `undefined`, unless reflection adds it, to an object it gets.)
    pub(super) fn lacking(&self, o: Origin, name: &str) -> Option<u32> {
        let Origin::Class(k) = o else { return None };
        let plain = self.prog.classes[k as usize].kind.is_plain();
        // (`toString` and the others every object has.)
        let of_all = OBJECT_MEMBERS.contains(&name)
            || FUNCTION_MEMBERS.contains(&name) && named_field(self.prog, k, CALL_MEMBER).is_some();
        (plain && !self.members[k as usize].contains(name) && !of_all).then_some(k)
    }

    /// What `each` gives for every origin of `s`, when it is the same.
    pub(super) fn same<T: PartialEq>(
        &self,
        s: Set,
        each: impl Fn(Origin) -> Option<T>,
    ) -> Option<T> {
        let set = self.sets.get(s);
        let (first, rest) = set.split_first()?;
        let first = each(*first)?;
        rest.iter()
            .all(|&o| each(o).as_ref() == Some(&first))
            .then_some(first)
    }

    /// Whether no closure of `func` can have property `name`.
    fn func_lacks(&self, func: u32, name: &str) -> bool {
        let named = || (self.names.get(name)).is_some_and(|n| self.named.contains(n));
        !FUNCTION_MEMBERS.contains(&name)
            && !OBJECT_MEMBERS.contains(&name)
            && !self.extended_funcs.contains(&func)
            && !((self.extends_lost || named()) && self.lost.contains(&Origin::Func(func)))
    }

    /// Whether `v` holds a value (not `null` nor `undefined`) after the
    /// first `end` instructions of a block: a new one, or what functions
    /// that only return such ones give.
    fn holds(&self, f: u32, block: &crate::mir::Block, end: usize, v: Var, deep: bool) -> bool {
        let func = &self.prog.funcs[f as usize];
        if func.is_non_null(v) {
            return true;
        }
        let Some(k) = block.insts[..end].iter().rposition(|i| i.def() == Some(v)) else {
            return false;
        };
        let returns = |g: u32| {
            let blocks = &self.prog.funcs[g as usize].blocks;
            !deep
                && blocks.iter().all(|b| match b.term {
                    Terminator::Return(Some(v)) => self.holds(g, b, b.insts.len(), v, true),
                    Terminator::Return(None) => false,
                    _ => true,
                })
        };
        match &block.insts[k] {
            Inst::Copy { src, .. } => self.holds(f, block, k, *src, deep),
            Inst::Call { func, .. } => returns(func.0),
            Inst::CallClosure { args, .. } => {
                let of = self.sets.get(self.vars[f as usize][args[0].0 as usize]);
                !of.is_empty() && (of.iter()).all(|o| matches!(*o, Origin::Func(g) if returns(g)))
            }
            inst => crate::mir::nullcheck::makes_non_null(inst, &|_| false),
        }
    }

    /// Whether `inst` always throws: a cast of values none of which it takes.
    pub(super) fn throws(&self, f: u32, block: &crate::mir::Block, k: usize) -> bool {
        let Inst::CheckedCast { src, target, .. } = block.insts[k] else {
            return false;
        };
        let of = self.sets.get(self.vars[f as usize][src.0 as usize]);
        let Some(to) = self.prog.casts.get(target as usize) else {
            return false;
        };
        !of.is_empty()
            && of.iter().all(|&o| self.types.cast(o, to) == (false, false))
            && self.holds(f, block, k, src, false)
    }

    /// The array type of the elements a rest parameter cast to `to` holds,
    /// and the cast of each.
    fn rest_type(&self, to: Option<&CastTarget>) -> Option<(u32, Option<u32>)> {
        let prog = self.prog;
        let mut fits = (prog.array_types.iter().enumerate()).filter_map(|(i, t)| {
            let cast = match to {
                None | Some(CastTarget::Array { elem: None, .. }) => {
                    (t.name == "any[]").then_some(None)?
                }
                Some(CastTarget::Array { elem: Some(of), .. }) => match (t.check, t.elem.prim()) {
                    (Some(check), _) if t.index_checks.is_empty() => {
                        (prog.casts[check as usize] == **of).then_some(Some(check))?
                    }
                    (None, Some(p)) if **of == CastTarget::Prim(p) => {
                        Some(prog.casts.iter().position(|c| c == &**of)? as u32)
                    }
                    _ => return None,
                },
                _ => return None,
            };
            Some((i as u32, cast))
        });
        let found = fits.next()?;
        fits.next().is_none().then_some(found)
    }

    /// What calling `func` does.
    fn how(&self, func: u32) -> How {
        match self.gets[func as usize] {
            Some((off, elem)) => How::Field(off, elem),
            None => How::Call(self.same_code[func as usize]),
        }
    }

    /// As [`Flow::how`], for a call that converts the arguments as one
    /// through `any` does.
    fn how_called(&self, func: u32) -> How {
        match self.how(func) {
            How::Call(_) => How::Call(self.same_called[func as usize]),
            how => how,
        }
    }

    /// What `c` holds, if anything reads or writes it.
    fn content(&self, c: Cell) -> Option<Set> {
        self.cells.get(&c).map(|&i| self.places[i as usize].set)
    }

    /// Whether a cast to `to` gives every value of `s` as it is.
    pub(super) fn keeps(&self, s: Set, to: &CastTarget) -> bool {
        // (Unboxed.)
        if matches!(to, CastTarget::Prim(_)) {
            return false;
        }
        let (inner, nullish) = inner_cast(to);
        nullish && (self.sets.get(s).iter()).all(|&o| self.types.keeps(o, inner))
    }
}

/// A place in a function, with what its variables hold there.
struct Site<'a, 'p> {
    flow: &'a Flow<'p>,
    f: &'a Function,
    vars: &'a [Set],
}

impl<'a, 'p> Site<'a, 'p> {
    pub(super) fn at(&self, v: Var) -> Set {
        self.vars[v.0 as usize]
    }

    fn ty(&self, v: Var) -> MTy {
        self.f.vars[v.0 as usize]
    }

    /// What `inst` is, with what is known of its operands.
    fn resolved(&self, inst: &Inst) -> Option<New> {
        let prog = self.flow.prog;
        match *inst {
            Inst::IfaceGet {
                dst,
                object,
                iface,
                member,
                ..
            } => self.iface_get(dst, object, iface, member),
            Inst::IfaceSet {
                object,
                iface,
                member,
                value,
                ..
            } => self.iface_set(object, iface, member, value),
            Inst::CallIface {
                dst,
                iface,
                method,
                ref args,
            } => self.call_iface(dst, iface, method, args),
            Inst::DynGet {
                dst, object, name, ..
            } => {
                let new = self.dyn_get(dst, object, &prog.strings[name.0 as usize])?;
                Some(self.checked(inst, new))
            }
            Inst::DynCall {
                dst,
                callee,
                name,
                ref args,
            } => {
                let name = name.map(|n| prog.strings[n.0 as usize].as_str());
                let new = self.dyn_call(dst, callee, name, args)?;
                Some(self.checked(inst, new))
            }
            Inst::CallVirtual {
                dst,
                slot,
                ref args,
            } => {
                let how = self.flow.same(self.at(args[0]), |o| {
                    let Origin::Class(k) = o else { return None };
                    let m = prog.classes[k as usize].vtable.get(slot as usize)?;
                    Some(self.flow.how(m.0))
                })?;
                self.perform(Access::typed(how), dst, args, &[])
            }
            Inst::CallClosure { dst, ref args } => {
                let func = self.flow.same(self.at(args[0]), |o| match o {
                    Origin::Func(func) => self.flow.same_code.get(func as usize).copied(),
                    _ => None,
                })?;
                let mut new = New::default();
                self.call(&mut new, dst.map(|d| (d, self.ty(d))), func, args.clone())?;
                Some(new)
            }
            Inst::TypeTest { dst, src, test } if self.ty(src).is_ref() => {
                self.type_test(dst, src, test)
            }
            Inst::InstanceOf { dst, object, class } => {
                self.type_test(dst, object, TypeTest::Class(class))
            }
            Inst::CheckedCast { dst, src, target } => self.checked_cast(dst, src, target),
            _ => None,
        }
    }

    /// `new` in place of `inst`, after the check that its operand is not
    /// null, if it may be.
    fn checked(&self, inst: &Inst, mut new: New) -> New {
        let check = null_check(inst).filter(|c| match c {
            Inst::CheckNonNull { src, .. } => !self.f.is_non_null(*src),
            _ => true,
        });
        new.insts.splice(0..0, check);
        new
    }

    fn iface_get(&self, dst: Var, object: Var, iface: u32, member: u32) -> Option<New> {
        let flow = self.flow;
        let m = (flow.prog.ifaces[iface as usize].fields).get(member as usize)?;
        if self.ty(dst).is_ref() && self.missing(object, &m.name, &m.cast) {
            return Some(undefined(dst).into());
        }
        let access = self.agreed(self.at(object), |o| {
            match (o, flow.member(o, iface, member)) {
                (_, Some((_, off, elem))) if off != ABSENT_FIELD => {
                    Some(Access::typed(How::Field(off, elem)))
                }
                (Origin::Class(k), _) => {
                    self.named(k, &m.name, &m.cast, m.classes.as_deref(), m.adapter)
                }
                _ => None,
            }
        })?;
        self.perform(access, Some(dst), &[object], &[])
    }

    fn iface_set(&self, object: Var, iface: u32, member: u32, value: Var) -> Option<New> {
        let (offset, elem) = self.flow.same(self.at(object), |o| {
            let (_, off, elem) = self.flow.member(o, iface, member)?;
            Some((off, elem))
        })?;
        (offset != ABSENT_FIELD && elem_matches_mty(elem, self.ty(value))).then(|| {
            Inst::FieldSet {
                object,
                offset,
                value,
                elem,
                class: NO_CLASS,
            }
            .into()
        })
    }

    fn call_iface(&self, dst: Option<Var>, iface: u32, method: u32, args: &[Var]) -> Option<New> {
        let flow = self.flow;
        let prog = flow.prog;
        let m = (prog.ifaces[iface as usize].methods).get(method as usize)?;
        let property = m.name.getter_of();
        if let (Some(dst), Some(name), Some(to)) = (dst, property, &m.ret) {
            if self.ty(dst).is_ref() && self.missing(args[0], name, to) {
                return Some(undefined(dst).into());
            }
        }
        if property == Some("length") && self.is_array(args[0]) {
            return self.array_length(dst?, args[0]);
        }
        let access = self.agreed(self.at(args[0]), |o| {
            let builtin = prog.classes.len() as u32;
            let row = match o {
                Origin::Class(k) => k,
                Origin::Str => builtin + STR_ROW,
                Origin::Array(t) => builtin + BUILTIN_ROWS + t,
                _ => return None,
            };
            if let Some(&t) = flow.itables.get(&(row, iface)) {
                let func = prog.itables[t].methods.get(method as usize)?;
                return Some(Access::typed(flow.how(func.0)));
            }
            let Origin::Class(k) = o else { return None };
            if let Some(name) = property {
                return self.named(k, name, m.ret.as_ref()?, m.classes.as_deref(), m.adapter);
            }
            if m.rest || m.name.is_setter() {
                return None;
            }
            let (how, func) = self.method(k, &m.name)?;
            let gives = match &m.ret {
                Some(to) => self.taken_as(Cell::Ret(func), to)?,
                None => Gives::Typed,
            };
            Some(Access {
                how,
                // (Of the classes whose method has the type already.)
                gives: match m.classes {
                    Some(_) => Gives::Typed,
                    None => gives,
                },
                converts: true,
            })
        })?;
        self.perform(access, dst, args, &m.params)
    }

    fn is_array(&self, v: Var) -> bool {
        let of = self.flow.sets.get(self.at(v));
        !of.is_empty() && of.iter().all(|o| matches!(o, Origin::Array(_)))
    }

    fn array_length(&self, dst: Var, array: Var) -> Option<New> {
        if self.ty(dst) != MTy::F64 {
            return None;
        }
        let mut new = New::default();
        let len = new.var(MTy::I32);
        new.insts.push(Inst::ArrayLen { dst: len, array });
        new.insts.push(Inst::Convert {
            dst,
            op: ConvOp::I32ToF64,
            src: len,
        });
        Some(new)
    }

    fn dyn_get(&self, dst: Var, object: Var, name: &str) -> Option<New> {
        if self.missing(object, name, &DynParam::Any) {
            return Some(undefined(dst).into());
        }
        let access = self.agreed(self.at(object), |o| match o {
            Origin::Class(k) => self.named(k, name, &DynParam::Any, None, None),
            _ => None,
        })?;
        self.perform(access, Some(dst), &[object], &[])
    }

    fn dyn_call(&self, dst: Var, callee: Var, name: Option<&str>, args: &[Var]) -> Option<New> {
        let flow = self.flow;
        let how = flow.same(self.at(callee), |o| match (o, name) {
            (Origin::Class(k), Some(name)) => self.method(k, name).map(|m| m.0),
            (Origin::Class(k), None) => {
                let (off, elem) =
                    named_field(flow.prog, k, CALL_MEMBER).filter(|_| flow.types.plain(k))?;
                let func = self.function_in(k, off)?;
                Some(How::Held(off, elem, flow.same_called[func as usize]))
            }
            // (Not an adapter, but what it stands for is what is called.)
            (Origin::Func(func), None) if !flow.prog.funcs[func as usize].stands_for_captured() => {
                Some(How::Call(flow.same_called[func as usize]))
            }
            _ => None,
        })?;
        let access = Access {
            how,
            gives: Gives::Any,
            converts: true,
        };
        let args = [&[callee], args].concat();
        // (What gives nothing gives `undefined`.)
        if let How::Call(func) | How::Held(_, _, func) = how {
            if flow.prog.funcs[func as usize].ret.is_none() {
                let mut new = self.perform(access, None, &args, &[])?;
                new.insts.push(undefined(dst));
                return Some(new);
            }
        }
        self.perform(access, Some(dst), &args, &[])
    }

    /// (Only what no value passes: `null` and `undefined`, which any variable
    /// may hold, do not pass either.)
    fn type_test(&self, dst: Var, src: Var, test: TypeTest) -> Option<New> {
        let is = (self.flow).same(self.at(src), |o| self.flow.types.passes(o, test))?;
        // (`typeof null` is "object".)
        let null = is || test == TypeTest::TypeOf(TypeOfTag::Object);
        if null && !self.f.is_non_null(src) {
            return None;
        }
        let value = Const::Bool(is);
        Some(Inst::Const { dst, value }.into())
    }

    fn checked_cast(&self, dst: Var, src: Var, target: u32) -> Option<New> {
        let to = self.flow.prog.casts.get(target as usize)?;
        let of = self.flow.sets.get(self.at(src));
        if self.ty(dst).is_ref() {
            let (to, nullish) = inner_cast(to);
            let keeps = (nullish || self.f.is_non_null(src))
                && of.iter().all(|&o| self.flow.types.keeps(o, to));
            return keeps.then(|| Inst::Copy { dst, src }.into());
        }
        // (Values that are all of the one primitive.)
        let &CastTarget::Prim(p @ (PrimKind::Bool | PrimKind::F64)) = to else {
            return None;
        };
        (of.iter().all(|&o| o == boxed(p))).then(|| Inst::UnboxPrim { dst, src }.into())
    }

    /// Whether none of the objects of `object` can have property `name`, and
    /// the type `cast` it is read as has `undefined`.
    fn missing(&self, object: Var, name: &str, cast: &DynParam) -> bool {
        let flow = self.flow;
        let undefined = match cast {
            DynParam::Any | DynParam::Unsupported => true,
            DynParam::Cast(i) => matches!(
                flow.prog.casts.get(*i as usize),
                Some(CastTarget::OrNullish {
                    undefined: true,
                    ..
                })
            ),
        };
        let lacks = |o: Origin| match o {
            Origin::Func(func) => flow.func_lacks(func, name),
            _ => (flow.lacking(o, name))
                .is_some_and(|k| !flow.may_have(k, flow.names.get(name).copied())),
        };
        let of = flow.sets.get(self.at(object));
        undefined && !of.is_empty() && of.iter().all(|&o| lacks(o))
    }

    /// The way to a member that `each` gives for every origin of `s`: the
    /// same, with what some of them need done around it.
    fn agreed(&self, s: Set, each: impl Fn(Origin) -> Option<Access>) -> Option<Access> {
        let of = self.flow.sets.get(s);
        let (&first, rest) = of.split_first()?;
        let mut all = each(first)?;
        for &o in rest {
            let one = each(o)?;
            if one.how != all.how {
                return None;
            }
            all.converts |= one.converts;
            all.gives = match (all.gives, one.gives) {
                (Gives::Cast(c), _) | (_, Gives::Cast(c)) => Gives::Cast(c),
                (Gives::Any, _) | (_, Gives::Any) => Gives::Any,
                _ => Gives::Typed,
            };
        }
        Some(all)
    }

    /// Reading property `name` of an object of class `k` by its name, as an
    /// interface's of type `to`. (`classes`: those whose property has that
    /// type already, a function type; `adapter` makes it of the others'.)
    pub(super) fn named(
        &self,
        k: u32,
        name: &str,
        to: &DynParam,
        classes: Option<&[u32]>,
        adapter: Option<u32>,
    ) -> Option<Access> {
        let flow = self.flow;
        if !flow.types.plain(k) {
            return None;
        }
        if classes.is_some_and(|c| !c.contains(&k)) {
            // (Not of `null`.)
            let (off, elem) = named_field(flow.prog, k, name).filter(|f| f.1 == ElemKind::Ref)?;
            return Some(Access::typed(How::Adapted(off, elem, adapter?)));
        }
        let (how, held) = match named_getter(flow.prog, k, name) {
            Some(get) => (flow.how(get), Cell::Ret(get)),
            None => {
                let (off, elem) = named_field(flow.prog, k, name)?;
                (How::Field(off, elem), Cell::Field(k, off))
            }
        };
        if classes.is_some() {
            return Some(Access::typed(how));
        }
        Some(Access {
            gives: self.taken_as(held, to)?,
            ..Access::typed(how)
        })
    }

    /// What a value read from `held` as `any` is taken as, to become `to`:
    /// not cast when that keeps all it can be.
    fn taken_as(&self, held: Cell, to: &DynParam) -> Option<Gives> {
        let flow = self.flow;
        let target = match *to {
            DynParam::Any => return Some(Gives::Any),
            DynParam::Cast(i) => i,
            DynParam::Unsupported => return None,
        };
        let to = flow.prog.casts.get(target as usize)?;
        // (What its own type says it holds.)
        let typed = match held {
            Cell::Field(k, off) if !matches!(to, CastTarget::Prim(_)) => (flow.field_cast(k, off))
                .and_then(|from| flow.prog.casts.get(from as usize))
                .is_some_and(|from| fits(from, to)),
            _ => false,
        };
        let kept = typed || flow.content(held).is_some_and(|s| flow.keeps(s, to));
        Some(if kept {
            Gives::Any
        } else {
            Gives::Cast(target)
        })
    }

    /// The function that the field at `offset` of objects of class `k` holds,
    /// when it is one.
    fn function_in(&self, k: u32, offset: u32) -> Option<u32> {
        let held = self.flow.content(Cell::Field(k, offset))?;
        match self.flow.sets.get(held)[..] {
            [Origin::Func(func)] => Some(func),
            _ => None,
        }
    }

    /// Calling method `name` of an object of class `k`, and the method.
    fn method(&self, k: u32, name: &str) -> Option<(How, u32)> {
        let flow = self.flow;
        let class = &flow.prog.classes[k as usize];
        if !flow.types.plain(k) {
            return None;
        }
        if let Some(&(_, slot)) = class.methods.iter().find(|m| m.0 == name) {
            let func = class.vtable.get(slot as usize)?.0;
            return Some((flow.how_called(func), func));
        }
        // (A function in a field, a method of an object literal among them.)
        let named = |n: &String| n.method_of().unwrap_or(n) == name;
        let (off, elem) = class.fields[class.field_names.iter().position(named)?];
        let func = self.function_in(k, off).filter(|_| elem.is_ref())?;
        let how = How::Held(off, elem, flow.same_called[func as usize]);
        Some((how, func))
    }

    /// Does what `access` says with `args`: `dst` gets the result.
    /// `from` tells how each argument but the first becomes `any`, where
    /// they are converted (those it does not tell are references).
    fn perform(
        &self,
        access: Access,
        dst: Option<Var>,
        args: &[Var],
        from: &[DynRet],
    ) -> Option<New> {
        let Access {
            how,
            gives,
            converts,
        } = access;
        let prog = self.flow.prog;
        // The primitive it gives, if it does.
        let prim = match how {
            How::Field(_, elem) => elem.prim(),
            How::Call(func) | How::Held(_, _, func) | How::Adapted(_, _, func) => {
                let func = &prog.funcs[func as usize];
                match (func.ret.and_then(MTy::prim), func.dyn_sig.ret) {
                    (Some(_), DynRet::Prim(p)) => Some(p),
                    (Some(_), _) if gives != Gives::Typed => return None,
                    _ => None,
                }
            }
        };
        let to_ref = dst.is_some_and(|d| self.ty(d).is_ref());
        let boxes = prim.filter(|_| to_ref && gives != Gives::Typed);
        // (Nothing to do for the primitive it is.)
        let cast = match gives {
            Gives::Cast(c) => (boxes.is_some()
                || prim.is_none_or(|p| prog.casts[c as usize] != CastTarget::Prim(p)))
            .then_some(c),
            _ => None,
        };
        let mut new = New::default();
        let result = dst.map(|d| {
            if boxes.is_none() && cast.is_none() {
                return (d, self.ty(d));
            }
            let ty = boxes.map_or(MTy::Ref, PrimKind::mty);
            (new.var(ty), ty)
        });
        match how {
            How::Call(func) => {
                let args =
                    self.arguments(&mut new, func, args[0], args, converts.then_some(from))?;
                self.call(&mut new, result, func, args)?;
            }
            How::Field(offset, elem) => {
                let (dst, ty) = result?;
                if !elem_matches_mty(elem, ty) {
                    return None;
                }
                new.insts.push(Inst::FieldGet {
                    dst,
                    object: args[0],
                    offset,
                    elem,
                    class: NO_CLASS,
                });
            }
            How::Held(offset, elem, func) | How::Adapted(offset, elem, func) => {
                let src = new.var(MTy::Ref);
                new.insts.push(Inst::FieldGet {
                    dst: src,
                    object: args[0],
                    offset,
                    elem,
                    class: NO_CLASS,
                });
                if matches!(how, How::Held(..)) {
                    new.insts.push(Inst::CheckNonNull {
                        src,
                        op: NullOp::Call,
                        key: NullKey::None,
                    });
                }
                let args = self.arguments(&mut new, func, src, args, converts.then_some(from))?;
                self.call(&mut new, result, func, args)?;
            }
        }
        let (Some(dst), Some((mut src, _))) = (dst, result) else {
            return Some(new);
        };
        if let Some(kind) = boxes {
            let dst = match cast {
                Some(_) => new.var(MTy::Ref),
                None => dst,
            };
            new.insts.push(Inst::BoxPrim { dst, kind, src });
            src = dst;
        }
        if let Some(target) = cast {
            new.insts.push(Inst::CheckedCast { dst, src, target });
        }
        Some(new)
    }

    /// `dst` (and its type) `= func(args)`, if the types are those of `func`.
    pub(super) fn call(
        &self,
        new: &mut New,
        dst: Option<(Var, MTy)>,
        func: u32,
        args: Vec<Var>,
    ) -> Option<()> {
        // (Any reference is one of a string, to the machine.)
        let like = |a: MTy, b: MTy| a == b || a.is_ref() && b.is_ref();
        let g = &self.flow.prog.funcs[func as usize];
        let fits = args.len() == g.params.len()
            && (args.iter().zip(&g.params))
                .all(|(&a, p)| like(new.type_of(self.f, a), g.vars[p.0 as usize]))
            && dst.is_none_or(|d| g.ret.is_some_and(|r| like(r, d.1)));
        fits.then(|| {
            new.insts.push(Inst::Call {
                dst: dst.map(|d| d.0),
                func: FuncId(func),
                args,
            });
        })
    }

    /// `args`, with `this` as the first, for a call of `func`: as they are,
    /// or as one through `any` passes them, where `from` tells how they
    /// become `any` ([`Self::perform`]). It converts them, drops extra ones,
    /// and passes `undefined` for missing ones.
    fn arguments(
        &self,
        new: &mut New,
        func: u32,
        this: Var,
        args: &[Var],
        from: Option<&[DynRet]>,
    ) -> Option<Vec<Var>> {
        let args = &args[1..];
        let Some(from) = from else {
            return Some([&[this], args].concat());
        };
        let func = &self.flow.prog.funcs[func as usize];
        let sig = &func.dyn_sig;
        if sig.params.len() != func.params.len() {
            return None;
        }
        let args: Vec<(Var, Option<PrimKind>)> = (args.iter().enumerate())
            .map(|(i, &a)| match from.get(i) {
                Some(&DynRet::Prim(p)) => (a, Some(p)),
                _ => (a, None),
            })
            .collect();
        let (_, params) = sig.params.split_first()?;
        let (fixed, rest) = match params.split_last() {
            Some((rest, fixed)) if sig.rest => (fixed, Some(rest)),
            _ => (params, None),
        };
        let mut all = vec![this];
        for (i, to) in fixed.iter().enumerate() {
            let ty = func.vars[func.params[i + 1].0 as usize];
            all.push(self.argument(new, args.get(i).copied(), to, ty)?);
        }
        if let Some(to) = rest {
            let args = args.get(fixed.len()..).unwrap_or_default();
            all.push(self.rest_argument(new, args, to)?);
        }
        Some(all)
    }

    /// `arg` (and the primitive it is) for a parameter of type `ty` that a
    /// call through `any` casts to `to`.
    fn argument(
        &self,
        new: &mut New,
        arg: Option<(Var, Option<PrimKind>)>,
        to: &DynParam,
        ty: MTy,
    ) -> Option<Var> {
        let target = match *to {
            DynParam::Any => None,
            DynParam::Cast(i) => Some(i),
            DynParam::Unsupported => return None,
        };
        let to = target.map(|i| &self.flow.prog.casts[i as usize]);
        let v = match arg {
            Some((v, Some(p))) if to == Some(&CastTarget::Prim(p)) => return Some(v),
            Some((v, None)) if to.is_some_and(|to| self.flow.keeps(self.at(v), to)) => {
                return Some(v);
            }
            Some((v, prim)) => new.boxed(v, prim),
            None => {
                let dst = new.var(MTy::Ref);
                new.insts.push(undefined(dst));
                dst
            }
        };
        Some(match target {
            Some(target) => new.cast(v, target, ty),
            None => v,
        })
    }

    /// The array of `args` for a rest parameter that a call through `any`
    /// casts to `to`.
    fn rest_argument(
        &self,
        new: &mut New,
        args: &[(Var, Option<PrimKind>)],
        to: &DynParam,
    ) -> Option<Var> {
        let prog = self.flow.prog;
        let (ty, cast) = self.flow.rest_type(match *to {
            DynParam::Any => None,
            DynParam::Cast(i) => Some(&prog.casts[i as usize]),
            DynParam::Unsupported => return None,
        })?;
        let elem = prog.array_types[ty as usize].elem;
        let items = (args.iter())
            .map(|&(v, prim)| {
                let v = new.boxed(v, prim);
                match cast {
                    Some(target) => {
                        new.cast(v, target, elem.prim().map_or(MTy::Ref, PrimKind::mty))
                    }
                    None => v,
                }
            })
            .collect();
        let dst = new.var(MTy::Ref);
        new.insts.push(Inst::ArrayNew {
            dst,
            elem,
            items,
            ty,
        });
        Some(dst)
    }
}

/// By function, the first one that does the same: a small one of the same
/// place in the source (an instance of the same generic function), or that
/// only reads, converts and gives a field (what interfaces call to read
/// properties), whatever the class with the field there. The code compared is
/// what the analysis makes of it: two that call a function value they read
/// differ once each calls what it is for its objects.
pub(super) fn same_code(prog: &Program, flow: &mut Flow) -> Vec<u32> {
    let mut first: HashMap<String, u32> = HashMap::default();
    (prog.funcs.iter().enumerate())
        .map(|(i, f)| {
            let i = i as u32;
            let Some(block) = straight(f) else { return i };
            if block.insts.len() > 8 {
                return i;
            }
            let reads = block.insts.iter().all(|i| {
                matches!(
                    i,
                    Inst::FieldGet { .. }
                        | Inst::Copy { .. }
                        | Inst::BoxPrim { .. }
                        | Inst::Const { .. }
                )
            });
            let Resolved { changes, cuts } = flow.resolve(i);
            if cuts.iter().any(|c| c.0 == 0) {
                return i;
            }
            let mut insts = block.insts.clone();
            let mut vars = Vec::new();
            for (_, k, new) in changes.into_iter().rev() {
                vars.push(new.vars);
                insts.splice(k as usize..=k as usize, new.insts);
            }
            for inst in &mut insts {
                if let Inst::FieldGet { class, .. } | Inst::FieldSet { class, .. } = inst {
                    *class = NO_CLASS;
                }
            }
            let place = if reads {
                None
            } else {
                // (An accessor's: any of the same name.)
                let name =
                    Some(crate::diagnostics::names::own_part(&f.name)).filter(|n| n.is_getter());
                Some((name.map_or(Some(f.source), |_| None), name, &block.locs))
            };
            let code = (
                &f.params,
                (f.ret, f.predicate),
                (&f.vars, vars),
                &f.captures,
                insts,
                &block.term,
            );
            *first.entry(format!("{place:?} {code:?}")).or_insert(i)
        })
        .collect()
}

/// By function, the first one of the same code (`same`, [`same_code`]) that
/// a call through `any` converts the arguments of and the result alike:
/// `(v: string) => void` and `(v: number) => void` may run the same code.
pub(super) fn same_called(prog: &Program, same: &[u32]) -> Vec<u32> {
    let mut first: HashMap<(u32, String), u32> = HashMap::default();
    let mut shared = vec![0u32; same.len()];
    for &s in same {
        shared[s as usize] += 1;
    }
    (prog.funcs.iter().zip(same).enumerate())
        .map(|(i, (f, &s))| {
            if let Some(entry) = f.dyn_sig.entry {
                return entry;
            }
            if shared[s as usize] == 1 {
                return i as u32;
            }
            let sig = &f.dyn_sig;
            let (params, ret) = (sig.params.get(1..), &sig.ret);
            let called = format!("{params:?} {ret:?} {}", sig.rest);
            *first.entry((s, called)).or_insert(i as u32)
        })
        .collect()
}
